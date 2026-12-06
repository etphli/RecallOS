mod access;
mod auto_links;
mod clarification;
mod connector;
mod ingest;
mod local_search;
mod model;
mod mutation;
mod read;
mod storage;

pub use auto_links::AutoLinkPage;
pub use clarification::{
    Clarification, ClarificationDefer, ClarificationDeferral, ClarificationResolution,
};
pub use connector::ConnectorWorkerRequest;
pub use model::*;

use chrono::{SecondsFormat, Utc};
use rusqlite::{functions::FunctionFlags, Connection, Transaction, TransactionBehavior};
use std::{path::Path, time::Duration};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("Valid bearer token required")]
    Unauthorized,
    #[error("{0}")]
    Forbidden(&'static str),
    #[error("{0}")]
    NotFound(&'static str),
    #[error("{0}")]
    Conflict(&'static str),
    #[error("Database operation failed")]
    Database(#[from] rusqlite::Error),
    #[error("Stored JSON is invalid")]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

pub struct Store {
    db: Connection,
    auto_link_titles: auto_links::TitleIndex,
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::initialize(Connection::open(path)?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::initialize(Connection::open_in_memory()?)
    }

    fn initialize(mut db: Connection) -> Result<Self> {
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch(
            "PRAGMA foreign_keys = ON; PRAGMA recursive_triggers = ON; PRAGMA journal_mode = WAL;",
        )?;
        local_search::register_functions(&db)?;

        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i32 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version > 5 {
            return Err(Error::Invalid("Database schema is newer than this hub"));
        }
        if version == 0 {
            tx.execute_batch(include_str!("schema.sql"))?;
        }
        if version < 2 {
            tx.execute_batch(include_str!("migration_2.sql"))?;
        }
        if version < 3 {
            tx.execute_batch(include_str!("migration_3.sql"))?;
        }
        if version < 4 {
            tx.execute_batch(include_str!("migration_4.sql"))?;
        }
        if version < 5 {
            tx.execute_batch(include_str!("migration_5.sql"))?;
            tx.pragma_update(None, "user_version", 5)?;
        }
        tx.commit()?;

        db.create_scalar_function(
            "embedding_cosine",
            2,
            FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
            |context| {
                let a = decode_embedding(context.get::<String>(0)?)?;
                let b = decode_embedding(context.get::<String>(1)?)?;
                if a.len() != b.len() {
                    return Ok(None);
                }
                Ok(Some(a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>()))
            },
        )?;
        Ok(Self {
            db,
            auto_link_titles: auto_links::TitleIndex::default(),
        })
    }

    fn transaction(&mut self) -> Result<Transaction<'_>> {
        Ok(self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?)
    }
}

fn decode_embedding(raw: String) -> rusqlite::Result<Vec<f64>> {
    serde_json::from_str(&raw).map_err(|error| rusqlite::Error::UserFunctionError(Box::new(error)))
}

fn normalize_embedding(embedding: &[f64]) -> Result<Vec<f64>> {
    if embedding.is_empty() || embedding.len() > 4096 || embedding.iter().any(|n| !n.is_finite()) {
        return Err(Error::Invalid(
            "Embedding must contain 1 to 4096 finite values",
        ));
    }
    let scale = embedding.iter().map(|n| n.abs()).fold(0.0, f64::max);
    if scale == 0.0 {
        return Err(Error::Invalid("Embedding must have a nonzero norm"));
    }
    let norm = embedding
        .iter()
        .map(|n| (n / scale).powi(2))
        .sum::<f64>()
        .sqrt();
    Ok(embedding.iter().map(|n| (n / scale) / norm).collect())
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true)
}

fn id() -> String {
    uuid::Uuid::now_v7().to_string()
}

fn encode(value: &impl serde::Serialize) -> Result<String> {
    Ok(serde_json::to_string(value)?)
}

fn require_text(text: &str, max: usize, message: &'static str) -> Result<()> {
    if text.trim().is_empty() || text.len() > max || text.contains('\0') {
        return Err(Error::Invalid(message));
    }
    Ok(())
}

fn validate_confidence(confidence: f64) -> Result<()> {
    if !(0.0..=1.0).contains(&confidence) {
        return Err(Error::Invalid("Confidence must be between 0 and 1"));
    }
    Ok(())
}

fn validate_weight(weight: f64) -> Result<()> {
    if !weight.is_finite() || weight < 0.0 {
        return Err(Error::Invalid("Weight must be finite and nonnegative"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_five_backfills_unchanged_sources_and_preserves_client_vectors() {
        let mut old = Store::in_memory().unwrap();
        let owner = old
            .issue_local_client("owner".into(), None, WritePolicy::AutoWithUndo, true)
            .unwrap()
            .client;
        let records: Vec<IngestedRecord> = serde_json::from_value(serde_json::json!([
            {"connector":"fixture","external_id":"a","domain_id":"school","kind":"note",
             "title":"Transport log","content_hash":"a","raw_text":"car"},
            {"connector":"fixture","external_id":"b","domain_id":"school","kind":"note",
             "title":"Cycling log","content_hash":"b","raw_text":"bike","embedding":[1.0,0.0]}
        ]))
        .unwrap();
        let added = old.ingest(&owner, &records).unwrap();
        old.db
            .execute_batch("DROP TABLE local_search_v1; PRAGMA user_version = 4;")
            .unwrap();
        let mut upgraded = Store::initialize(old.db).unwrap();
        assert!(upgraded
            .ingest(&owner, &records)
            .unwrap()
            .batch_id
            .is_none());
        for (search, expected) in [
            (
                Search {
                    query: "automobile".into(),
                    ..Search::default()
                },
                &added.results[0],
            ),
            (
                Search {
                    embedding: Some(vec![1.0, 0.0]),
                    ..Search::default()
                },
                &added.results[1],
            ),
        ] {
            let results = upgraded.search(&owner.allowed_domains, &search).unwrap();
            assert_eq!(results.len(), 1);
            assert_eq!(results[0].node.id, expected.node_id);
            assert_eq!(results[0].sources[0].id, expected.source_id);
        }
    }

    #[test]
    fn sqlite_rejects_changes_to_audit_rows() {
        let mut store = Store::in_memory().unwrap();
        let admin = store
            .issue_local_client(
                "journal owner".to_owned(),
                None,
                WritePolicy::AutoWithUndo,
                true,
            )
            .unwrap();
        let input: BatchInput = serde_json::from_value(serde_json::json!({"operations":[{
            "op":"create_node","kind":"note","domain_id":"school","title":"Journal fixture"
        }]}))
        .unwrap();
        store.apply(&admin.client, &input).unwrap();
        for statement in [
            "UPDATE audit_log SET actor = 'other'",
            "DELETE FROM audit_log",
            "INSERT OR REPLACE INTO audit_log SELECT * FROM audit_log",
            "UPDATE audit_batches SET actor = 'other'",
            "DELETE FROM audit_batches",
            "INSERT OR REPLACE INTO audit_batches SELECT * FROM audit_batches",
        ] {
            assert!(store.db.execute(statement, []).is_err(), "{statement}");
        }
        assert_eq!(
            store
                .db
                .query_row("SELECT count(*) FROM audit_log", [], |row| row
                    .get::<_, i32>(0))
                .unwrap(),
            1
        );
    }
}
