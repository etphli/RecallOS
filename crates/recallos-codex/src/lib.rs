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

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "task", rename_all = "snake_case")]
pub enum ProposalTask {
    Chat {
        message: String,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        history: Vec<ChatTurn>,
    },
    Ingestion,
    Profile {
        domain: String,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct ChatTurn {
    pub message: String,
    pub answer: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pending_operations: Vec<Operation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_replacement: Option<String>,
}

/// The hub constructs this request from context already filtered to the caller's scope.
#[derive(Debug, Clone, Serialize)]
pub struct ProposalRequest {
    #[serde(flatten)]
    pub task: ProposalTask,
    pub allowed_domains: Vec<String>,
    pub nodes: Vec<ContextNode>,
    pub edges: Vec<ContextEdge>,
    pub sources: Vec<SourceExcerpt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub document: Option<SelectedDocument>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContextNode {
    pub id: String,
    pub domain_id: String,
    pub kind: String,
    pub title: String,
    pub summary: String,
    pub properties: Properties,
    pub user_locked: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContextEdge {
    pub id: String,
    pub from_node_id: String,
    pub to_node_id: String,
    pub relation: String,
    pub user_locked: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceExcerpt {
    pub id: String,
    pub domain_id: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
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
