use crate::{access::Scope, id, read::find_node, Client, Error, Node, Result, Store};
use chrono::{SecondsFormat, TimeDelta, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

const CONFIDENCE_THRESHOLD: f64 = 0.70;
const VISIBLE_SOURCE_DOMAIN: &str = "(
    SELECT s.domain_hint FROM node_sources ns JOIN sources s ON s.id=ns.source_id
    WHERE ns.node_id=n.id AND s.domain_hint IN (SELECT value FROM json_each(?1))
    ORDER BY s.id LIMIT 1
)";
const REVISION: &str = "n.updated_at || '/' || coalesce(d.revision,'')";

#[derive(Debug, Serialize)]
pub struct Clarification {
    pub node_id: String,
    pub title: String,
    pub domain_id: String,
    pub revision: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClarificationResolution {
    pub revision: String,
    pub domain_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClarificationDefer {
    Skip { revision: String },
    Snooze { revision: String },
}

#[derive(Debug, Serialize)]
pub struct ClarificationDeferral {
    pub node_id: String,
    pub snoozed_until: Option<String>,
}

fn clarification_row(row: &Row<'_>) -> rusqlite::Result<Clarification> {
    Ok(Clarification {
        node_id: row.get(0)?,
        title: row.get(1)?,
        domain_id: row.get(2)?,
        revision: row.get(3)?,
    })
}

impl Store {
    pub fn clarifications(
        &self,
        client: &Client,
        domains: Option<&[String]>,
        limit: usize,
    ) -> Result<Vec<Clarification>> {
        client.require_auto_writer()?;
        let grants = Scope::select(&client.allowed_domains, None)?;
        let requested = Scope::select(&client.allowed_domains, domains)?;
        let mut statement = self.db.prepare_cached(&format!(
            "SELECT n.id,n.title,n.domain_id,{REVISION}
             FROM nodes n LEFT JOIN clarification_deferrals d ON d.node_id=n.id
             WHERE n.domain_id IN (SELECT value FROM json_each(?2))
               AND n.archived=0 AND n.user_locked=0 AND n.confidence < ?3
               AND (d.node_id IS NULL OR d.snoozed_until <= ?4)
               AND {VISIBLE_SOURCE_DOMAIN} IS NOT NULL
             ORDER BY n.updated_at DESC,n.id DESC LIMIT ?5"
        ))?;
        let rows = statement.query_map(
            params![
                grants.json,
                requested.json,
                CONFIDENCE_THRESHOLD,
                crate::now(),
                limit.clamp(1, 100)
            ],
            clarification_row,
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn defer_clarification(
        &mut self,
        client: &Client,
        node_id: &str,
        input: ClarificationDefer,
    ) -> Result<ClarificationDeferral> {
        client.require_auto_writer()?;
        let scope = Scope::select(&client.allowed_domains, None)?;
        let tx = self.transaction()?;
        let time = Utc::now();
        let (revision, snoozed_until) = match input {
            ClarificationDefer::Skip { revision } => (revision, None),
            ClarificationDefer::Snooze { revision } => (
                revision,
                Some((time + TimeDelta::hours(24)).to_rfc3339_opts(SecondsFormat::Nanos, true)),
            ),
        };
        require_pending(
            &tx,
            &scope,
            node_id,
            &revision,
            &time.to_rfc3339_opts(SecondsFormat::Nanos, true),
        )?;
        tx.execute(
            "INSERT INTO clarification_deferrals (node_id,revision,snoozed_until) VALUES (?1,?2,?3)
             ON CONFLICT(node_id) DO UPDATE SET revision=excluded.revision,snoozed_until=excluded.snoozed_until",
            params![node_id, id(), snoozed_until],
        )?;
        tx.commit()?;
        Ok(ClarificationDeferral {
            node_id: node_id.to_owned(),
            snoozed_until,
        })
    }
}

pub(crate) fn require_pending(
    db: &Connection,
    scope: &Scope,
    node_id: &str,
    revision: &str,
    time: &str,
) -> Result<(Node, String)> {
    let node = find_node(db, scope, node_id).map_err(|error| match error {
        Error::NotFound(_) => Error::NotFound("Clarification not found"),
        other => other,
    })?;
    let (current_revision, snoozed_until, deferred, source_domain) = db
        .query_row(
            &format!(
                "SELECT {REVISION}, d.snoozed_until, d.node_id IS NOT NULL, {VISIBLE_SOURCE_DOMAIN}
                 FROM nodes n LEFT JOIN clarification_deferrals d ON d.node_id=n.id
                 WHERE n.id=?2"
            ),
            params![scope.json, node_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, bool>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            },
        )
        .optional()?
        .ok_or(Error::NotFound("Clarification not found"))?;
    let source_domain = source_domain.ok_or(Error::NotFound("Clarification not found"))?;
    let hidden = deferred && snoozed_until.as_deref().is_none_or(|until| until > time);
    if hidden
        || node.archived
        || node.user_locked
        || node.confidence >= CONFIDENCE_THRESHOLD
        || revision != current_revision
    {
        return Err(Error::Conflict(
            "This clarification changed or is no longer pending",
        ));
    }
    Ok((node, source_domain))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{IngestedRecord, WritePolicy};
    use serde_json::json;

    #[test]
    fn finds_imports_in_a_v2_database_and_reopens_expired_snoozes() {
        let mut old = Store::in_memory().unwrap();
        let client = old
            .issue_local_client("desktop".into(), None, WritePolicy::AutoWithUndo, true)
            .unwrap()
            .client;
        let record: IngestedRecord = serde_json::from_value(json!({
            "connector":"fixture","external_id":"uncertain","domain_id":"school",
            "content_hash":"abc","kind":"note","title":"Prototype","confidence":0.55
        }))
        .unwrap();
        let batch = old.ingest(&client, &[record]).unwrap();
        let id = &batch.results[0].node_id;
        old.db
            .execute_batch(
                "DROP TABLE local_search_v1;
                 DROP TABLE connector_workers;
                 DROP TABLE clarification_deferrals;
                 PRAGMA user_version = 2;",
            )
            .unwrap();
        let mut store = Store::initialize(old.db).unwrap();
        let initial = store
            .clarifications(&client, None, 1)
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(&initial.node_id, id);
        store
            .defer_clarification(
                &client,
                id,
                ClarificationDefer::Snooze {
                    revision: initial.revision.clone(),
                },
            )
            .unwrap();
        assert!(store.clarifications(&client, None, 1).unwrap().is_empty());

        store.db.execute(
            "UPDATE clarification_deferrals SET snoozed_until='2000-01-01T00:00:00.000000000Z' WHERE node_id=?1",
            [id],
        ).unwrap();
        let reopened = store
            .clarifications(&client, None, 1)
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(&reopened.node_id, id);
        assert_ne!(reopened.revision, initial.revision);
        assert!(matches!(
            store.defer_clarification(
                &client,
                id,
                ClarificationDefer::Skip {
                    revision: initial.revision
                }
            ),
            Err(Error::Conflict(_))
        ));
    }
}
