use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub type Properties = Map<String, Value>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Domain {
    pub id: String,
    pub display_name: String,
    pub color: String,
    pub default_ai_readable: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    pub domain_id: String,
    pub kind: String,
    pub title: String,
    pub summary: String,
    pub properties: Properties,
    pub confidence: f64,
    pub user_locked: bool,
    pub archived: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Edge {
    pub id: String,
    pub from_node_id: String,
    pub to_node_id: String,
    pub relation: String,
    pub weight: f64,
    pub user_locked: bool,
    pub source_id: Option<String>,
    pub created_at: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub id: String,
    pub connector: String,
    pub external_id: String,
    pub device_id: Option<String>,
    pub domain_hint: String,
    pub content_hash: String,
    pub raw_uri: Option<String>,
    pub raw_text: String,
    pub metadata: Properties,
    pub synced_at: String,
}

#[derive(Debug, Serialize)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

#[derive(Debug, Serialize)]
pub struct Neighborhood {
    pub node: Node,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub sources: Vec<Source>,
}

#[derive(Debug, Default, Deserialize)]
pub struct Search {
    #[serde(default, alias = "q")]
    pub query: String,
    pub domains: Option<Vec<String>>,
    #[serde(default)]
    pub kinds: Vec<String>,
    pub limit: Option<usize>,
    pub embedding: Option<Vec<f64>>,
}

#[derive(Debug, Serialize)]
pub struct SearchResult {
    pub node: Node,
    pub score: f64,
    pub sources: Vec<Source>,
}

pub struct SourceLookup<'a> {
    pub connector: &'a str,
    pub kinds: &'a [&'a str],
    pub topic: &'a str,
    pub repository: Option<&'a str>,
    pub automated_mail: bool,
    pub after: Option<&'a SourcePageAfter>,
    pub limit: usize,
}

#[derive(Clone)]
pub struct SourcePageAfter {
    pub created_at: String,
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Operation {
    CreateNode {
        id: Option<String>,
        domain_id: String,
        kind: String,
        title: String,
        #[serde(default)]
        summary: String,
        #[serde(default)]
        properties: Properties,
        #[serde(default = "one")]
        confidence: f64,
    },
    UpdateNode {
        id: String,
        kind: Option<String>,
        title: Option<String>,
        summary: Option<String>,
        properties: Option<Properties>,
        confidence: Option<f64>,
    },
    MoveNodeDomain {
        id: String,
        domain_id: String,
    },
    MergeNodes {
        source_id: String,
        target_id: String,
    },
    LinkNodes {
        id: Option<String>,
        from_node_id: String,
        to_node_id: String,
        relation: String,
        #[serde(default = "one")]
        weight: f64,
    },
    UnlinkNodes {
        id: String,
    },
    ArchiveNode {
        id: String,
    },
}

fn one() -> f64 {
    1.0
}

#[derive(Debug, Deserialize)]
pub struct BatchInput {
    pub operations: Vec<Operation>,
    pub preview_token: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Entity {
    Node,
    Edge,
    NodeSource,
    Source,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub entity: Entity,
    pub id: String,
    pub before: Option<Value>,
    pub after: Option<Value>,
}

#[derive(Debug, Serialize)]
pub struct Batch {
    pub batch_id: String,
    pub changes: Vec<Change>,
    pub status: BatchStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proposal_id: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BatchStatus {
    Preview,
    Applied,
    Proposed,
}

#[derive(Debug, Serialize)]
pub struct Proposal {
    pub id: String,
    pub client_id: String,
    pub operations: Vec<Operation>,
    pub changes: Vec<Change>,
    pub created_at: String,
}

#[derive(Debug, Deserialize)]
pub struct IngestedRecord {
    pub connector: String,
    pub external_id: String,
    pub device_id: Option<String>,
    pub domain_id: String,
    pub content_hash: String,
    pub raw_uri: Option<String>,
    #[serde(default)]
    pub raw_text: String,
    #[serde(default)]
    pub metadata: Properties,
    pub kind: String,
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub properties: Properties,
    #[serde(default = "one")]
    pub confidence: f64,
    pub embedding: Option<Vec<f64>>,
    #[serde(default)]
    pub links: Vec<IngestLink>,
    #[serde(default)]
    pub links_complete: bool,
}

#[derive(Debug, Deserialize)]
pub struct IngestLink {
    pub target: SourceRef,
    pub relation: String,
    #[serde(default = "one")]
    pub weight: f64,
}

#[derive(Debug, Deserialize)]
pub struct SourceRef {
    pub external_id: String,
    pub connector: Option<String>,
    // Keep omitted (inherit) distinct from null (the device-independent record).
    #[serde(default, deserialize_with = "device_reference")]
    pub device_id: Option<Option<String>>,
}

fn device_reference<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<String>>, D::Error> {
    Option::deserialize(deserializer).map(Some)
}

#[derive(Debug, Serialize)]
pub struct IngestResult {
    pub source_id: String,
    pub node_id: String,
    pub status: IngestStatus,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pdf_replacement_deferred: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IngestStatus {
    Created,
    Updated,
    Unchanged,
}

#[derive(Debug, Serialize)]
pub struct IngestBatch {
    pub results: Vec<IngestResult>,
    pub batch_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WritePolicy {
    None,
    ProposeOnly,
    AutoWithUndo,
}

#[derive(Clone, Debug, Serialize)]
pub struct Client {
    pub id: String,
    pub name: String,
    pub allowed_domains: Vec<String>,
    pub write_policy: WritePolicy,
    pub is_admin: bool,
    pub last_seen_at: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ClientInput {
    pub name: String,
    pub allowed_domains: Vec<String>,
    pub write_policy: WritePolicy,
}

#[derive(Serialize)]
pub struct IssuedClient {
    pub client: Client,
    pub token: String,
}

#[derive(Debug, Serialize)]
pub struct AccessEvent {
    pub id: String,
    pub client_id: String,
    pub tool_or_endpoint: String,
    pub query_summary: String,
    pub domains_accessed: Vec<String>,
    pub returned_node_ids: Vec<String>,
    pub timestamp: String,
    pub status: u16,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorHealth {
    Connected,
    NeedsReauth,
    Error,
}

#[derive(Debug, Serialize)]
pub struct ConnectorStatus {
    pub connector: String,
    pub domain_id: String,
    pub status: ConnectorHealth,
    pub updated_at: String,
    pub message: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ConnectorStatusInput {
    pub domain_id: String,
    pub status: ConnectorHealth,
    pub message: Option<String>,
}

/// A durable checkpoint for a scoped background turn.
pub enum BackgroundCheckpoint<'a> {
    Source {
        id: &'a str,
        synced_at: &'a str,
    },
    Profile {
        domain_id: &'a str,
        context_hash: &'a str,
    },
}
