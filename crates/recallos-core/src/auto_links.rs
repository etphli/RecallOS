use crate::{
    access::client_by_id, encode, mutation::Journal, now, storage::save_edge, Edge, Entity, Result,
    Store,
};
use rusqlite::{params, Connection, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap},
};

const PAGE_SIZE: usize = 64;
const MAX_TITLE_WORDS: usize = 10;
const MAX_OUTGOING: usize = 3;
const MAX_INCOMING: usize = 12;
const ACTOR: &str = "auto_link_worker";
pub(crate) const EDGE_PREFIX: &str = "auto-link-";

pub struct AutoLinkPage {
    pub next: Option<i64>,
    pub scanned: usize,
    pub batches: Vec<String>,
}

type Titles = HashMap<String, HashMap<Vec<String>, Option<String>>>;

#[derive(Default)]
pub(crate) struct TitleIndex {
    initialized: bool,
    revision: Option<(i64, i64)>,
    domains: HashMap<String, Titles>,
}

impl TitleIndex {
    fn initialize(&mut self, db: &Connection) -> Result<()> {
        if !self.initialized {
            db.execute_batch(
                "CREATE TEMP TABLE auto_link_title_revision (value INTEGER NOT NULL);
                 INSERT INTO auto_link_title_revision VALUES (0);
                 CREATE TEMP TRIGGER auto_link_title_insert AFTER INSERT ON main.nodes
                 BEGIN UPDATE auto_link_title_revision SET value=value+1; END;
                 CREATE TEMP TRIGGER auto_link_title_delete AFTER DELETE ON main.nodes
                 BEGIN UPDATE auto_link_title_revision SET value=value+1; END;
                 CREATE TEMP TRIGGER auto_link_title_update AFTER UPDATE OF title,domain_id,archived ON main.nodes
                 WHEN old.title IS NOT new.title OR old.domain_id IS NOT new.domain_id
                    OR old.archived IS NOT new.archived
                 BEGIN UPDATE auto_link_title_revision SET value=value+1; END;",
            )?;
            self.initialized = true;
        }
        Ok(())
    }

    fn refresh(&mut self, db: &Connection) -> Result<()> {
        // The trigger tracks changes on this connection; SQLite tracks commits
        // from other connections (including maintenance and other processes).
        let external = db.pragma_query_value(None, "data_version", |row| row.get(0))?;
        let local = db.query_row("SELECT value FROM auto_link_title_revision", [], |row| {
            row.get(0)
        })?;
        if self.revision != Some((external, local)) {
            self.domains.clear();
            self.revision = Some((external, local));
        }
        Ok(())
    }

    fn domain(&mut self, db: &Connection, domain: &str) -> Result<&Titles> {
        use std::collections::hash_map::Entry;
        Ok(match self.domains.entry(domain.to_owned()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(titles(db, domain)?),
        })
    }
}

fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
}

fn distinctive(word: &str) -> bool {
    word.chars().count() >= 4
        && word.chars().any(char::is_alphabetic)
        && !matches!(
            word,
            "about"
                | "calendar"
                | "document"
                | "draft"
                | "email"
                | "event"
                | "file"
                | "from"
                | "here"
                | "meeting"
                | "message"
                | "note"
                | "please"
                | "project"
                | "report"
                | "school"
                | "task"
                | "test"
                | "that"
                | "this"
                | "update"
                | "week"
                | "what"
                | "when"
                | "with"
                | "your"
        )
}

fn titles(db: &Connection, domain: &str) -> Result<Titles> {
    let mut statement =
        db.prepare_cached("SELECT id,title FROM nodes WHERE domain_id=?1 AND NOT archived")?;
    let rows = statement.query_map([domain], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut titles = Titles::new();
    for row in rows {
        let (id, title) = row?;
        let mut phrase = words(&title);
        let Some(first) = phrase.next() else { continue };
        let rest: Vec<_> = phrase.take(MAX_TITLE_WORDS).collect();
        if rest.len() < MAX_TITLE_WORDS
            && std::iter::once(&first)
                .chain(&rest)
                .filter(|word| distinctive(word))
                .take(2)
                .count()
                == 2
        {
            titles
                .entry(first)
                .or_default()
                .entry(rest)
                .and_modify(|entry| *entry = None)
                .or_insert(Some(id));
        }
    }
    Ok(titles)
}

fn mentions<'a>(
    titles: &'a Titles,
    text: &str,
    node_id: &str,
    source_id: Option<&'a str>,
    matches: &mut BTreeMap<&'a str, (Option<&'a str>, usize)>,
) {
    for sentence in sentences(text) {
        let words: Vec<_> = words(sentence).collect();
        for (start, word) in words.iter().enumerate() {
            let Some(phrases) = titles.get(word) else {
                continue;
            };
            let following = &words[start + 1..(start + MAX_TITLE_WORDS).min(words.len())];
            for size in (1..=following.len()).rev() {
                if let Some(target) = phrases.get(&following[..size]) {
                    if let Some(target) =
                        target.as_ref().filter(|target| target.as_str() != node_id)
                    {
                        matches.entry(target).or_insert((source_id, size + 1));
                    }
                    break;
                }
            }
        }
    }
}

fn sentences(text: &str) -> impl Iterator<Item = &str> {
    text.match_indices(['.', '!', '?', '\n', '\r', '。', '！', '？'])
        .filter_map(|(pos, mark)| {
            let end = pos + mark.len();
            // Keep periods inside file names and version numbers.
            let rest = text[end..].trim_start_matches(['"', '\'', '”', '’', '»', ')', ']', '}']);
            (mark != "." || rest.starts_with(char::is_whitespace)).then_some(end)
        })
        .chain(std::iter::once(text.len()))
        .scan(0, |start, end| {
            let sentence = &text[*start..end];
            *start = end;
            Some(sentence)
        })
}

fn link_id(left: &str, right: &str) -> String {
    let [a, b] = if left < right {
        [left, right]
    } else {
        [right, left]
    };
    let mut hash = Sha256::new();
    hash.update(b"recallos-auto-link-v1");
    hash.update((a.len() as u64).to_be_bytes());
    hash.update(a);
    hash.update(b);
    format!("{EDGE_PREFIX}{:x}", hash.finalize())
}

impl Store {
    /// Scan a page of current evidence. Each link ID doubles as its creation
    /// batch ID, so undo and later scans agree on which pairs were dismissed.
    pub fn auto_link_page(&mut self, client_id: &str, after: i64) -> Result<AutoLinkPage> {
        let Store {
            db,
            auto_link_titles,
        } = self;
        auto_link_titles.initialize(db)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let client = client_by_id(&tx, client_id)?;
        client.require_auto_writer()?;
        auto_link_titles.refresh(&tx)?;
        let page = {
            let mut statement = tx.prepare_cached(
                "SELECT rowid,id,domain_id,substr(summary,1,4000) FROM nodes NOT INDEXED
                 WHERE rowid>?1 AND NOT archived AND domain_id IN (SELECT value FROM json_each(?2))
                 ORDER BY rowid LIMIT ?3",
            )?;
            let rows = statement.query_map(
                params![after, encode(&client.allowed_domains)?, PAGE_SIZE],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                },
            )?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        let mut batches = Vec::new();
        let created_at = now();
        for (_, node_id, domain, summary) in &page {
            let existing: usize = tx.query_row(
                "SELECT count(*) FROM edges WHERE from_node_id=?1 AND id LIKE 'auto-link-%'",
                [node_id],
                |row| row.get(0),
            )?;
            if existing >= MAX_OUTGOING {
                continue;
            }
            let sources = {
                let mut statement = tx.prepare_cached(
                    "SELECT s.id,substr(s.raw_text,1,4000) FROM node_sources ns
                     CROSS JOIN sources s ON s.id=ns.source_id
                     WHERE ns.node_id=?1 AND s.domain_hint=?2 AND s.raw_text<>''
                     ORDER BY s.synced_at DESC,s.id LIMIT 4",
                )?;
                let rows = statement.query_map(params![node_id, domain], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            let titles = auto_link_titles.domain(&tx, domain)?;
            let mut matches = BTreeMap::new();
            for (source, text) in &sources {
                mentions(titles, text, node_id, Some(source), &mut matches);
            }
            mentions(titles, summary, node_id, None, &mut matches);
            let mut matches: Vec<_> = matches.into_iter().collect();
            matches.sort_by_key(|(target, (source, words))| {
                (source.is_none(), Reverse(*words), *target)
            });
            let mut remaining = MAX_OUTGOING - existing;
            for (target, (source, _)) in matches {
                if remaining == 0 {
                    break;
                }
                let id = link_id(node_id, target);
                let excluded = tx.prepare_cached(
                    "SELECT 1 FROM audit_batches WHERE id=?1
                     UNION ALL SELECT 1 FROM edges WHERE id=?1 OR (from_node_id=?2 AND to_node_id=?3)
                         OR (from_node_id=?3 AND to_node_id=?2)
                     UNION ALL SELECT 1 WHERE (SELECT count(*) FROM edges
                         WHERE to_node_id=?3 AND id LIKE 'auto-link-%')>=?4",
                )?.exists(params![id, node_id, target, MAX_INCOMING])?;
                if excluded {
                    continue;
                }
                let edge = Edge {
                    id: id.clone(),
                    from_node_id: node_id.clone(),
                    to_node_id: target.to_owned(),
                    relation: "MENTIONS".to_owned(),
                    weight: 0.65,
                    user_locked: false,
                    source_id: source.map(str::to_owned),
                    created_at: created_at.clone(),
                };
                save_edge(&tx, &edge)?;
                let mut journal = Journal::default();
                journal.domains.insert(domain.clone());
                journal.record("create_edge", Entity::Edge, &id, None, Some(&edge))?;
                journal.store(&tx, &id, &client, &created_at, ACTOR, None)?;
                batches.push(id);
                remaining -= 1;
            }
        }
        tx.commit()?;
        Ok(AutoLinkPage {
            next: page
                .last()
                .map(|(cursor, _, _, _)| *cursor)
                .filter(|_| page.len() == PAGE_SIZE),
            scanned: page.len(),
            batches,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WritePolicy;

    fn add_node(db: &Connection, id: &str, domain: &str, title: &str, summary: &str) {
        db.execute(
            "INSERT INTO nodes (id,domain_id,kind,title,summary,created_at,updated_at)
             VALUES (?1,?2,'note',?3,?4,'','')",
            params![id, domain, title, summary],
        )
        .unwrap();
    }

    #[test]
    fn title_cache_tracks_archives_and_phrases_respect_sentences() {
        let mut store = Store::in_memory().unwrap();
        let worker = store
            .issue_local_client(
                "Automatic links".into(),
                None,
                WritePolicy::AutoWithUndo,
                false,
            )
            .unwrap()
            .client;
        add_node(&store.db, "pressure", "school", "Pressure Limits", "");
        add_node(&store.db, "file", "school", "Velocity Calibrations.csv", "");
        add_node(
            &store.db,
            "duplicate",
            "school",
            "Velocity Calibrations.csv",
            "",
        );
        add_node(
            &store.db,
            "reference",
            "school",
            "Run sheet",
            "She said, “Check the pressure.” Limits are separate. See Velocity Calibrations.csv next.",
        );

        assert!(store
            .auto_link_page(&worker.id, 0)
            .unwrap()
            .batches
            .is_empty());
        store
            .db
            .execute("UPDATE nodes SET archived=1 WHERE id='duplicate'", [])
            .unwrap();
        assert_eq!(
            store.auto_link_page(&worker.id, 0).unwrap().batches.len(),
            1
        );
        let graph = store
            .graph(&worker.allowed_domains, None, &[], 100)
            .unwrap();
        assert_eq!(graph.edges[0].to_node_id, "file");

        store
            .db
            .execute("UPDATE nodes SET domain_id='personal' WHERE id='file'", [])
            .unwrap();
        add_node(
            &store.db,
            "new-reference",
            "school",
            "Another run",
            "See Velocity Calibrations.csv.",
        );
        assert!(store
            .auto_link_page(&worker.id, 0)
            .unwrap()
            .batches
            .is_empty());
    }

    #[test]
    fn links_current_same_domain_evidence_across_pages_and_keeps_links_dismissed() {
        let mut store = Store::in_memory().unwrap();
        let worker = store
            .issue_local_client(
                "Automatic links".into(),
                Some(vec!["school".into()]),
                WritePolicy::AutoWithUndo,
                false,
            )
            .unwrap()
            .client;
        let reader = store
            .issue_local_client(
                "Read only".into(),
                Some(vec!["school".into()]),
                WritePolicy::None,
                false,
            )
            .unwrap()
            .client;
        let db = &store.db;
        add_node(db, "target", "school", "Velocity Calibrations", "");
        add_node(db, "ambiguous1", "school", "Thermal Results", "");
        add_node(db, "ambiguous2", "school", "Thermal: Results", "");
        add_node(db, "generic", "school", "School Report", "");
        add_node(
            db,
            "ungranted",
            "personal",
            "Personal Budget",
            "Open Velocity Calibrations",
        );
        add_node(db, "private-text", "school", "Data inspection", "");
        add_node(
            db,
            "already-linked",
            "school",
            "Existing Relations",
            "Velocity Calibrations",
        );
        db.execute(
            "INSERT INTO edges (id,from_node_id,to_node_id,relation,created_at)
             VALUES ('manual','target','already-linked','RELATED_TO','')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO sources (id,connector,external_id,domain_hint,content_hash,raw_text,synced_at)
             VALUES ('private','fixture','private','personal','hash','Velocity Calibrations','')",
            [],
        ).unwrap();
        db.execute(
            "INSERT INTO node_sources VALUES ('private-text','private')",
            [],
        )
        .unwrap();
        for index in 0..PAGE_SIZE {
            add_node(db, &format!("filler-{index}"), "school", "Plain", "");
        }
        add_node(
            db,
            "reference",
            "school",
            "Run sheet",
            "Open the Thermal Results, School Report, and Personal Budget.",
        );
        db.execute(
            "INSERT INTO sources (id,connector,external_id,domain_hint,content_hash,raw_text,synced_at)
             VALUES ('public','fixture','public','school','hash','Start with velocity calibrations.','')",
            [],
        ).unwrap();
        db.execute("INSERT INTO node_sources VALUES ('reference','public')", [])
            .unwrap();

        assert!(matches!(
            store.auto_link_page(&reader.id, 0),
            Err(crate::Error::Forbidden(_))
        ));
        let first = store.auto_link_page(&worker.id, 0).unwrap();
        assert_eq!(first.scanned, PAGE_SIZE);
        assert!(first.batches.is_empty());
        let second = store
            .auto_link_page(&worker.id, first.next.unwrap())
            .unwrap();
        assert!(second.next.is_none());
        assert_eq!(second.scanned, 7);
        assert_eq!(second.batches.len(), 1);
        let links = store
            .graph(&worker.allowed_domains, None, &[], 100)
            .unwrap()
            .edges;
        let automatic = links
            .iter()
            .find(|edge| edge.id == second.batches[0])
            .unwrap();
        assert_eq!(links.len(), 2);
        assert_eq!(automatic.relation, "MENTIONS");
        assert_eq!(automatic.from_node_id, "reference");
        assert_eq!(automatic.to_node_id, "target");
        assert_eq!(automatic.source_id.as_deref(), Some("public"));
        assert!(!automatic.user_locked);

        assert!(store
            .auto_link_page(&worker.id, first.next.unwrap())
            .unwrap()
            .batches
            .is_empty());
        store.revert(&worker, &automatic.id).unwrap();
        assert!(store
            .auto_link_page(&worker.id, first.next.unwrap())
            .unwrap()
            .batches
            .is_empty());
        assert_eq!(
            store
                .graph(&worker.allowed_domains, None, &[], 100)
                .unwrap()
                .edges
                .len(),
            1
        );
        store.revoke_local_client(&worker.id).unwrap();
        assert!(matches!(
            store.auto_link_page(&worker.id, 0),
            Err(crate::Error::Unauthorized)
        ));
    }
}
