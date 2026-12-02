use crate::{encode, Edge, Node, Result, Source};
use rusqlite::{params, types::Type, Connection, Row};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

pub(crate) const NODE_COLUMNS: &str = "n.id, n.domain_id, n.kind, n.title, n.summary,
    n.properties_json, n.confidence, n.user_locked, n.archived, n.created_at, n.updated_at";
pub(crate) const EDGE_COLUMNS: &str = "e.id, e.from_node_id, e.to_node_id, e.relation,
    e.weight, e.user_locked, e.source_id, e.created_at";
pub(crate) const SOURCE_COLUMNS: &str = "s.id, s.connector, s.external_id, s.device_id,
    s.domain_hint, s.content_hash, s.raw_uri, s.raw_text, s.metadata_json, s.synced_at";
pub(crate) const ENDPOINTS: &str = "JOIN nodes a ON a.id = e.from_node_id
    JOIN nodes b ON b.id = e.to_node_id";

pub(crate) fn node_row(row: &Row<'_>) -> rusqlite::Result<Node> {
    Ok(Node {
        id: row.get(0)?,
        domain_id: row.get(1)?,
        kind: row.get(2)?,
        title: row.get(3)?,
        summary: row.get(4)?,
        properties: json_column(row, 5)?,
        confidence: row.get(6)?,
        user_locked: row.get(7)?,
        archived: row.get(8)?,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
    })
}

pub(crate) fn edge_row(row: &Row<'_>) -> rusqlite::Result<Edge> {
    Ok(Edge {
        id: row.get(0)?,
        from_node_id: row.get(1)?,
        to_node_id: row.get(2)?,
        relation: row.get(3)?,
        weight: row.get(4)?,
        user_locked: row.get(5)?,
        source_id: row.get(6)?,
        created_at: row.get(7)?,
    })
}

pub(crate) fn source_row(row: &Row<'_>) -> rusqlite::Result<Source> {
    Ok(Source {
        id: row.get(0)?,
        connector: row.get(1)?,
        external_id: row.get(2)?,
        device_id: row.get(3)?,
        domain_hint: row.get(4)?,
        content_hash: row.get(5)?,
        raw_uri: row.get(6)?,
        raw_text: row.get(7)?,
        metadata: json_column(row, 8)?,
        synced_at: row.get(9)?,
    })
}

pub(crate) fn json_column<T: DeserializeOwned>(row: &Row<'_>, index: usize) -> rusqlite::Result<T> {
    serde_json::from_str(&row.get::<_, String>(index)?).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(index, Type::Text, Box::new(error))
    })
}

pub(crate) fn save_node(db: &Connection, n: &Node) -> Result<()> {
    db.execute(
        "INSERT INTO nodes VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
         ON CONFLICT(id) DO UPDATE SET domain_id=excluded.domain_id, kind=excluded.kind,
         title=excluded.title, summary=excluded.summary, properties_json=excluded.properties_json,
         confidence=excluded.confidence, user_locked=excluded.user_locked,
         archived=excluded.archived, created_at=excluded.created_at, updated_at=excluded.updated_at",
        params![
            n.id, n.domain_id, n.kind, n.title, n.summary, encode(&n.properties)?,
            n.confidence, n.user_locked, n.archived, n.created_at, n.updated_at,
        ],
    )?;
    Ok(())
}

pub(crate) fn save_edge(db: &Connection, e: &Edge) -> Result<()> {
    db.execute(
        "INSERT INTO edges VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
         ON CONFLICT(id) DO UPDATE SET from_node_id=excluded.from_node_id,
         to_node_id=excluded.to_node_id, relation=excluded.relation, weight=excluded.weight,
         user_locked=excluded.user_locked, source_id=excluded.source_id, created_at=excluded.created_at",
        params![
            e.id, e.from_node_id, e.to_node_id, e.relation, e.weight, e.user_locked,
            e.source_id, e.created_at,
        ],
    )?;
    Ok(())
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct StoredSource {
    #[serde(flatten)]
    pub source: Source,
    pub embedding: Option<Vec<f64>>,
}

pub(crate) fn stored_source_row(row: &Row<'_>) -> rusqlite::Result<StoredSource> {
    Ok(StoredSource {
        source: source_row(row)?,
        embedding: if matches!(row.get_ref(10)?, rusqlite::types::ValueRef::Null) {
            None
        } else {
            Some(json_column(row, 10)?)
        },
    })
}

pub(crate) fn save_source(db: &Connection, stored: &StoredSource) -> Result<()> {
    let s = &stored.source;
    db.execute(
        "INSERT INTO sources VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
         ON CONFLICT(id) DO UPDATE SET domain_hint=excluded.domain_hint, content_hash=excluded.content_hash,
         raw_uri=excluded.raw_uri, raw_text=excluded.raw_text, metadata_json=excluded.metadata_json,
         synced_at=excluded.synced_at",
        params![
            s.id, s.connector, s.external_id, s.device_id, s.domain_hint, s.content_hash, s.raw_uri,
            s.raw_text, encode(&s.metadata)?, s.synced_at,
        ],
    )?;
    match &stored.embedding {
        Some(embedding) => {
            db.execute(
                "INSERT INTO chunks_vec VALUES (?1,?2,?3) ON CONFLICT(source_id) DO UPDATE
                 SET domain_id=excluded.domain_id, embedding_json=excluded.embedding_json",
                params![s.id, s.domain_hint, encode(embedding)?],
            )?;
        }
        None => {
            db.execute("DELETE FROM chunks_vec WHERE source_id=?1", [&s.id])?;
        }
    }
    Ok(())
}

pub(crate) fn refresh_fts(db: &Connection, node_id: &str) -> Result<()> {
    db.execute(
        "DELETE FROM local_search_v1 WHERE rowid IN (SELECT rowid FROM fts_rows WHERE node_id = ?1)",
        [node_id],
    )?;
    db.execute(
        "DELETE FROM chunks_fts WHERE rowid IN (SELECT rowid FROM fts_rows WHERE node_id = ?1)",
        [node_id],
    )?;
    db.execute("DELETE FROM fts_rows WHERE node_id = ?1", [node_id])?;
    db.execute(
        "INSERT INTO fts_rows (node_id, source_id)
         SELECT n.id, NULL FROM nodes n WHERE n.id = ?1 AND NOT n.archived
         UNION ALL
         SELECT n.id, s.id FROM nodes n JOIN node_sources ns ON ns.node_id=n.id
         JOIN sources s ON s.id=ns.source_id AND s.domain_hint=n.domain_id
         WHERE n.id = ?1 AND NOT n.archived",
        [node_id],
    )?;
    db.execute(
        "INSERT INTO chunks_fts (rowid,node_id,source_id,domain_id,content)
         SELECT r.rowid,n.id,r.source_id,n.domain_id,n.title || ' ' || coalesce(s.raw_text,n.summary)
         FROM fts_rows r JOIN nodes n ON n.id=r.node_id
         LEFT JOIN sources s ON s.id=r.source_id WHERE r.node_id=?1",
        [node_id],
    )?;
    db.execute(
        "INSERT INTO local_search_v1 (rowid, terms)
         SELECT rowid, local_terms_v1(substr(content,1,4096)) FROM chunks_fts
         WHERE rowid IN (SELECT rowid FROM fts_rows WHERE node_id = ?1)",
        [node_id],
    )?;
    Ok(())
}
