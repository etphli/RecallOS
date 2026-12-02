use crate::{
    access::Scope,
    clarification::require_pending,
    encode, id, now,
    read::find_node,
    require_text,
    storage::{
        edge_row, json_column, node_row, refresh_fts, save_edge, save_node, save_source,
        stored_source_row, StoredSource, EDGE_COLUMNS, ENDPOINTS, NODE_COLUMNS, SOURCE_COLUMNS,
    },
    validate_confidence, validate_weight, Batch, BatchInput, BatchStatus, Change,
    ClarificationResolution, Client, Edge, Entity, Error, Node, Operation, Proposal, Result, Store,
    WritePolicy,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Entry {
    op: String,
    change: Change,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct NodeSource {
    pub(crate) node_id: String,
    pub(crate) source_id: String,
}

impl NodeSource {
    pub(crate) fn key(&self) -> String {
        format!("{}/{}", self.node_id, self.source_id)
    }
}

#[derive(Default)]
pub(crate) struct Journal {
    entries: Vec<Entry>,
    pub(crate) domains: BTreeSet<String>,
    refresh: BTreeSet<String>,
}

impl Journal {
    pub(crate) fn record<T: PartialEq + Serialize>(
        &mut self,
        op: &str,
        entity: Entity,
        id: &str,
        before: Option<&T>,
        after: Option<&T>,
    ) -> Result<()> {
        if before != after {
            self.entries.push(Entry {
                op: op.to_owned(),
                change: Change {
                    entity,
                    id: id.to_owned(),
                    before: before.map(serde_json::to_value).transpose()?,
                    after: after.map(serde_json::to_value).transpose()?,
                },
            });
        }
        Ok(())
    }

    fn changes(&self) -> Vec<Change> {
        self.entries
            .iter()
            .map(|entry| entry.change.clone())
            .collect()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(crate) fn refresh_node(&mut self, node_id: &str) {
        self.refresh.insert(node_id.to_owned());
    }

    pub(crate) fn flush_fts(&self, db: &Connection) -> Result<()> {
        for node in &self.refresh {
            refresh_fts(db, node)?;
        }
        Ok(())
    }

    pub(crate) fn store(
        &self,
        db: &Connection,
        batch_id: &str,
        client: &Client,
        time: &str,
        actor: &str,
        reverts_batch_id: Option<&str>,
    ) -> Result<()> {
        self.flush_fts(db)?;
        db.execute(
            "INSERT INTO audit_batches VALUES (?1,?2,?3,?4,?5,?6)",
            params![
                batch_id,
                client.id,
                actor,
                encode(&self.domains)?,
                time,
                reverts_batch_id
            ],
        )?;
        let mut statement =
            db.prepare_cached("INSERT INTO audit_log VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)")?;
        for (index, entry) in self.entries.iter().enumerate() {
            let change = &entry.change;
            statement.execute(params![
                id(),
                batch_id,
                index,
                actor,
                entry.op,
                encode(&change.entity)?,
                change.id,
                change.before.as_ref().map(encode).transpose()?,
                change.after.as_ref().map(encode).transpose()?,
                time,
            ])?;
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct PreviewState {
    changes: Vec<Change>,
    domains: BTreeSet<String>,
}

impl From<&Journal> for PreviewState {
    fn from(journal: &Journal) -> Self {
        Self {
            changes: journal.changes(),
            domains: journal.domains.clone(),
        }
    }
}

struct Prepared {
    operations: Vec<Operation>,
    time: String,
    expected: Option<PreviewState>,
}

fn generated_ids(operations: &[Operation]) -> Vec<Operation> {
    operations
        .iter()
        .cloned()
        .map(|mut op| {
            if let Operation::CreateNode { id: field, .. }
            | Operation::LinkNodes { id: field, .. } = &mut op
            {
                field.get_or_insert_with(id);
            }
            op
        })
        .collect()
}

fn validate_operations(operations: &[Operation]) -> Result<()> {
    if operations.is_empty() || operations.len() > 100 {
        return Err(Error::Invalid(
            "An edit batch must contain 1 to 100 operations",
        ));
    }
    for operation in operations {
        match operation {
            Operation::CreateNode {
                id,
                kind,
                title,
                confidence,
                ..
            } => {
                validate_new_id(id)?;
                require_text(kind, 80, "Invalid node kind")?;
                require_text(title, 1024, "Invalid node title")?;
                validate_confidence(*confidence)?;
            }
            Operation::UpdateNode {
                kind,
                title,
                confidence,
                ..
            } => {
                if let Some(kind) = kind {
                    require_text(kind, 80, "Invalid node kind")?;
                }
                if let Some(title) = title {
                    require_text(title, 1024, "Invalid node title")?;
                }
                if let Some(confidence) = confidence {
                    validate_confidence(*confidence)?;
                }
            }
            Operation::MergeNodes {
                source_id,
                target_id,
            } if source_id == target_id => {
                return Err(Error::Invalid("Merge requires two different nodes"));
            }
            Operation::LinkNodes {
                id,
                from_node_id,
                to_node_id,
                relation,
                weight,
            } => {
                validate_new_id(id)?;
                if from_node_id == to_node_id {
                    return Err(Error::Invalid("Link requires two different nodes"));
                }
                require_text(relation, 80, "Invalid edge relation")?;
                validate_weight(*weight)?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn validate_new_id(id: &Option<String>) -> Result<()> {
    if let Some(id) = id {
        if uuid::Uuid::parse_str(id)
            .ok()
            .is_none_or(|uuid| uuid.hyphenated().to_string() != *id)
        {
            return Err(Error::Invalid("New object IDs must be lowercase UUIDs"));
        }
    }
    Ok(())
}

fn require_domain(scope: &Scope, db: &Connection, domain: &str) -> Result<()> {
    if !db
        .prepare_cached(
            "SELECT 1 FROM domains WHERE id=?1 AND id IN (SELECT value FROM json_each(?2))",
        )?
        .exists(params![domain, scope.json])?
    {
        return Err(Error::Forbidden(
            "Destination domain is outside the caller's grants",
        ));
    }
    Ok(())
}

pub(crate) fn edge_for_pair(
    db: &Connection,
    from: &str,
    to: &str,
    relation: &str,
) -> Result<Option<Edge>> {
    Ok(db.query_row(
        &format!("SELECT {EDGE_COLUMNS} FROM edges e WHERE from_node_id=?1 AND to_node_id=?2 AND relation=?3"),
        params![from,to,relation], edge_row,
    ).optional()?)
}

fn scoped_edge(db: &Connection, scope: &Scope, edge_id: &str) -> Result<Edge> {
    db.query_row(
        &format!(
            "SELECT {EDGE_COLUMNS} FROM edges e {ENDPOINTS}
         LEFT JOIN sources s ON s.id=e.source_id WHERE e.id=?1
         AND a.domain_id IN (SELECT value FROM json_each(?2))
         AND b.domain_id IN (SELECT value FROM json_each(?2))
         AND (s.id IS NULL OR s.domain_hint IN (SELECT value FROM json_each(?2)))"
        ),
        params![edge_id, scope.json],
        edge_row,
    )
    .optional()?
    .ok_or(Error::NotFound("Edge not found"))
}

fn incident_edges(db: &Connection, scope: &Scope, node_id: &str) -> Result<Vec<Edge>> {
    let inaccessible = db
        .prepare_cached(&format!(
            "SELECT 1 FROM edges e {ENDPOINTS} LEFT JOIN sources s ON s.id=e.source_id
         WHERE (a.id=?1 OR b.id=?1) AND (
           a.domain_id NOT IN (SELECT value FROM json_each(?2)) OR
           b.domain_id NOT IN (SELECT value FROM json_each(?2)) OR
           s.domain_hint NOT IN (SELECT value FROM json_each(?2)))"
        ))?
        .exists(params![node_id, scope.json])?;
    if inaccessible {
        return Err(Error::NotFound(
            "An incident edge is outside the caller's grants",
        ));
    }
    let mut statement = db.prepare_cached(&format!(
        "SELECT {EDGE_COLUMNS} FROM edges e {ENDPOINTS}
         LEFT JOIN sources s ON s.id=e.source_id
         WHERE (a.id=?1 OR b.id=?1) AND a.domain_id IN (SELECT value FROM json_each(?2))
         AND b.domain_id IN (SELECT value FROM json_each(?2))
         AND (s.id IS NULL OR s.domain_hint IN (SELECT value FROM json_each(?2)))
         ORDER BY e.id"
    ))?;
    let rows = statement.query_map(params![node_id, scope.json], edge_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn note_incident_domains(
    db: &Connection,
    scope: &Scope,
    node_id: &str,
    journal: &mut Journal,
) -> Result<()> {
    for edge in incident_edges(db, scope, node_id)? {
        note_edge_domains(db, scope, &edge, journal)?;
    }
    Ok(())
}

pub(crate) fn note_edge_domains(
    db: &Connection,
    scope: &Scope,
    edge: &Edge,
    journal: &mut Journal,
) -> Result<()> {
    for node_id in [&edge.from_node_id, &edge.to_node_id] {
        journal
            .domains
            .insert(find_node(db, scope, node_id)?.domain_id);
    }
    if let Some(source_id) = &edge.source_id {
        let source_domain = db.query_row(
            "SELECT domain_hint FROM sources WHERE id=?1 AND domain_hint IN (SELECT value FROM json_each(?2))",
            params![source_id, scope.json], |row| row.get::<_, String>(0),
        ).optional()?.ok_or(Error::NotFound("Edge source not found"))?;
        journal.domains.insert(source_domain);
    }
    Ok(())
}

struct Edit<'a> {
    db: &'a Connection,
    scope: Scope,
    journal: Journal,
    time: &'a str,
    background: bool,
}

impl Edit<'_> {
    fn node(&mut self, id: &str) -> Result<Node> {
        let node = find_node(self.db, &self.scope, id)?;
        self.journal.domains.insert(node.domain_id.clone());
        Ok(node)
    }

    fn editable_node(&mut self, id: &str) -> Result<Node> {
        let node = self.node(id)?;
        if self.background && node.user_locked {
            return Err(Error::Conflict(
                "Background edits cannot overwrite locked nodes",
            ));
        }
        Ok(node)
    }

    fn save_edit(&mut self, op: &str, before: &Node, mut after: Node) -> Result<()> {
        after.user_locked |= !self.background;
        after.updated_at = self.time.to_owned();
        save_node(self.db, &after)?;
        self.journal.refresh_node(&after.id);
        self.journal
            .record(op, Entity::Node, &after.id, Some(before), Some(&after))
    }

    fn perform(&mut self, op: &Operation) -> Result<()> {
        match op {
            Operation::CreateNode {
                id,
                domain_id,
                kind,
                title,
                summary,
                properties,
                confidence,
            } => {
                require_domain(&self.scope, self.db, domain_id)?;
                let id = id.as_ref().expect("prepared create_node ID");
                if self
                    .db
                    .prepare_cached("SELECT 1 FROM nodes WHERE id=?1")?
                    .exists([id])?
                {
                    return Err(Error::Conflict("Cannot create node with this ID"));
                }
                let node = Node {
                    id: id.clone(),
                    domain_id: domain_id.clone(),
                    kind: kind.clone(),
                    title: title.clone(),
                    summary: summary.clone(),
                    properties: properties.clone(),
                    confidence: *confidence,
                    user_locked: !self.background,
                    archived: false,
                    created_at: self.time.to_owned(),
                    updated_at: self.time.to_owned(),
                };
                save_node(self.db, &node)?;
                self.journal.domains.insert(domain_id.clone());
                self.journal.refresh_node(id);
                self.journal
                    .record("create_node", Entity::Node, id, None, Some(&node))
            }
            Operation::UpdateNode {
                id,
                kind,
                title,
                summary,
                properties,
                confidence,
            } => {
                let before = self.editable_node(id)?;
                let mut after = before.clone();
                if let Some(kind) = kind {
                    after.kind.clone_from(kind);
                }
                if let Some(title) = title {
                    after.title.clone_from(title);
                }
                if let Some(summary) = summary {
                    after.summary.clone_from(summary);
                }
                if let Some(properties) = properties {
                    after.properties.extend(properties.clone());
                }
                if let Some(confidence) = confidence {
                    after.confidence = *confidence;
                }
                self.save_edit("update_node", &before, after)
            }
            Operation::MoveNodeDomain { id, domain_id } => {
                let before = self.editable_node(id)?;
                require_domain(&self.scope, self.db, domain_id)?;
                for edge in incident_edges(self.db, &self.scope, id)? {
                    note_edge_domains(self.db, &self.scope, &edge, &mut self.journal)?;
                }
                let mut after = before.clone();
                after.domain_id.clone_from(domain_id);
                self.journal.domains.insert(domain_id.clone());
                self.save_edit("move_domain", &before, after)
            }
            Operation::ArchiveNode { id } => {
                let before = self.editable_node(id)?;
                let mut after = before.clone();
                after.archived = true;
                self.save_edit("archive_node", &before, after)
            }
            Operation::LinkNodes {
                id,
                from_node_id,
                to_node_id,
                relation,
                weight,
            } => {
                let a = self.node(from_node_id)?;
                let b = self.node(to_node_id)?;
                if a.archived || b.archived {
                    return Err(Error::Conflict("Cannot link archived nodes"));
                }
                let id = id.as_ref().expect("prepared link_nodes ID");
                if edge_for_pair(self.db, &a.id, &b.id, relation)?.is_some()
                    || self
                        .db
                        .prepare_cached("SELECT 1 FROM edges WHERE id=?1")?
                        .exists([id])?
                {
                    return Err(Error::Conflict("This link or edge ID already exists"));
                }
                let edge = Edge {
                    id: id.clone(),
                    from_node_id: a.id,
                    to_node_id: b.id,
                    relation: relation.clone(),
                    weight: *weight,
                    user_locked: !self.background,
                    source_id: None,
                    created_at: self.time.to_owned(),
                };
                save_edge(self.db, &edge)?;
                self.journal
                    .record("create_edge", Entity::Edge, id, None, Some(&edge))
            }
            Operation::UnlinkNodes { id } => {
                let edge = scoped_edge(self.db, &self.scope, id)?;
                if self.background && edge.user_locked {
                    return Err(Error::Conflict(
                        "Background edits cannot remove locked edges",
                    ));
                }
                note_edge_domains(self.db, &self.scope, &edge, &mut self.journal)?;
                self.db.execute("DELETE FROM edges WHERE id=?1", [id])?;
                self.journal
                    .record("delete_edge", Entity::Edge, id, Some(&edge), None)
            }
            Operation::MergeNodes {
                source_id,
                target_id,
            } => self.merge(source_id, target_id),
        }
    }

    fn merge(&mut self, source_id: &str, target_id: &str) -> Result<()> {
        let source = self.editable_node(source_id)?;
        let target = self.editable_node(target_id)?;
        if source.archived || target.archived || source.domain_id != target.domain_id {
            return Err(Error::Conflict(
                "Merge requires two active nodes in the same domain",
            ));
        }
        for edge in incident_edges(self.db, &self.scope, source_id)? {
            if self.background && edge.user_locked {
                return Err(Error::Conflict("Background edits cannot move locked edges"));
            }
            note_edge_domains(self.db, &self.scope, &edge, &mut self.journal)?;
            let mut moved = edge.clone();
            if moved.from_node_id == source_id {
                moved.from_node_id = target_id.to_owned();
            }
            if moved.to_node_id == source_id {
                moved.to_node_id = target_id.to_owned();
            }
            if moved.from_node_id == moved.to_node_id
                || edge_for_pair(
                    self.db,
                    &moved.from_node_id,
                    &moved.to_node_id,
                    &moved.relation,
                )?
                .is_some()
            {
                self.db
                    .execute("DELETE FROM edges WHERE id=?1", [&edge.id])?;
                self.journal
                    .record("merge_nodes", Entity::Edge, &edge.id, Some(&edge), None)?;
            } else {
                moved.user_locked |= !self.background;
                save_edge(self.db, &moved)?;
                self.journal.record(
                    "merge_nodes",
                    Entity::Edge,
                    &edge.id,
                    Some(&edge),
                    Some(&moved),
                )?;
            }
        }

        if self
            .db
            .prepare_cached(
                "SELECT 1 FROM node_sources ns JOIN sources s ON s.id=ns.source_id
             WHERE ns.node_id=?1 AND s.domain_hint NOT IN (SELECT value FROM json_each(?2))",
            )?
            .exists(params![source_id, self.scope.json])?
        {
            return Err(Error::NotFound(
                "Linked provenance is outside the caller's grants",
            ));
        }
        let mut statement = self.db.prepare_cached(
            "SELECT s.id,s.domain_hint FROM node_sources ns JOIN sources s ON s.id=ns.source_id
             WHERE ns.node_id=?1 AND s.domain_hint IN (SELECT value FROM json_each(?2))
             ORDER BY s.id",
        )?;
        let rows = statement.query_map(params![source_id, self.scope.json], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let sources = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        for (evidence_id, domain) in sources {
            self.journal.domains.insert(domain);
            let original = NodeSource {
                node_id: source_id.to_owned(),
                source_id: evidence_id.clone(),
            };
            let moved = NodeSource {
                node_id: target_id.to_owned(),
                source_id: evidence_id,
            };
            if self.db.execute(
                "INSERT INTO node_sources VALUES (?1,?2) ON CONFLICT DO NOTHING",
                params![moved.node_id, moved.source_id],
            )? > 0
            {
                self.journal.record(
                    "merge_nodes",
                    Entity::NodeSource,
                    &moved.key(),
                    None,
                    Some(&moved),
                )?;
            }
            self.db.execute(
                "DELETE FROM node_sources WHERE node_id=?1 AND source_id=?2",
                params![original.node_id, original.source_id],
            )?;
            self.journal.record(
                "merge_nodes",
                Entity::NodeSource,
                &original.key(),
                Some(&original),
                None,
            )?;
        }
        let mut archived = source.clone();
        archived.archived = true;
        self.save_edit("merge_nodes", &source, archived)?;
        let mut combined = target.clone();
        for (key, value) in source.properties {
            combined.properties.entry(key).or_insert(value);
        }
        self.save_edit("merge_nodes", &target, combined)
    }
}

fn build_journal(
    db: &Connection,
    grants: &[String],
    prepared: &Prepared,
    background: bool,
) -> Result<Journal> {
    let mut edit = Edit {
        db,
        scope: Scope::select(grants, None)?,
        journal: Journal::default(),
        time: &prepared.time,
        background,
    };
    for op in &prepared.operations {
        edit.perform(op)?;
    }
    if prepared
        .expected
        .as_ref()
        .is_some_and(|s| *s != PreviewState::from(&edit.journal))
    {
        return Err(Error::Conflict("The graph changed. Request a new preview"));
    }
    Ok(edit.journal)
}

fn batch(id: String, journal: Journal, status: BatchStatus) -> Batch {
    Batch {
        batch_id: id,
        changes: journal.changes(),
        status,
        preview_token: None,
        proposal_id: None,
    }
}

fn retrieve_preview(db: &Connection, client: &Client, input: &BatchInput) -> Result<Prepared> {
    let Some(token) = &input.preview_token else {
        return Ok(Prepared {
            operations: generated_ids(&input.operations),
            time: now(),
            expected: None,
        });
    };

    let (ops, prepared) = db
        .query_row(
            "SELECT input_json,prepared_json,changes_json,operation_time FROM edit_previews
         WHERE id=?1 AND client_id=?2 AND expires_at > unixepoch()",
            params![token, client.id],
            |row| {
                Ok((
                    json_column::<Vec<Operation>>(row, 0)?,
                    Prepared {
                        operations: json_column(row, 1)?,
                        expected: Some(json_column(row, 2)?),
                        time: row.get(3)?,
                    },
                ))
            },
        )
        .optional()?
        .ok_or(Error::Conflict("Preview expired or was already used"))?;
    if ops != input.operations {
        return Err(Error::Conflict("Operations differ from the preview"));
    }
    Ok(prepared)
}

impl Store {
    pub fn resolve_clarification(
        &mut self,
        client: &Client,
        node_id: &str,
        input: ClarificationResolution,
    ) -> Result<Batch> {
        client.require_auto_writer()?;
        let scope = Scope::select(&client.allowed_domains, None)?;
        let tx = self.transaction()?;
        let time = now();
        let (before, source_domain) =
            require_pending(&tx, &scope, node_id, &input.revision, &time)?;
        require_domain(&scope, &tx, &input.domain_id)?;
        let mut edit = Edit {
            db: &tx,
            scope,
            journal: Journal::default(),
            time: &time,
            background: false,
        };
        edit.journal.domains.extend([
            before.domain_id.clone(),
            input.domain_id.clone(),
            source_domain,
        ]);
        if before.domain_id != input.domain_id {
            note_incident_domains(&tx, &edit.scope, node_id, &mut edit.journal).map_err(
                |error| match error {
                    Error::NotFound(_) => {
                        Error::Forbidden("Cannot move this item with the current grants")
                    }
                    other => other,
                },
            )?;
        }
        let mut after = before.clone();
        after.domain_id = input.domain_id;
        edit.save_edit("resolve_clarification", &before, after)?;
        let batch_id = id();
        edit.journal.store(
            &tx,
            &batch_id,
            client,
            &time,
            &format!("api_client:{}", client.id),
            None,
        )?;
        let result = batch(batch_id, edit.journal, BatchStatus::Applied);
        tx.commit()?;
        Ok(result)
    }

    pub fn validate_batch(&mut self, client: &Client, operations: &[Operation]) -> Result<()> {
        client.require_writer()?;
        validate_operations(operations)?;
        let tx = self.transaction()?;
        let prepared = Prepared {
            operations: generated_ids(operations),
            time: now(),
            expected: None,
        };
        build_journal(&tx, &client.allowed_domains, &prepared, false)?;
        tx.rollback()?;
        Ok(())
    }

    pub fn preview(&mut self, client: &Client, input: &BatchInput) -> Result<Batch> {
        client.require_writer()?;
        validate_operations(&input.operations)?;
        let mut tx = self.transaction()?;
        let prepared = Prepared {
            operations: generated_ids(&input.operations),
            time: now(),
            expected: None,
        };
        let mut sandbox = tx.savepoint()?;
        let journal = build_journal(&sandbox, &client.allowed_domains, &prepared, false)?;
        sandbox.rollback()?;
        sandbox.commit()?;

        let token = uuid::Uuid::new_v4().to_string();
        tx.execute(
            "DELETE FROM edit_previews WHERE expires_at <= unixepoch()",
            [],
        )?;
        tx.execute(
            "INSERT INTO edit_previews VALUES (?1,?2,?3,?4,?5,?6,unixepoch()+900)",
            params![
                token,
                client.id,
                encode(&input.operations)?,
                encode(&prepared.operations)?,
                encode(&PreviewState::from(&journal))?,
                prepared.time
            ],
        )?;
        tx.commit()?;
        let mut result = batch(id(), journal, BatchStatus::Preview);
        result.preview_token = Some(token);
        Ok(result)
    }

    pub fn apply(&mut self, client: &Client, input: &BatchInput) -> Result<Batch> {
        client.require_writer()?;
        validate_operations(&input.operations)?;
        let mut tx = self.transaction()?;
        let prepared = retrieve_preview(&tx, client, input)?;
        let batch_id = id();
        let mut result = if client.write_policy == WritePolicy::ProposeOnly {
            let mut sandbox = tx.savepoint()?;
            let journal = build_journal(&sandbox, &client.allowed_domains, &prepared, false)?;
            sandbox.rollback()?;
            sandbox.commit()?;
            tx.execute(
                "INSERT INTO proposals (id,client_id,prepared_json,changes_json,operation_time,domains_json,created_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![batch_id,client.id,encode(&prepared.operations)?,
                    encode(&PreviewState::from(&journal))?,prepared.time,encode(&journal.domains)?,now()],
            )?;
            let mut proposal = batch(batch_id, journal, BatchStatus::Proposed);
            proposal.proposal_id = Some(proposal.batch_id.clone());
            proposal
        } else {
            let journal = build_journal(&tx, &client.allowed_domains, &prepared, false)?;
            journal.store(
                &tx,
                &batch_id,
                client,
                &now(),
                &format!("api_client:{}", client.id),
                None,
            )?;
            batch(batch_id, journal, BatchStatus::Applied)
        };
        if let Some(token) = &input.preview_token {
            tx.execute("DELETE FROM edit_previews WHERE id=?1", [token])?;
        }
        tx.commit()?;
        result.preview_token = None;
        Ok(result)
    }

    pub fn finish_background(
        &mut self,
        client: &Client,
        domain: &str,
        operations: &[Operation],
        checkpoint: crate::BackgroundCheckpoint<'_>,
    ) -> Result<()> {
        use crate::BackgroundCheckpoint;
        client.require_auto_writer()?;
        let domains = [domain.to_owned()];
        Scope::select(&client.allowed_domains, Some(&domains))?;
        if !operations.is_empty() {
            validate_operations(operations)?;
        }
        let tx = self.transaction()?;
        match checkpoint {
            BackgroundCheckpoint::Source { id, synced_at } => {
                if tx.execute(
                    "INSERT INTO codex_sources SELECT id,synced_at FROM sources WHERE id=?1 AND synced_at=?2 AND domain_hint=?3
                     ON CONFLICT(source_id) DO UPDATE SET synced_at=excluded.synced_at
                     WHERE codex_sources.synced_at<>excluded.synced_at",
                    params![id,synced_at,domain],
                )? == 0 {
                    return Err(Error::Conflict("Source changed or has already been processed"));
                }
            }
            BackgroundCheckpoint::Profile { domain_id, context_hash } => {
                if domain_id != domain {
                    return Err(Error::Forbidden("Profile scope changed"));
                }
                if tx.execute(
                    "INSERT INTO codex_profiles VALUES (?1,?2)
                     ON CONFLICT(domain_id) DO UPDATE SET context_hash=excluded.context_hash
                     WHERE codex_profiles.context_hash<>excluded.context_hash",
                    params![domain,context_hash],
                )? == 0 {
                    return Ok(());
                }
            }
        }
        if !operations.is_empty() {
            let prepared = Prepared {
                operations: generated_ids(operations),
                time: now(),
                expected: None,
            };
            let journal = build_journal(&tx, &domains, &prepared, true)?;
            let batch_id = id();
            journal.store(&tx, &batch_id, client, &now(), "codex_worker", None)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn proposals(&self, client: &Client) -> Result<Vec<Proposal>> {
        client.require_writer()?;
        let scope = Scope::select(&client.allowed_domains, None)?;
        let mut statement = self.db.prepare(
            "SELECT id,client_id,prepared_json,changes_json,created_at FROM proposals p WHERE status='pending'
             AND (?1 OR client_id=?2)
             AND NOT EXISTS (SELECT 1 FROM json_each(p.domains_json) d
                             WHERE d.value NOT IN (SELECT value FROM json_each(?3)))
             ORDER BY created_at DESC,id DESC LIMIT 500"
        )?;
        let rows = statement.query_map(params![client.is_admin, client.id, scope.json], |row| {
            let state: PreviewState = json_column(row, 3)?;
            Ok(Proposal {
                id: row.get(0)?,
                client_id: row.get(1)?,
                operations: json_column(row, 2)?,
                changes: state.changes,
                created_at: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn review_proposal(
        &mut self,
        client: &Client,
        proposal_id: &str,
        approve: bool,
    ) -> Result<Option<Batch>> {
        client.require_admin()?;
        let scope = Scope::select(&client.allowed_domains, None)?;
        let tx = self.transaction()?;
        let prepared = tx.query_row(
            "SELECT prepared_json,changes_json,operation_time FROM proposals p WHERE id=?1 AND status='pending'
             AND NOT EXISTS (SELECT 1 FROM json_each(p.domains_json) d
                             WHERE d.value NOT IN (SELECT value FROM json_each(?2)))",
            params![proposal_id,scope.json],
            |row| Ok(Prepared { operations: json_column(row,0)?, expected: Some(json_column(row,1)?),
                time: row.get(2)? }),
        ).optional()?.ok_or(Error::NotFound("Proposal not found"))?;
        let applied = if approve {
            client.require_auto_writer()?;
            let journal = build_journal(&tx, &client.allowed_domains, &prepared, false)?;
            let batch_id = id();
            journal.store(
                &tx,
                &batch_id,
                client,
                &now(),
                &format!("api_client:{}", client.id),
                None,
            )?;
            Some(batch(batch_id, journal, BatchStatus::Applied))
        } else {
            None
        };
        tx.execute(
            "UPDATE proposals SET status=?1 WHERE id=?2",
            params![if approve { "applied" } else { "rejected" }, proposal_id],
        )?;
        tx.commit()?;
        Ok(applied)
    }

    pub fn revert(&mut self, client: &Client, batch_id: &str) -> Result<Batch> {
        client.require_auto_writer()?;
        let scope = Scope::select(&client.allowed_domains, None)?;
        let tx = self.transaction()?;
        let domains: BTreeSet<String> = tx
            .query_row(
                "SELECT domains_json FROM audit_batches b WHERE id=?1 AND (?2 OR client_id=?3)
             AND NOT EXISTS (SELECT 1 FROM json_each(b.domains_json) d
                             WHERE d.value NOT IN (SELECT value FROM json_each(?4)))",
                params![batch_id, client.is_admin, client.id, scope.json],
                |row| json_column(row, 0),
            )
            .optional()?
            .ok_or(Error::NotFound("Batch not found"))?;
        if tx
            .prepare_cached("SELECT 1 FROM audit_batches WHERE reverts_batch_id=?1")?
            .exists([batch_id])?
        {
            return Err(Error::Conflict("Batch has already been reverted"));
        }
        let changes = {
            let mut statement = tx.prepare(
                "SELECT entity,target_id,before_json,after_json FROM audit_log WHERE batch_id=?1 ORDER BY sequence DESC"
            )?;
            let rows = statement.query_map([batch_id], |row| {
                Ok(Change {
                    entity: json_column(row, 0)?,
                    id: row.get(1)?,
                    before: if matches!(row.get_ref(2)?, rusqlite::types::ValueRef::Null) {
                        None
                    } else {
                        Some(json_column(row, 2)?)
                    },
                    after: if matches!(row.get_ref(3)?, rusqlite::types::ValueRef::Null) {
                        None
                    } else {
                        Some(json_column(row, 3)?)
                    },
                })
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut journal = Journal {
            domains,
            ..Journal::default()
        };
        for change in changes {
            undo_change(&tx, &scope, &mut journal, &change)?;
            journal.entries.push(Entry {
                op: "revert_batch".to_owned(),
                change: Change {
                    entity: change.entity,
                    id: change.id,
                    before: change.after,
                    after: change.before,
                },
            });
        }
        let undo_id = id();
        journal.store(
            &tx,
            &undo_id,
            client,
            &now(),
            &format!("api_client:{}", client.id),
            Some(batch_id),
        )?;
        tx.commit()?;
        Ok(batch(undo_id, journal, BatchStatus::Applied))
    }
}

fn undo_change(
    db: &Connection,
    scope: &Scope,
    journal: &mut Journal,
    change: &Change,
) -> Result<()> {
    let key = &change.id;
    let conflict = Error::Conflict("Affected records changed after the batch");
    match change.entity {
        Entity::Node => {
            let current = db
                .query_row(
                    &format!(
                        "SELECT {NODE_COLUMNS} FROM nodes n WHERE id=?1
                 AND n.domain_id IN (SELECT value FROM json_each(?2))"
                    ),
                    params![key, scope.json],
                    node_row,
                )
                .optional()?;
            ensure_state(db, "nodes", key, current.as_ref(), change)?;
            if let Some(before) = &change.before {
                let node: Node = serde_json::from_value(before.clone())?;
                if current.is_some_and(|current| current.domain_id != node.domain_id) {
                    for edge in incident_edges(db, scope, key)? {
                        note_edge_domains(db, scope, &edge, journal)?;
                    }
                }
                save_node(db, &node)?;
            } else {
                let dependent = db
                    .prepare_cached(
                        "SELECT 1 FROM edges WHERE from_node_id=?1 OR to_node_id=?1
                     UNION ALL SELECT 1 FROM node_sources WHERE node_id=?1",
                    )?
                    .exists([key])?;
                if dependent {
                    return Err(conflict);
                }
                db.execute("DELETE FROM nodes WHERE id=?1", [key])?;
            }
            journal.refresh_node(key);
        }
        Entity::Edge => {
            let current = match scoped_edge(db, scope, key) {
                Ok(edge) => Some(edge),
                Err(Error::NotFound(_)) => None,
                Err(error) => return Err(error),
            };
            ensure_state(db, "edges", key, current.as_ref(), change)?;
            if let Some(edge) = &current {
                note_edge_domains(db, scope, edge, journal)?;
            }
            if let Some(before) = &change.before {
                let edge: Edge = serde_json::from_value(before.clone())?;
                note_edge_domains(db, scope, &edge, journal)?;
                if edge_for_pair(db, &edge.from_node_id, &edge.to_node_id, &edge.relation)?
                    .is_some_and(|existing| existing.id != *key)
                {
                    return Err(conflict);
                }
                save_edge(db, &edge)?;
            } else {
                db.execute("DELETE FROM edges WHERE id=?1", [key])?;
            }
        }
        Entity::Source => {
            let current = db
                .query_row(
                    &format!(
                        "SELECT {SOURCE_COLUMNS},v.embedding_json FROM sources s
                 LEFT JOIN chunks_vec v ON v.source_id=s.id WHERE s.id=?1
                 AND s.domain_hint IN (SELECT value FROM json_each(?2))"
                    ),
                    params![key, scope.json],
                    stored_source_row,
                )
                .optional()?;
            ensure_state(db, "sources", key, current.as_ref(), change)?;
            let mut statement = db.prepare_cached(
                "SELECT n.id,n.domain_id FROM node_sources ns JOIN nodes n ON n.id=ns.node_id WHERE ns.source_id=?1"
            )?;
            let rows = statement.query_map([key], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (node_id, domain) = row?;
                require_domain(scope, db, &domain)?;
                journal.domains.insert(domain);
                journal.refresh_node(&node_id);
            }
            if let Some(before) = &change.before {
                save_source(db, &serde_json::from_value::<StoredSource>(before.clone())?)?;
            } else {
                let dependent = db.prepare_cached(
                    "SELECT 1 FROM edges WHERE source_id=?1 UNION ALL SELECT 1 FROM node_sources WHERE source_id=?1"
                )?.exists([key])?;
                if dependent {
                    return Err(conflict);
                }
                db.execute("DELETE FROM sources WHERE id=?1", [key])?;
            }
        }
        Entity::NodeSource => {
            let link: NodeSource = serde_json::from_value(
                change
                    .before
                    .as_ref()
                    .or(change.after.as_ref())
                    .expect("journaled node source")
                    .clone(),
            )?;
            journal
                .domains
                .insert(find_node(db, scope, &link.node_id)?.domain_id);
            let domain: String = db.query_row(
                "SELECT domain_hint FROM sources WHERE id=?1 AND domain_hint IN (SELECT value FROM json_each(?2))",
                params![link.source_id,scope.json], |row| row.get(0),
            ).optional()?.ok_or(conflict)?;
            journal.domains.insert(domain);
            let exists = db
                .prepare_cached("SELECT 1 FROM node_sources WHERE node_id=?1 AND source_id=?2")?
                .exists(params![link.node_id, link.source_id])?;
            if exists != change.after.is_some() {
                return Err(Error::Conflict("Affected records changed after the batch"));
            }
            if change.before.is_some() {
                db.execute(
                    "INSERT INTO node_sources VALUES (?1,?2)",
                    params![link.node_id, link.source_id],
                )?;
            } else {
                db.execute(
                    "DELETE FROM node_sources WHERE node_id=?1 AND source_id=?2",
                    params![link.node_id, link.source_id],
                )?;
            }
            journal.refresh_node(&link.node_id);
        }
    }
    Ok(())
}

fn ensure_state<T: Serialize>(
    db: &Connection,
    table: &str,
    key: &str,
    current: Option<&T>,
    change: &Change,
) -> Result<()> {
    if current.map(serde_json::to_value).transpose()? != change.after
        || (current.is_none()
            && db
                .prepare_cached(&format!("SELECT 1 FROM {table} WHERE id=?1"))?
                .exists([key])?)
    {
        return Err(Error::Conflict("Affected records changed after the batch"));
    }
    Ok(())
}
