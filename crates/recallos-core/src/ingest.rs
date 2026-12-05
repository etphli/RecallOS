use crate::{
    access::Scope,
    id,
    mutation::{edge_for_pair, note_edge_domains, Journal, NodeSource},
    normalize_embedding, now, require_text,
    storage::{
        edge_row, node_row, save_edge, save_node, save_source, stored_source_row, StoredSource,
        EDGE_COLUMNS, ENDPOINTS, NODE_COLUMNS, SOURCE_COLUMNS,
    },
    validate_confidence, validate_weight, Client, Edge, Entity, Error, IngestBatch, IngestResult,
    IngestStatus, IngestedRecord, Node, Result, Source, Store,
};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum IngestRouting {
    RequestedDomain,
    PreserveExisting,
}

fn scoped_source(
    db: &Connection,
    scope: &Scope,
    connector: &str,
    external: &str,
    device: Option<&str>,
) -> Result<Option<StoredSource>> {
    let source = db
        .query_row(
            &format!(
                "SELECT {SOURCE_COLUMNS},v.embedding_json FROM sources s
         LEFT JOIN chunks_vec v ON v.source_id=s.id WHERE s.connector=?1 AND s.external_id=?2
           AND coalesce(s.device_id,'')=coalesce(?3,'')
           AND s.domain_hint IN (SELECT value FROM json_each(?4))"
            ),
            params![connector, external, device, scope.json],
            stored_source_row,
        )
        .optional()?;
    if source.is_none() && db.prepare_cached(
        "SELECT 1 FROM sources WHERE connector=?1 AND external_id=?2 AND coalesce(device_id,'')=coalesce(?3,'')"
    )?.exists(params![connector, external, device])? {
        return Err(Error::NotFound("Source not found in the caller's grants"));
    }
    Ok(source)
}

fn source_node(db: &Connection, scope: &Scope, source_id: &str) -> Result<Node> {
    db.query_row(
        &format!(
            "SELECT {NODE_COLUMNS} FROM node_sources ns JOIN nodes n ON n.id=ns.node_id
         WHERE ns.source_id=?1 AND n.domain_id IN (SELECT value FROM json_each(?2))
         ORDER BY n.archived,n.id LIMIT 1"
        ),
        params![source_id, scope.json],
        node_row,
    )
    .optional()?
    .ok_or(Error::NotFound("Source node not found"))
}

fn authorize_reclassification(
    db: &Connection,
    scope: &Scope,
    source_id: &str,
    journal: &mut Journal,
) -> Result<()> {
    let mut statement = db.prepare_cached(&format!(
        "SELECT {EDGE_COLUMNS} FROM edges e {ENDPOINTS} WHERE e.source_id=?1
         AND a.domain_id IN (SELECT value FROM json_each(?2))
         AND b.domain_id IN (SELECT value FROM json_each(?2))"
    ))?;
    if db
        .prepare_cached(&format!(
            "SELECT 1 FROM edges e {ENDPOINTS} WHERE e.source_id=?1 AND (
         a.domain_id NOT IN (SELECT value FROM json_each(?2)) OR
         b.domain_id NOT IN (SELECT value FROM json_each(?2)))"
        ))?
        .exists(params![source_id, scope.json])?
    {
        return Err(Error::NotFound(
            "An evidence link is outside the caller's grants",
        ));
    }
    let rows = statement.query_map(params![source_id, scope.json], edge_row)?;
    for edge in rows {
        note_edge_domains(db, scope, &edge?, journal)?;
    }
    Ok(())
}

fn validate_records(records: &[IngestedRecord]) -> Result<Vec<Option<Vec<f64>>>> {
    if records.is_empty() || records.len() > 500 {
        return Err(Error::Invalid("Ingest accepts 1 to 500 records"));
    }
    let mut identities = HashSet::new();
    records
        .iter()
        .map(|record| {
            require_text(&record.connector, 80, "Invalid connector name")?;
            require_text(&record.external_id, 2048, "Invalid external ID")?;
            require_text(&record.content_hash, 256, "Invalid content hash")?;
            require_text(&record.kind, 80, "Invalid node kind")?;
            require_text(&record.title, 1024, "Invalid node title")?;
            validate_confidence(record.confidence)?;
            if let Some(device) = &record.device_id {
                require_text(device, 256, "Invalid device ID")?;
            }
            if record.raw_text.len() > 20 * 1024 * 1024 || record.links.len() > 1000 {
                return Err(Error::Invalid(
                    "Source text or links exceed the ingest limit",
                ));
            }
            if !identities.insert((&record.connector, &record.external_id, &record.device_id)) {
                return Err(Error::Invalid(
                    "A source can occur only once per ingest batch",
                ));
            }
            for link in &record.links {
                require_text(&link.relation, 80, "Invalid edge relation")?;
                validate_weight(link.weight)?;
            }
            record
                .embedding
                .as_deref()
                .map(normalize_embedding)
                .transpose()
        })
        .collect()
}

enum RetainedPdf {
    SameFile,
    UnknownFile,
}

fn retain_pdf_on_partial_import(existing: &Source, record: &IngestedRecord) -> Option<RetainedPdf> {
    let incoming = record.metadata.get("pdf_ocr")?;
    if record.connector != "onenote" || incoming["complete"].as_bool() != Some(false) {
        return None;
    }
    let incoming_hash = incoming["input_sha256"].as_str()?;
    let previous = existing
        .metadata
        .get("pdf_ocr")
        .unwrap_or(&serde_json::Value::Null);
    if let Some(previous_hash) = previous["input_sha256"].as_str() {
        return (previous_hash == incoming_hash && previous["complete"].as_bool() == Some(true))
            .then_some(RetainedPdf::SameFile);
    }
    // A legacy import has no file fingerprint to compare against.
    (!existing.raw_text.trim().is_empty()).then_some(RetainedPdf::UnknownFile)
}

impl Store {
    pub fn ingest(&mut self, client: &Client, records: &[IngestedRecord]) -> Result<IngestBatch> {
        let tx = self.transaction()?;
        let batch = Self::ingest_records(&tx, client, records, IngestRouting::RequestedDomain)?;
        tx.commit()?;
        Ok(batch)
    }

    pub(crate) fn ingest_records(
        tx: &Connection,
        client: &Client,
        records: &[IngestedRecord],
        routing: IngestRouting,
    ) -> Result<IngestBatch> {
        client.require_auto_writer()?;
        let embeddings = validate_records(records)?;
        let domains: Vec<_> = records
            .iter()
            .map(|record| record.domain_id.clone())
            .collect();
        Scope::select(&client.allowed_domains, Some(&domains))?;
        let scope = Scope::select(&client.allowed_domains, None)?;
        let time = now();
        let preserve_domains = routing == IngestRouting::PreserveExisting;
        let mut journal = Journal::default();
        let mut results = Vec::with_capacity(records.len());
        let mut source_domains = Vec::with_capacity(records.len());
        for (record, embedding) in records.iter().zip(embeddings) {
            let existing = scoped_source(
                tx,
                &scope,
                &record.connector,
                &record.external_id,
                record.device_id.as_deref(),
            )?;
            let before = existing
                .as_ref()
                .map(|item| source_node(tx, &scope, &item.source.id))
                .transpose()?;
            let domain_id = match &existing {
                Some(item) if preserve_domains => &item.source.domain_hint,
                _ => &record.domain_id,
            };
            source_domains.push(domain_id.clone());
            if let (Some(existing), Some(node)) = (&existing, &before) {
                let retained_pdf = if preserve_domains {
                    retain_pdf_on_partial_import(&existing.source, record)
                } else {
                    None
                };
                let retain_gmail_body = preserve_domains
                    && record.connector == "gmail"
                    && record
                        .metadata
                        .get("body_unavailable")
                        .and_then(serde_json::Value::as_bool)
                        == Some(true)
                    && existing
                        .source
                        .metadata
                        .get("body_unavailable")
                        .and_then(serde_json::Value::as_bool)
                        != Some(true)
                    && !existing.source.raw_text.trim().is_empty();
                if &existing.source.domain_hint == domain_id
                    && (existing.source.content_hash == record.content_hash
                        || retained_pdf.is_some()
                        || retain_gmail_body)
                {
                    results.push(IngestResult {
                        source_id: existing.source.id.clone(),
                        node_id: node.id.clone(),
                        status: IngestStatus::Unchanged,
                        pdf_replacement_deferred: matches!(
                            retained_pdf,
                            Some(RetainedPdf::UnknownFile)
                        ),
                    });
                    continue;
                }
                journal.domains.insert(existing.source.domain_hint.clone());
                if &existing.source.domain_hint != domain_id {
                    authorize_reclassification(tx, &scope, &existing.source.id, &mut journal)?;
                }
            }

            let source_id = existing
                .as_ref()
                .map(|item| item.source.id.clone())
                .unwrap_or_else(id);
            let node_id = before
                .as_ref()
                .map(|item| item.id.clone())
                .unwrap_or_else(id);
            journal.domains.insert(domain_id.clone());
            let stored = StoredSource {
                source: Source {
                    id: source_id.clone(),
                    connector: record.connector.clone(),
                    external_id: record.external_id.clone(),
                    device_id: record.device_id.clone(),
                    domain_hint: domain_id.clone(),
                    content_hash: record.content_hash.clone(),
                    raw_uri: record.raw_uri.clone(),
                    raw_text: record.raw_text.clone(),
                    metadata: record.metadata.clone(),
                    synced_at: time.clone(),
                },
                embedding,
            };
            save_source(tx, &stored)?;
            journal.record(
                "ingest",
                Entity::Source,
                &source_id,
                existing.as_ref(),
                Some(&stored),
            )?;
            journal.refresh_node(&node_id);

            if let Some(node) = &before {
                journal.domains.insert(node.domain_id.clone());
            }
            if before.as_ref().is_none_or(|node| !node.user_locked) {
                // A sync may reclassify its record, but an independently moved graph node keeps its domain.
                let domain_id = match (&before, &existing) {
                    (Some(node), Some(source)) if node.domain_id != source.source.domain_hint => {
                        node.domain_id.clone()
                    }
                    _ => domain_id.clone(),
                };
                let node = Node {
                    id: node_id.clone(),
                    domain_id,
                    kind: record.kind.clone(),
                    title: record.title.clone(),
                    summary: record.summary.clone(),
                    properties: record.properties.clone(),
                    confidence: record.confidence,
                    user_locked: false,
                    archived: before.as_ref().is_some_and(|node| node.archived),
                    created_at: before
                        .as_ref()
                        .map(|item| item.created_at.clone())
                        .unwrap_or_else(|| time.clone()),
                    updated_at: time.clone(),
                };
                if before
                    .as_ref()
                    .is_some_and(|before| before.domain_id != node.domain_id)
                {
                    crate::mutation::note_incident_domains(tx, &scope, &node_id, &mut journal)?;
                }
                save_node(tx, &node)?;
                journal.record(
                    "ingest",
                    Entity::Node,
                    &node_id,
                    before.as_ref(),
                    Some(&node),
                )?;
            }

            if existing.is_none() {
                let link = NodeSource {
                    node_id: node_id.clone(),
                    source_id: source_id.clone(),
                };
                tx.execute(
                    "INSERT INTO node_sources VALUES (?1,?2)",
                    params![link.node_id, link.source_id],
                )?;
                journal.record("ingest", Entity::NodeSource, &link.key(), None, Some(&link))?;
            }
            results.push(IngestResult {
                source_id,
                node_id,
                status: if existing.is_some() {
                    IngestStatus::Updated
                } else {
                    IngestStatus::Created
                },
                pdf_replacement_deferred: false,
            });
        }

        for ((record, result), domain_id) in records.iter().zip(&results).zip(source_domains) {
            if result.status == IngestStatus::Unchanged
                || (record.links.is_empty() && !record.links_complete)
            {
                continue;
            }
            if preserve_domains
                && source_node(tx, &scope, &result.source_id)?.domain_id != domain_id
            {
                continue;
            }
            let mut retained = HashSet::new();
            for link in &record.links {
                let device = link.target.device_id.as_ref().unwrap_or(&record.device_id);
                let connector = link
                    .target
                    .connector
                    .as_deref()
                    .unwrap_or(&record.connector);
                let target = scoped_source(
                    tx,
                    &scope,
                    connector,
                    &link.target.external_id,
                    device.as_deref(),
                )?
                .ok_or(Error::NotFound("Ingest link target not found"))?;
                let target_node = source_node(tx, &scope, &target.source.id)?;
                if result.node_id == target_node.id || target_node.archived {
                    continue;
                }
                if preserve_domains
                    && (target.source.domain_hint != domain_id
                        || target_node.domain_id != domain_id)
                {
                    continue;
                }
                journal.domains.insert(target.source.domain_hint);
                let before = edge_for_pair(tx, &result.node_id, &target_node.id, &link.relation)?;
                if before.as_ref().is_some_and(|edge| {
                    edge.user_locked
                        || edge.id.starts_with(crate::auto_links::EDGE_PREFIX)
                        || edge.source_id.as_ref() != Some(&result.source_id)
                }) {
                    continue;
                }
                let edge = Edge {
                    id: before
                        .as_ref()
                        .map(|edge| edge.id.clone())
                        .unwrap_or_else(id),
                    from_node_id: result.node_id.clone(),
                    to_node_id: target_node.id,
                    relation: link.relation.clone(),
                    weight: link.weight,
                    user_locked: false,
                    source_id: Some(result.source_id.clone()),
                    created_at: before
                        .as_ref()
                        .map(|edge| edge.created_at.clone())
                        .unwrap_or_else(|| time.clone()),
                };
                note_edge_domains(tx, &scope, &edge, &mut journal)?;
                retained.insert(edge.id.clone());
                save_edge(tx, &edge)?;
                journal.record(
                    "ingest",
                    Entity::Edge,
                    &edge.id,
                    before.as_ref(),
                    Some(&edge),
                )?;
            }
            if record.links_complete {
                let mut query = tx.prepare_cached(&format!(
                    "SELECT {EDGE_COLUMNS} FROM edges e {ENDPOINTS}
                     WHERE e.source_id=?1 AND e.from_node_id=?2 AND e.user_locked=0
                     AND e.id NOT GLOB (?4 || '*')
                     AND a.domain_id IN (SELECT value FROM json_each(?3))
                     AND b.domain_id IN (SELECT value FROM json_each(?3))"
                ))?;
                let owned = query
                    .query_map(
                        params![
                            result.source_id,
                            result.node_id,
                            scope.json,
                            crate::auto_links::EDGE_PREFIX
                        ],
                        edge_row,
                    )?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                for stale in owned.iter().filter(|edge| !retained.contains(&edge.id)) {
                    note_edge_domains(tx, &scope, stale, &mut journal)?;
                    tx.execute("DELETE FROM edges WHERE id=?1", [&stale.id])?;
                    journal.record("ingest", Entity::Edge, &stale.id, Some(stale), None)?;
                }
            }
        }

        let batch_id = if journal.is_empty() {
            None
        } else {
            let batch = id();
            journal.store(
                tx,
                &batch,
                client,
                &time,
                &format!("connector:{}", client.id),
                None,
            )?;
            Some(batch)
        };
        Ok(IngestBatch { results, batch_id })
    }
}
