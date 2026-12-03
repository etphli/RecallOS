pub mod canvas;
pub mod files;
pub mod github;
pub mod google;
pub mod imports;
pub mod microsoft;
pub mod notion;
pub mod organato;
pub mod provider_exports;

mod document;
mod http;
pub use http::ApiClient;

use std::collections::HashMap;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

pub const MAX_FILE_BYTES: usize = 20 * 1024 * 1024;
pub const MAX_TEXT_BYTES: usize = 128 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid connector configuration")]
    Configuration,
    #[error("GitHub repositories must be a nonempty list of owner/repo names")]
    GitHubRepositories,
    #[error("upstream returned HTTP {0}")]
    Http(u16),
    #[error("provider rate limit reached (retry after {0}s)")]
    RateLimited(u64),
    #[error("the Google API is disabled for the OAuth project")]
    GoogleApiDisabled,
    #[error("request timed out or failed")]
    Transport,
    #[error(
        "Excel CSV separator is ambiguous. Add sep=; or sep=, on its own first line and retry."
    )]
    AmbiguousDelimiter,
    #[error("upstream response or export was invalid")]
    Format,
    #[error("upstream or import exceeded its size or pagination limit")]
    Limit,
    #[error("file could not be read")]
    Io,
    #[error("local OCR: {0}")]
    Ocr(&'static str),
    #[error("folder watcher failed")]
    Watch,
    #[error("OAuth authorization must be renewed")]
    Reauth,
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone)]
pub struct Scope {
    pub domain: String,
    pub device: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IngestedRecord {
    pub connector: String,
    pub external_id: String,
    pub device_id: String,
    pub domain_id: String,
    pub content_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    pub kind: String,
    pub title: String,
    pub raw_text: String,
    pub raw_uri: Option<String>,
    pub metadata: Map<String, Value>,
    pub properties: Map<String, Value>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub links: Vec<SourceLink>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub links_complete: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SourceLink {
    pub target: SourceRef,
    pub relation: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SourceRef {
    pub external_id: String,
}

impl IngestedRecord {
    pub fn new(
        connector: &str,
        id: impl Into<String>,
        scope: &Scope,
        kind: &str,
        title: &str,
    ) -> Self {
        let title = title.trim();
        Self {
            connector: connector.into(),
            external_id: id.into(),
            device_id: scope.device.clone(),
            domain_id: scope.domain.clone(),
            content_hash: String::new(),
            confidence: None,
            kind: kind.into(),
            title: if title.is_empty() {
                "Untitled".into()
            } else {
                bounded(title, 500)
            },
            raw_text: String::new(),
            raw_uri: None,
            metadata: Map::new(),
            properties: Map::new(),
            links: Vec::new(),
            links_complete: connector == "organato",
        }
    }

    pub fn link(&mut self, relation: &str, external_id: impl Into<String>) {
        self.links.push(SourceLink {
            target: SourceRef {
                external_id: external_id.into(),
            },
            relation: relation.into(),
        });
    }
}

#[derive(Default)]
pub struct SyncResult {
    pub records: Vec<IngestedRecord>,
    pub next_cursor: Option<String>,
    pub warnings: usize,
    pub warning_message: Option<String>,
    pub follow_up_seconds: Option<u64>,
    pub retry_after_seconds: Option<u64>,
    bytes: usize,
    positions: HashMap<String, (usize, usize)>,
}

impl SyncResult {
    pub fn push(&mut self, mut record: IngestedRecord) -> Result<()> {
        // Hash the entire hub projection. Metadata-only changes must refresh evidence.
        record.raw_text = bounded(&record.raw_text, MAX_TEXT_BYTES);
        record.content_hash.clear();
        let projection = serde_json::to_vec(&record).map_err(|_| Error::Format)?;
        let size = projection.len() + 64;
        let previous = self.positions.get(&record.external_id).copied();
        let bytes = self.bytes + size - previous.map_or(0, |(_, size)| size);
        if bytes > 96 * 1024 * 1024 || (previous.is_none() && self.records.len() >= 10_000) {
            return Err(Error::Limit);
        }
        self.bytes = bytes;
        record.content_hash = hash(&projection);
        let position = previous.map_or(self.records.len(), |(position, _)| position);
        self.positions
            .insert(record.external_id.clone(), (position, size));
        if previous.is_some() {
            self.records[position] = record;
        } else {
            self.records.push(record);
        }
        Ok(())
    }
}

#[async_trait]
pub trait ConnectorSync: Send + Sync {
    async fn sync(&self, cursor: Option<&str>) -> Result<SyncResult>;
}

pub(crate) fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn bounded(text: &str, max: usize) -> String {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

pub(crate) fn string<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

pub(crate) fn id(value: &Value, key: &str) -> Result<String> {
    let field = &value[key];
    match field {
        Value::String(id) if !id.is_empty() => Ok(id.clone()),
        Value::Number(id) => Ok(id.to_string()),
        _ => Err(Error::Format),
    }
}

pub(crate) fn fields(value: &Value, keys: &[&str]) -> Map<String, Value> {
    keys.iter()
        .filter_map(|&key| value.get(key).map(|field| (key.to_owned(), field.clone())))
        .collect()
}

pub(crate) fn list<'a>(value: &'a Value, key: &str) -> Result<&'a [Value]> {
    match value.get(key) {
        Some(Value::Array(items)) => Ok(items),
        None | Some(Value::Null) => Ok(&[]),
        _ => Err(Error::Format),
    }
}
