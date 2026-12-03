use std::collections::{HashMap, HashSet};

use serde_json::Value;
use uuid::{Uuid, Version};

use crate::{CodexError, Operation, Proposal, ProposalRequest, ProposalTask};

const MAX_DOCUMENT_BYTES: usize = 64 * 1024;

pub(crate) fn check_request(request: &ProposalRequest) -> Result<(), CodexError> {
    if request.document.as_ref().is_some_and(|document| {
        !matches!(request.task, ProposalTask::Chat { .. })
            || document.name.trim().is_empty()
            || document.name.len() > 255
            || matches!(document.name.as_str(), "." | "..")
            || document.name.contains(['/', '\\', ':'])
            || document.name.chars().any(char::is_control)
            || document.text.len() > MAX_DOCUMENT_BYTES
            || document.text.contains('\0')
    }) {
        return Err(CodexError::InvalidRequest(
            "a selected document requires Chat, a plain file name, and up to 64 KiB of text",
        ));
    }
    let domains = &request.allowed_domains;
    let standalone = matches!(&request.task, ProposalTask::Chat { history, .. }
        if history.iter().all(|turn| turn.pending_operations.is_empty()))
        && request.workspace.is_none()
        && request.nodes.is_empty()
        && request.edges.is_empty()
        && request.sources.is_empty();
    if (domains.is_empty() && !standalone)
        || domains.iter().any(|domain| domain.trim().is_empty())
        || request
            .nodes
            .iter()
            .any(|node| !domains.contains(&node.domain_id))
        || request
            .sources
            .iter()
            .any(|source| !domains.contains(&source.domain_id))
    {
        return Err(CodexError::InvalidRequest(
            "context exceeds the allowed domains",
        ));
    }
    if let ProposalTask::Profile { domain } = &request.task
        && (!domains.contains(domain)
            || request.nodes.iter().any(|node| &node.domain_id != domain)
            || request
                .sources
                .iter()
                .any(|source| &source.domain_id != domain))
    {
        return Err(CodexError::InvalidRequest(
            "profile context must be in the selected domain",
        ));
    }
    let ids: HashSet<_> = request.nodes.iter().map(|node| node.id.as_str()).collect();
    let edges: HashSet<_> = request.edges.iter().map(|edge| edge.id.as_str()).collect();
    if ids.len() != request.nodes.len()
        || edges.len() != request.edges.len()
        || request.edges.iter().any(|edge| {
            !ids.contains(edge.from_node_id.as_str()) || !ids.contains(edge.to_node_id.as_str())
        })
    {
        return Err(CodexError::InvalidRequest(
            "context includes duplicate IDs or an edge without both endpoints",
        ));
    }
    Ok(())
}

pub(crate) fn decode(bytes: &[u8], request: &ProposalRequest) -> Result<Proposal, CodexError> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Draft {
        message: String,
        operations: Vec<Value>,
        #[serde(rename = "replacement_text")]
        file_rewrite: Option<String>,
    }

    let Draft {
        message,
        operations,
        file_rewrite,
    } = serde_json::from_slice(bytes).map_err(|_| CodexError::InvalidProposal)?;
    if operations.len() > 100 {
        return Err(CodexError::InvalidProposal);
    }
    let operations = operations
        .into_iter()
        .map(decode_operation)
        .collect::<Result<Vec<_>, _>>()?;
    let proposal = Proposal {
        message,
        operations,
        file_rewrite,
    };
    check_proposal(&proposal, request)?;
    Ok(proposal)
}

pub(crate) fn check_proposal(
    proposal: &Proposal,
    request: &ProposalRequest,
) -> Result<(), CodexError> {
    if proposal.operations.len() > 100
        || proposal.file_rewrite.as_ref().is_some_and(|text| {
            request.document.is_none() || text.len() > MAX_DOCUMENT_BYTES || text.contains('\0')
        })
    {
        return Err(CodexError::InvalidProposal);
    }
    check_operations(&proposal.operations, request)
}

fn decode_operation(mut raw: Value) -> Result<Operation, CodexError> {
    let op = raw.as_object_mut().ok_or(CodexError::InvalidProposal)?;
    let fields: &[&str] = match op.get("op").and_then(Value::as_str) {
        Some("create_node") => &[
            "id",
            "domain_id",
            "kind",
            "title",
            "summary",
            "properties",
            "confidence",
        ],
        Some("update_node") => &["id", "kind", "title", "summary", "properties", "confidence"],
        Some("move_node_domain") => &["id", "domain_id"],
        Some("merge_nodes") => &["source_id", "target_id"],
        Some("link_nodes") => &["id", "from_node_id", "to_node_id", "relation", "weight"],
        Some("unlink_nodes" | "archive_node") => &["id"],
        _ => return Err(CodexError::InvalidProposal),
    };
    if op
        .keys()
        .any(|key| key != "op" && !fields.contains(&key.as_str()))
    {
        return Err(CodexError::InvalidProposal);
    }

    if let Some(properties) = op.remove("properties").filter(|value| !value.is_null()) {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Property {
            key: String,
            value_json: String,
        }
        let properties: Vec<Property> =
            serde_json::from_value(properties).map_err(|_| CodexError::InvalidProposal)?;
        let mut decoded = serde_json::Map::new();
        for Property { key, value_json } in properties {
            let value =
                serde_json::from_str(&value_json).map_err(|_| CodexError::InvalidProposal)?;
            if decoded.insert(key, value).is_some() {
                return Err(CodexError::InvalidProposal);
            }
        }
        op.insert("properties".into(), Value::Object(decoded));
    }
    op.retain(|_, value| !value.is_null());
    serde_json::from_value(raw).map_err(|_| CodexError::InvalidProposal)
}

fn check_operations(operations: &[Operation], request: &ProposalRequest) -> Result<(), CodexError> {
    let background = !matches!(request.task, ProposalTask::Chat { .. });
    let nodes: HashMap<_, _> = request
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    let mut edges: HashMap<_, _> = request
        .edges
        .iter()
        .map(|edge| {
            (
                edge.id.as_str(),
                (
                    edge.from_node_id.as_str(),
                    edge.to_node_id.as_str(),
                    edge.user_locked,
                ),
            )
        })
        .collect();
    let mut domains: HashMap<_, _> = request
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node.domain_id.as_str()))
        .collect();
    let mut known_nodes: HashSet<_> = nodes.keys().copied().collect();
    let mut known_edges: HashSet<_> = edges.keys().copied().collect();

    if let ProposalTask::Profile { domain } = &request.task {
        match operations {
            [] => (),
            [
                Operation::CreateNode {
                    domain_id, kind, ..
                },
            ] if domain_id == domain && kind == "profile_digest" => (),
            [Operation::UpdateNode { id, kind, .. }]
                if kind.as_deref().is_none_or(|kind| kind == "profile_digest")
                    && nodes
                        .get(id.as_str())
                        .is_some_and(|node| node.kind == "profile_digest") => {}
            _ => return Err(CodexError::InvalidProposal),
        }
    }

    let editable = |id: &str| !background || !nodes.get(id).is_some_and(|node| node.user_locked);
    let affected_edges_unlocked = |id: &str| {
        !background
            || request.edges.iter().all(|edge| {
                if edge.from_node_id == id {
                    !edge.user_locked && editable(&edge.to_node_id)
                } else if edge.to_node_id == id {
                    !edge.user_locked && editable(&edge.from_node_id)
                } else {
                    true
                }
            })
    };
    let allowed = |domain: &str| request.allowed_domains.iter().any(|grant| grant == domain);

    for operation in operations {
        match operation {
            Operation::CreateNode {
                id,
                domain_id,
                title,
                kind,
                confidence,
                ..
            } if allowed(domain_id)
                && named(title)
                && named(kind)
                && valid_confidence(*confidence) =>
            {
                if let Some(id) = id {
                    if !fresh_id(id) || !known_nodes.insert(id) {
                        return Err(CodexError::InvalidProposal);
                    }
                    domains.insert(id, domain_id);
                }
            }
            Operation::UpdateNode {
                id,
                title,
                kind,
                confidence,
                ..
            } if domains.contains_key(id.as_str())
                && editable(id)
                && title.as_deref().is_none_or(named)
                && kind.as_deref().is_none_or(named)
                && confidence.is_none_or(valid_confidence) => {}
            Operation::MoveNodeDomain { id, domain_id }
                if domains.contains_key(id.as_str())
                    && allowed(domain_id)
                    && editable(id)
                    && affected_edges_unlocked(id) =>
            {
                domains.insert(id, domain_id);
            }
            Operation::MergeNodes {
                source_id,
                target_id,
            } if source_id != target_id
                && domains.contains_key(source_id.as_str())
                && domains.get(source_id.as_str()) == domains.get(target_id.as_str())
                && editable(source_id)
                && editable(target_id)
                && affected_edges_unlocked(source_id)
                && affected_edges_unlocked(target_id) =>
            {
                domains.remove(source_id.as_str());
            }
            Operation::LinkNodes {
                id,
                from_node_id,
                to_node_id,
                relation,
                weight,
            } if from_node_id != to_node_id
                && domains.contains_key(from_node_id.as_str())
                && domains.contains_key(to_node_id.as_str())
                && editable(from_node_id)
                && editable(to_node_id)
                && named(relation)
                && weight.is_finite()
                && *weight >= 0.0 =>
            {
                if let Some(id) = id {
                    if !fresh_id(id) || !known_edges.insert(id) {
                        return Err(CodexError::InvalidProposal);
                    }
                    edges.insert(id, (from_node_id, to_node_id, false));
                }
            }
            Operation::UnlinkNodes { id }
                if edges.get(id.as_str()).is_some_and(|(from, to, locked)| {
                    !background || (!locked && editable(from) && editable(to))
                }) =>
            {
                edges.remove(id.as_str());
            }
            Operation::ArchiveNode { id }
                if domains.contains_key(id.as_str())
                    && editable(id)
                    && affected_edges_unlocked(id) =>
            {
                domains.remove(id.as_str());
            }
            _ => return Err(CodexError::InvalidProposal),
        }
    }
    Ok(())
}

fn fresh_id(id: &str) -> bool {
    Uuid::parse_str(id)
        .is_ok_and(|uuid| uuid.get_version() == Some(Version::SortRand) && uuid.to_string() == id)
}

fn valid_confidence(confidence: f64) -> bool {
    (0.0..=1.0).contains(&confidence)
}

fn named(value: &str) -> bool {
    !value.trim().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ContextNode, SelectedDocument, SourceExcerpt};
    use serde_json::json;

    fn request(task: ProposalTask) -> ProposalRequest {
        ProposalRequest {
            task,
            allowed_domains: vec!["school".into()],
            nodes: vec![ContextNode {
                id: "school-node".into(),
                domain_id: "school".into(),
                kind: "note".into(),
                title: "Locked".into(),
                summary: String::new(),
                properties: Default::default(),
                user_locked: true,
            }],
            edges: vec![],
            sources: vec![],
            workspace: None,
            document: None,
        }
    }

    fn draft(
        request: &ProposalRequest,
        operations: Value,
        file_rewrite: Value,
    ) -> Result<Proposal, CodexError> {
        let output = json!({ "message": "Draft", "operations": operations, "replacement_text": file_rewrite });
        decode(output.to_string().as_bytes(), request)
    }

    #[test]
    fn locked_rows_cannot_be_changed_by_ingestion_but_chat_can_propose_updates() {
        let ops = json!([{
            "op": "update_node",
            "id": "school-node",
            "title": "Edited",
            "properties": [{ "key": "score", "value_json": "5" }],
        }]);
        assert!(draft(&request(ProposalTask::Ingestion), ops.clone(), Value::Null).is_err());

        let chat = request(ProposalTask::Chat {
            message: "Update my note".into(),
            history: Vec::new(),
        });
        let approved_shape = draft(&chat, ops, Value::Null).unwrap();
        assert_eq!(
            serde_json::to_value(approved_shape).unwrap()["operations"][0]["properties"],
            json!({ "score": 5 })
        );
        assert!(
            draft(
                &chat,
                json!([{ "op": "update_node", "id": "personal-node", "title": "Hidden" }]),
                Value::Null
            )
            .is_err()
        );
        assert!(
            draft(
                &chat,
                json!([{ "op": "move_node_domain", "id": "school-node", "domain_id": "personal" }]),
                Value::Null
            )
            .is_err()
        );
    }

    #[test]
    fn source_scope_and_file_identity_are_checked() {
        let mut chat = request(ProposalTask::Chat {
            message: "Update the note".into(),
            history: Vec::new(),
        });
        chat.sources.push(SourceExcerpt {
            id: "secret".into(),
            domain_id: "personal".into(),
            connector: "fixture".into(),
            text: "Private".into(),
        });
        assert!(check_request(&chat).is_err());
        chat.sources.clear();

        assert!(draft(&chat, json!([]), json!("Unexpected replacement")).is_err());
        chat.document = Some(SelectedDocument {
            name: "../outside.md".into(),
            text: "old".into(),
        });
        assert!(check_request(&chat).is_err());

        chat.document.as_mut().unwrap().name = "picked.md".into();
        assert!(check_request(&chat).is_ok());
        assert_eq!(
            draft(&chat, json!([]), json!("new"))
                .unwrap()
                .file_rewrite
                .as_deref(),
            Some("new")
        );
    }

    #[test]
    fn deserialized_proposals_are_rechecked_against_the_request() {
        let chat = request(ProposalTask::Chat {
            message: "Update my note".into(),
            history: vec![],
        });
        let mut proposal: Proposal = serde_json::from_value(json!({
            "message": "Drafted",
            "operations": [{ "op": "archive_node", "id": "school-node" }],
            "file_rewrite": null,
        }))
        .unwrap();
        assert!(proposal.validate(&chat).is_ok());

        proposal.operations = vec![Operation::ArchiveNode {
            id: "personal-node".into(),
        }];
        assert!(matches!(
            proposal.validate(&chat),
            Err(CodexError::InvalidProposal)
        ));
    }

    #[test]
    fn graph_update_and_file_rewrite_require_a_valid_operation() {
        let mut chat = request(ProposalTask::Chat {
            message: "Rename the note and update the attached file".into(),
            history: vec![],
        });
        chat.document = Some(SelectedDocument {
            name: "notes.md".into(),
            text: "Selected contents".into(),
        });
        let rewrite = json!("Updated synthetic file");
        let invalid = draft(
            &chat,
            json!([{"op": "merge_nodes", "source_id": "school-node", "target_id": "school-node"}]),
            rewrite.clone(),
        );
        assert!(matches!(invalid, Err(CodexError::InvalidProposal)));
        let updated = draft(
            &chat,
            json!([{
                "op": "update_node", "id": "school-node", "title": "Updated synthetic note",
                "kind": null, "summary": null, "properties": null, "confidence": null,
            }]),
            rewrite,
        )
        .unwrap();
        assert_eq!(
            updated.file_rewrite.as_deref(),
            Some("Updated synthetic file")
        );
        assert!(matches!(
            updated.operations.as_slice(),
            [Operation::UpdateNode { id, title: Some(title), .. }]
                if id == "school-node" && title == "Updated synthetic note"
        ));
    }
}
