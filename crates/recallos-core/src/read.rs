use crate::{
    access::Scope,
    encode, local_search, normalize_embedding,
    storage::{
        edge_row, node_row, source_row, EDGE_COLUMNS, ENDPOINTS, NODE_COLUMNS, SOURCE_COLUMNS,
    },
    Edge, Error, Graph, Neighborhood, Node, Result, Search, SearchResult, Source, SourceLookup,
    Store,
};
use chrono::{DateTime, NaiveDate};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{BTreeMap, HashMap, HashSet};

pub(crate) fn find_node(db: &Connection, scope: &Scope, id: &str) -> Result<Node> {
    db.query_row(
        &format!(
            "SELECT {NODE_COLUMNS} FROM nodes n WHERE n.id=?1
         AND n.domain_id IN (SELECT value FROM json_each(?2))"
        ),
        params![id, scope.json],
        node_row,
    )
    .optional()?
    .ok_or(Error::NotFound("Node not found"))
}

pub(crate) fn visible_sources(
    db: &Connection,
    scope: &Scope,
    id: &str,
    excerpt: bool,
) -> Result<Vec<Source>> {
    let text_limit = if excerpt { 1024 } else { 16_384 };
    let source_limit = if excerpt { 3 } else { 12 };
    let columns = SOURCE_COLUMNS.replace("s.raw_text", "substr(s.raw_text,1,?4)");
    let mut statement = db.prepare_cached(&format!(
        "SELECT {columns} FROM node_sources ns JOIN nodes n ON n.id=ns.node_id
         JOIN sources s ON s.id=ns.source_id WHERE n.id=?1
         AND n.domain_id IN (SELECT value FROM json_each(?2))
         AND s.domain_hint IN (SELECT value FROM json_each(?2))
         ORDER BY s.synced_at DESC,s.id LIMIT ?3"
    ))?;
    let rows = statement.query_map(
        params![id, scope.json, source_limit, text_limit],
        source_row,
    )?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn edges_between_sql() -> String {
    let columns = EDGE_COLUMNS.replace("e.source_id", "s.id");
    // Probe edges by source ID. The unary + keeps the destination membership
    // check from turning into a second index lookup for every selected pair.
    format!(
        "SELECT {columns} FROM json_each(?2) picked
         CROSS JOIN edges e ON e.from_node_id=picked.value
         CROSS JOIN nodes a ON a.id=e.from_node_id
         CROSS JOIN nodes b ON b.id=e.to_node_id
         LEFT JOIN sources s ON s.id=e.source_id AND s.domain_hint IN (SELECT value FROM json_each(?1))
         WHERE a.domain_id IN (SELECT value FROM json_each(?1))
           AND b.domain_id IN (SELECT value FROM json_each(?1))
           AND +e.to_node_id IN (SELECT value FROM json_each(?2))
         ORDER BY e.id"
    )
}

fn edges_between(db: &Connection, scope: &Scope, nodes: &[Node]) -> Result<Vec<Edge>> {
    let ids = encode(&nodes.iter().map(|node| &node.id).collect::<Vec<_>>())?;
    let mut statement = db.prepare_cached(&edges_between_sql())?;
    let rows = statement.query_map(params![scope.json, ids], edge_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
#[test]
fn snapshot_edge_query_has_bounded_work_for_a_sparse_graph() {
    use rusqlite::StatementStatus;

    let db = Store::in_memory().unwrap().db;
    db.execute_batch(
        "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<4000)
         INSERT INTO nodes (id,domain_id,kind,title,created_at,updated_at)
         SELECT printf('node-%d',n),'school','note','Note','','' FROM seq;
         INSERT INTO edges (id,from_node_id,to_node_id,relation,created_at)
         VALUES ('edge','node-1','node-4000','MENTIONS','');",
    )
    .unwrap();
    let ids = encode(&(1..=4000).map(|n| format!("node-{n}")).collect::<Vec<_>>()).unwrap();
    let mut statement = db.prepare(&edges_between_sql()).unwrap();
    let edges: Vec<_> = statement
        .query_map(params![r#"["school"]"#, ids], edge_row)
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(edges.len(), 1);
    assert!(statement.get_status(StatementStatus::VmStep) < 200_000);
}

fn recent(db: &Connection, scope: &Scope, kinds: &[String], limit: usize) -> Result<Vec<Node>> {
    let mut statement = db.prepare_cached(&format!(
        "SELECT {NODE_COLUMNS} FROM nodes n
         WHERE n.domain_id IN (SELECT value FROM json_each(?1)) AND NOT n.archived
         AND (?2 = '[]' OR n.kind IN (SELECT value FROM json_each(?2)))
         ORDER BY n.updated_at DESC,n.id DESC LIMIT ?3"
    ))?;
    let rows = statement.query_map(params![scope.json, encode(&kinds)?, limit], node_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn ranked_nodes(
    db: &Connection,
    candidates_sql: &str,
    query: &str,
    scope: &Scope,
    kinds: &str,
    limit: usize,
    exact_title: Option<&str>,
) -> Result<Vec<Node>> {
    let mut statement = db.prepare_cached(&format!(
        "WITH candidates AS MATERIALIZED ({candidates_sql})
         SELECT {NODE_COLUMNS} FROM candidates c JOIN nodes n ON n.id=c.node_id
         WHERE n.domain_id IN (SELECT value FROM json_each(?2)) AND NOT n.archived
         AND (?3 = '[]' OR n.kind IN (SELECT value FROM json_each(?3)))
         GROUP BY n.id
         ORDER BY coalesce(n.title = ?5 COLLATE NOCASE,0) DESC,MAX(c.score) DESC,n.id LIMIT ?4"
    ))?;
    let rows = statement.query_map(
        params![query, scope.json, kinds, limit, exact_title],
        node_row,
    )?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn locally_ranked_nodes(
    db: &Connection,
    text: &str,
    scope: &Scope,
    kinds: &str,
) -> Result<Vec<Node>> {
    let (query, term_count) = local_search::query(text);
    if term_count == 0 {
        return Ok(Vec::new());
    }
    let mut statement = db.prepare_cached(&format!(
        "WITH candidates AS MATERIALIZED (
            SELECT n.id AS node_id, local_cosine_v1(?2,highlight(local_search_v1,0,'[',']')) AS cosine
            FROM local_search_v1
            CROSS JOIN fts_rows r ON r.rowid=local_search_v1.rowid
            CROSS JOIN nodes n ON n.id=r.node_id
            LEFT JOIN sources s ON s.id=r.source_id
            WHERE local_search_v1 MATCH ?1
              AND n.domain_id IN (SELECT value FROM json_each(?3)) AND NOT n.archived
              AND (?4 = '[]' OR n.kind IN (SELECT value FROM json_each(?4)))
              AND (r.source_id IS NULL OR s.domain_hint=n.domain_id)
         ), ranked AS (
            SELECT node_id, MAX(cosine) AS cosine
            FROM candidates GROUP BY node_id ORDER BY cosine DESC,node_id LIMIT 100
         )
         SELECT {NODE_COLUMNS} FROM ranked JOIN nodes n ON n.id=ranked.node_id
         ORDER BY ranked.cosine DESC,n.id"
    ))?;
    let rows = statement.query_map(params![query, term_count, scope.json, kinds], node_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn fts_query(query: &str) -> String {
    query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|token| !token.is_empty())
        .take(32)
        .map(|token| format!("\"{token}\"*"))
        .collect::<Vec<_>>()
        .join(" OR ")
}

impl Store {
    pub fn graph(
        &self,
        grants: &[String],
        domains: Option<&[String]>,
        kinds: &[String],
        limit: usize,
    ) -> Result<Graph> {
        let scope = Scope::select(grants, domains)?;
        let nodes = recent(&self.db, &scope, kinds, limit.clamp(1, 10_000))?;
        let edges = edges_between(&self.db, &scope, &nodes)?;
        Ok(Graph { nodes, edges })
    }

    pub fn neighborhood(&self, grants: &[String], id: &str, depth: usize) -> Result<Neighborhood> {
        let scope = Scope::select(grants, None)?;
        let node = find_node(&self.db, &scope, id)?;
        let mut nodes = vec![node.clone()];
        let mut visited = HashSet::from([node.id.clone()]);
        let mut frontier = vec![node.id.clone()];
        let mut statement = self.db.prepare_cached(&format!(
            "WITH scoped_edges AS (
                 SELECT a.id AS a_id,b.id AS b_id FROM edges e {ENDPOINTS}
                 WHERE a.domain_id IN (SELECT value FROM json_each(?1))
                   AND b.domain_id IN (SELECT value FROM json_each(?1))
             ), neighbors AS (
                 SELECT a_id AS id FROM scoped_edges WHERE b_id IN (SELECT value FROM json_each(?2))
                 UNION SELECT b_id FROM scoped_edges WHERE a_id IN (SELECT value FROM json_each(?2))
             )
             SELECT {NODE_COLUMNS} FROM neighbors k JOIN nodes n ON n.id=k.id
             WHERE n.domain_id IN (SELECT value FROM json_each(?1))
               AND n.id NOT IN (SELECT value FROM json_each(?3)) AND NOT n.archived
             ORDER BY n.id LIMIT ?4"
        ))?;
        for _ in 0..depth.min(3) {
            let rows = statement.query_map(
                params![
                    scope.json,
                    encode(&frontier)?,
                    encode(&visited)?,
                    500 - nodes.len()
                ],
                node_row,
            )?;
            let next = rows.collect::<rusqlite::Result<Vec<_>>>()?;
            if next.is_empty() {
                break;
            }
            frontier = next.iter().map(|node| node.id.clone()).collect();
            visited.extend(frontier.iter().cloned());
            nodes.extend(next);
        }
        let edges = edges_between(&self.db, &scope, &nodes)?;
        let sources = visible_sources(&self.db, &scope, id, false)?;
        Ok(Neighborhood {
            node,
            nodes,
            edges,
            sources,
        })
    }

    pub fn search(&self, grants: &[String], input: &Search) -> Result<Vec<SearchResult>> {
        let scope = Scope::select(grants, input.domains.as_deref())?;
        let limit = input.limit.unwrap_or(20).clamp(1, 100);
        if input.query.len() > 4096 {
            return Err(Error::Invalid("Query exceeds 4096 bytes"));
        }
        let query = fts_query(&input.query);
        if query.is_empty() && input.embedding.is_none() {
            return recent(&self.db, &scope, &input.kinds, limit)?
                .into_iter()
                .map(|node| self.search_result(&scope, node, 0.0))
                .collect();
        }

        let kinds = encode(&input.kinds)?;
        let exact_title = input.embedding.is_none().then(|| input.query.trim());
        let mut ranked = HashMap::<String, (Node, f64)>::new();
        if !query.is_empty() {
            let lexical = ranked_nodes(
                &self.db,
                "SELECT node_id, length(highlight(chunks_fts,3,'[[[',']]]')) - length(content) AS score
                 FROM chunks_fts
                 WHERE chunks_fts MATCH ?1 AND domain_id IN (SELECT value FROM json_each(?2))",
                &query, &scope, &kinds, if exact_title.is_some() { 100 } else { limit }, exact_title,
            )?;
            add_ranking(&mut ranked, lexical, |node| match exact_title {
                Some(title) if node.title.eq_ignore_ascii_case(title) => 2.0,
                Some(_) => 1.0,
                None => 0.0,
            });
        }
        if let Some(embedding) = &input.embedding {
            let embedding = encode(&normalize_embedding(embedding)?)?;
            let semantic = ranked_nodes(
                &self.db,
                "SELECT n.id AS node_id, embedding_cosine(v.embedding_json,?1) AS score
                 FROM chunks_vec v JOIN node_sources ns ON ns.source_id=v.source_id
                 JOIN nodes n ON n.id=ns.node_id AND n.domain_id=v.domain_id
                 WHERE v.domain_id IN (SELECT value FROM json_each(?2)) AND score IS NOT NULL",
                &embedding,
                &scope,
                &kinds,
                limit,
                None,
            )?;
            add_ranking(&mut ranked, semantic, |_| 0.0);
        } else {
            let local = locally_ranked_nodes(&self.db, &input.query, &scope, &kinds)?;
            add_ranking(&mut ranked, local, |_| 0.0);
        }

        let mut ranked: Vec<_> = ranked.into_values().collect();
        ranked.sort_by(|(a_node, a_score), (b_node, b_score)| {
            b_score
                .total_cmp(a_score)
                .then_with(|| a_node.id.cmp(&b_node.id))
        });
        ranked
            .into_iter()
            .take(limit)
            .map(|(node, score)| self.search_result(&scope, node, score))
            .collect()
    }

    fn search_result(&self, scope: &Scope, node: Node, score: f64) -> Result<SearchResult> {
        let sources = visible_sources(&self.db, scope, &node.id, true)?;
        Ok(SearchResult {
            node,
            score,
            sources,
        })
    }

    pub fn profile(&self, grants: &[String], domain: Option<&str>) -> Result<Vec<Node>> {
        let requested = domain.map(|domain| vec![domain.to_owned()]);
        let scope = Scope::select(grants, requested.as_deref())?;
        recent(&self.db, &scope, &["profile_digest".to_owned()], 100)
    }

    pub fn timeline(
        &self,
        grants: &[String],
        domain: Option<&str>,
        from_iso: Option<&str>,
        to_iso: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Node>> {
        for bound in [from_iso, to_iso].into_iter().flatten() {
            if DateTime::parse_from_rfc3339(bound).is_err()
                && NaiveDate::parse_from_str(bound, "%Y-%m-%d").is_err()
            {
                return Err(Error::Invalid(
                    "Timeline bounds must be RFC 3339 timestamps or dates",
                ));
            }
        }
        let requested = domain.map(|domain| vec![domain.to_owned()]);
        let scope = Scope::select(grants, requested.as_deref())?;
        let mut statement = self.db.prepare_cached(&format!(
            "SELECT {NODE_COLUMNS}, coalesce(
               julianday(json_extract(n.properties_json,'$.due_at')),
               julianday(json_extract(n.properties_json,'$.dueAt')),
               julianday(json_extract(n.properties_json,'$.dueDateLocal')),
               julianday(json_extract(n.properties_json,'$.start_at')),
               julianday(json_extract(n.properties_json,'$.date')),
               julianday(n.updated_at)) AS event_date
             FROM nodes n WHERE n.domain_id IN (SELECT value FROM json_each(?1)) AND NOT n.archived
               AND (?2 IS NULL OR event_date >= julianday(?2))
               AND (?3 IS NULL OR CASE WHEN length(?3) = 10
                   THEN event_date < julianday(?3,'+1 day')
                   ELSE event_date <= julianday(?3) END)
             ORDER BY event_date DESC,n.id LIMIT ?4"
        ))?;
        let rows = statement.query_map(
            params![scope.json, from_iso, to_iso, limit.clamp(1, 500)],
            node_row,
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

fn add_ranking(
    ranked: &mut HashMap<String, (Node, f64)>,
    nodes: Vec<Node>,
    boost: impl Fn(&Node) -> f64,
) {
    for (index, node) in nodes.into_iter().enumerate() {
        let score = boost(&node) + 1.0 / (60.0 + index as f64 + 1.0);
        let entry = ranked.entry(node.id.clone()).or_insert((node, 0.0));
        entry.1 += score;
    }
}

// Visit each source's attachments first. Starting from all nodes in the
// source's domain can turn the correlated lookup into a quadratic scan.
const CONTEXT_SOURCE_COUNTS_SQL: &str = "SELECT s.connector, count(*) FROM sources s
     WHERE s.domain_hint IN (SELECT value FROM json_each(?1))
     AND EXISTS (SELECT 1 FROM node_sources ns CROSS JOIN nodes n ON n.id=ns.node_id
                 WHERE ns.source_id=s.id AND n.domain_id=s.domain_hint AND NOT n.archived)
     GROUP BY s.connector ORDER BY s.connector LIMIT 100";

#[cfg(test)]
#[test]
fn chat_source_count_visits_attachments_by_source_id() {
    use rusqlite::StatementStatus;

    let db = Store::in_memory().unwrap().db;
    db.execute_batch(
        "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<2500)
         INSERT INTO nodes (id,domain_id,kind,title,created_at,updated_at)
         SELECT printf('node-%d',n),'personal','email','Email','','' FROM seq;
         INSERT INTO sources (id,connector,external_id,domain_hint,content_hash,raw_text,synced_at)
         SELECT id,'gmail',id,'personal','','','' FROM nodes;
         INSERT INTO node_sources SELECT id,id FROM nodes;
         UPDATE nodes SET archived=1 WHERE id='node-1';",
    )
    .unwrap();
    let mut query = db.prepare(CONTEXT_SOURCE_COUNTS_SQL).unwrap();
    let result = query
        .query_row([r#"["personal"]"#], |row| row.get::<_, usize>(1))
        .unwrap();
    assert_eq!(result, 2499);
    assert!(query.get_status(StatementStatus::VmStep) < 250_000);
}

impl Store {
    pub fn context_source_counts(&self, grants: &[String]) -> Result<BTreeMap<String, usize>> {
        let scope = Scope::select(grants, None)?;
        let mut query = self.db.prepare_cached(CONTEXT_SOURCE_COUNTS_SQL)?;
        let rows = query.query_map([scope.json], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn context_source_nodes(
        &self,
        grants: &[String],
        input: SourceLookup<'_>,
    ) -> Result<Vec<Node>> {
        let scope = Scope::select(grants, None)?;
        let topic = fts_query(input.topic);
        let mut query = self.db.prepare_cached(&format!(
            "SELECT {NODE_COLUMNS} FROM nodes n
            WHERE NOT n.archived
              AND n.domain_id IN (SELECT value FROM json_each(?1))
              AND (?3 = '[]' OR n.kind IN (SELECT value FROM json_each(?3)))
              AND (?4 IS NULL OR (n.created_at,n.id) < (?4,?8))
              AND EXISTS (SELECT 1 FROM node_sources ns CROSS JOIN sources s ON s.id=ns.source_id
                          WHERE ns.node_id=n.id AND s.domain_hint=n.domain_id AND s.connector=?2)
              AND (?9 IS NULL OR (n.kind='project' AND n.title = ?9 COLLATE NOCASE) OR EXISTS (
                     SELECT 1 FROM edges e JOIN nodes p ON p.id=e.to_node_id
                     WHERE e.from_node_id=n.id AND e.relation='BELONGS_TO'
                       AND p.kind='project' AND p.domain_id=n.domain_id
                       AND NOT p.archived AND p.title = ?9 COLLATE NOCASE
              ))
              AND (?6 = '' OR n.id IN (SELECT node_id FROM chunks_fts
                  WHERE chunks_fts MATCH ?6 AND domain_id IN (SELECT value FROM json_each(?1))))
              AND (NOT ?7 OR EXISTS (
                  SELECT 1 FROM (
                    SELECT CASE WHEN type='object' THEN value ELSE '{{}}' END AS item
                    FROM json_each(n.properties_json,'$.messages')
                  ) m WHERE (
                    json_extract(m.item,'$.automated') = 1
                    OR lower(json_extract(m.item,'$.from')) GLOB '*no[-_ ]reply*'
                    OR lower(json_extract(m.item,'$.from')) LIKE '%noreply%'
                    OR lower(json_extract(m.item,'$.from')) LIKE '%do-not-reply%'
                    OR 'CATEGORY_PROMOTIONS' IN (SELECT value FROM json_each(m.item,'$.labels'))
                  )
              ) OR lower(json_extract(n.properties_json,'$.from.emailAddress.address')) LIKE '%noreply%'
                OR lower(json_extract(n.properties_json,'$.from.emailAddress.address')) LIKE '%no-reply%')
            ORDER BY n.created_at DESC,n.id DESC LIMIT ?5"
        ))?;
        let rows = query.query_map(
            params![
                scope.json,
                input.connector,
                encode(&input.kinds)?,
                input.after.map(|after| &after.created_at),
                input.limit.clamp(1, 21),
                topic,
                input.automated_mail,
                input.after.map(|after| &after.id),
                input.repository,
            ],
            node_row,
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn context_sources(&self, grants: &[String], nodes: &[String]) -> Result<Vec<Source>> {
        let scope = Scope::select(grants, None)?;
        let mut sources = Vec::new();
        let mut seen = HashSet::new();
        for node in nodes.iter().take(30) {
            for source in visible_sources(&self.db, &scope, node, true)? {
                if seen.insert(source.id.clone()) {
                    sources.push(source);
                }
            }
        }
        Ok(sources)
    }

    pub fn pending_background_sources(
        &self,
        client: &crate::Client,
        domain: &str,
    ) -> Result<Vec<Source>> {
        client.require_auto_writer()?;
        let requested = [domain.to_owned()];
        let scope = Scope::select(&client.allowed_domains, Some(&requested))?;
        let columns = SOURCE_COLUMNS.replace("s.raw_text", "substr(s.raw_text,1,4096)");
        let mut statement = self.db.prepare_cached(&format!(
            "SELECT {columns} FROM sources s LEFT JOIN codex_sources j ON j.source_id=s.id
             WHERE s.domain_hint IN (SELECT value FROM json_each(?1))
               AND (j.synced_at IS NULL OR j.synced_at <> s.synced_at)
               AND EXISTS (SELECT 1 FROM node_sources ns CROSS JOIN nodes n ON n.id=ns.node_id
                           WHERE ns.source_id=s.id AND n.domain_id=s.domain_hint AND NOT n.archived)
             ORDER BY s.synced_at,s.id LIMIT 5"
        ))?;
        let rows = statement.query_map([scope.json], source_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn profile_is_current(
        &self,
        client: &crate::Client,
        domain: &str,
        hash: &str,
    ) -> Result<bool> {
        client.require_auto_writer()?;
        let requested = [domain.to_owned()];
        let scope = Scope::select(&client.allowed_domains, Some(&requested))?;
        Ok(self.db.prepare_cached(
            "SELECT 1 FROM codex_profiles WHERE domain_id IN (SELECT value FROM json_each(?1)) AND context_hash=?2"
        )?.exists(params![scope.json,hash])?)
    }
}

impl Store {
    pub fn context_graph(&self, grants: &[String], node_ids: &[String]) -> Result<Graph> {
        let scope = Scope::select(grants, None)?;
        let nodes = node_ids
            .iter()
            .map(|id| find_node(&self.db, &scope, id))
            .collect::<Result<Vec<_>>>()?;
        let edges = edges_between(&self.db, &scope, &nodes)?;
        Ok(Graph { nodes, edges })
    }
}
