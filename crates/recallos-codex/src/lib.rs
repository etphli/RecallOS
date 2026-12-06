//! Structured proposals from an isolated Codex CLI, for validation by the hub.

mod app_server;
mod message_stream;
mod runner;
mod validation;

pub use recallos_core::{Operation, Properties};
use serde::{Deserialize, Serialize};

pub use runner::{CodexError, CodexRunner};
pub use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexProgress {
    CheckingIsolation,
    Generating,
    Validating,
}

impl CodexProgress {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CheckingIsolation => "Checking Codex isolation",
            Self::Generating => "Generating a response in Codex",
            Self::Validating => "Validating proposed changes",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodexEvent {
    Progress(CodexProgress),
    AnswerDelta(String),
    ReasoningSummaryDelta(String),
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatSpeed {
    #[default]
    Standard,
    Fast,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatOptions {
    pub model: Option<String>,
    #[serde(default)]
    pub speed: ChatSpeed,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatModel {
    pub id: String,
    pub label: String,
    pub supports_fast: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasoning_efforts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatCatalog {
    pub default_model: String,
    pub models: Vec<ChatModel>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "task", rename_all = "snake_case")]
pub enum ProposalTask {
    Chat {
        message: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        history: Vec<ChatTurn>,
    },
    Ingestion,
    Profile {
        domain: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatTurn {
    pub message: String,
    pub answer: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_operations: Vec<Operation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_replacement: Option<String>,
}

/// The hub constructs this request from context already filtered to the caller's scope.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProposalRequest {
    #[serde(flatten)]
    pub task: ProposalTask,
    #[serde(default)]
    pub allowed_domains: Vec<String>,
    #[serde(default)]
    pub nodes: Vec<ContextNode>,
    #[serde(default)]
    pub edges: Vec<ContextEdge>,
    #[serde(default)]
    pub sources: Vec<SourceExcerpt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<ChatWorkspace>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub document: Option<SelectedDocument>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextNode {
    pub id: String,
    pub domain_id: String,
    pub kind: String,
    pub title: String,
    pub summary: String,
    pub properties: Properties,
    pub user_locked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextEdge {
    pub id: String,
    pub from_node_id: String,
    pub to_node_id: String,
    pub relation: String,
    pub user_locked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceExcerpt {
    pub id: String,
    pub domain_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub connector: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatWorkspace {
    pub can_edit_graph: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cached_graph: bool,
    pub connectors: Vec<ChatConnector>,
    pub requested_connectors: Vec<String>,
    #[serde(default)]
    pub search_exhausted: bool,
    #[serde(default)]
    pub automated_mail: bool,
}

/// Broad workspace questions need a curated record type, rather than matches
/// on common words such as "what" and "my".
pub fn chat_overview(message: &str) -> Option<(&'static str, &'static str)> {
    let query = message
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ");
    match query.as_str() {
        "what do you know about me"
        | "what do you know about me personally"
        | "tell me about me"
        | "tell me about myself"
        | "tell me about me personally"
        | "what can you tell me about me"
        | "tell me more about me"
        | "can you tell me about my personal profile"
        | "summarize my personal profile"
        | "show my personal profile" => Some(("personal", "profile_digest")),
        "what do you know about my projects"
        | "what are my projects"
        | "list my projects"
        | "summarize my projects"
        | "tell me about my projects"
        | "tell me more about my projects"
        | "can you tell me about my projects"
        | "show my projects"
        | "what can you tell me about my projects" => Some(("projects", "project")),
        _ => None,
    }
}

impl ChatWorkspace {
    pub fn requested(&self) -> impl Iterator<Item = &ChatConnector> {
        self.connectors
            .iter()
            .filter(|connector| self.requested_connectors.contains(&connector.id))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatConnector {
    pub id: String,
    pub indexed_sources: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worker_status: Option<String>,
    pub can_sync: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync_device: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SelectedDocument {
    pub name: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub message: String,
    pub operations: Vec<Operation>,
    pub file_rewrite: Option<String>,
}

impl Proposal {
    /// Check a proposal received from another runner against the original scoped context.
    pub fn validate(&self, request: &ProposalRequest) -> Result<(), CodexError> {
        validation::check_request(request)?;
        validation::check_proposal(self, request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn chat_request_and_options_deserialize_with_omitted_defaults() {
        let request: ProposalRequest = serde_json::from_value(json!({
            "task": "chat",
            "message": "Continue",
            "history": [{ "message": "Draft a note", "answer": "Drafted" }],
        }))
        .unwrap();
        let ProposalTask::Chat { history, .. } = &request.task else {
            panic!("expected a Chat request");
        };
        assert!(history[0].pending_operations.is_empty());
        assert!(request.allowed_domains.is_empty());
        assert!(request.nodes.is_empty());
        assert!(request.edges.is_empty());
        assert!(request.sources.is_empty());
        let request: ProposalRequest = serde_json::from_value(json!({
            "task": "chat",
            "message": "Start",
        }))
        .unwrap();
        assert!(matches!(request.task, ProposalTask::Chat { history, .. } if history.is_empty()));

        assert_eq!(
            serde_json::from_value::<ChatOptions>(json!({})).unwrap(),
            ChatOptions::default()
        );
        let options = ChatOptions {
            model: Some("quick".into()),
            speed: ChatSpeed::Fast,
            effort: None,
        };
        assert_eq!(
            serde_json::to_value(options).unwrap(),
            json!({ "model": "quick", "speed": "fast" })
        );
        assert_eq!(
            serde_json::to_value(ChatSpeed::default()).unwrap(),
            json!("standard")
        );
    }
}
