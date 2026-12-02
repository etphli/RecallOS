use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub domain: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Search {
    pub query: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domains: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kinds: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub embedding: Option<Vec<f64>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entity {
    pub id_or_query: String,
    #[serde(default = "default_depth")]
    pub depth: u8,
}

fn default_depth() -> u8 {
    1
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Timeline {
    pub domain: Option<String>,
    pub from_iso: Option<String>,
    pub to_iso: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fact {
    pub title: String,
    pub domain: String,
    pub kind: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub properties: serde_json::Map<String, Value>,
}

pub enum Tool {
    Profile(Profile),
    Search(Search),
    Entity(Entity),
    Timeline(Timeline),
    WriteFact(Fact),
}

impl Tool {
    pub fn parse(name: &str, args: Value) -> Result<Self, &'static str> {
        fn decode<T: DeserializeOwned>(value: Value) -> Result<T, &'static str> {
            serde_json::from_value(value)
                .map_err(|_| "Tool arguments do not match the input schema.")
        }

        match name {
            "recall_profile" => Ok(Self::Profile(decode(args)?)),
            "recall_search" => {
                let args: Search = decode(args)?;
                if args.limit.is_some_and(|limit| !(1..=100).contains(&limit))
                    || args
                        .domains
                        .as_ref()
                        .is_some_and(|domains| domains.is_empty())
                {
                    return Err(
                        "Search requires at least one domain when specified and a limit from 1 to 100.",
                    );
                }
                if args.embedding.as_ref().is_some_and(|vector| {
                    vector.len() > 4096
                        || !vector.iter().any(|value| *value != 0.0)
                        || !vector.iter().all(|value| value.is_finite())
                }) {
                    return Err(
                        "Search embeddings must contain 1 to 4096 finite numbers and have a nonzero norm.",
                    );
                }
                Ok(Self::Search(args))
            }
            "recall_entity" => {
                let args: Entity = decode(args)?;
                if args.depth > 3 || args.id_or_query.trim().is_empty() {
                    return Err("Entity lookup requires an ID or query and a depth from 0 to 3.");
                }
                Ok(Self::Entity(args))
            }
            "recall_timeline" => Ok(Self::Timeline(decode(args)?)),
            "recall_write_fact" => {
                let args: Fact = decode(args)?;
                if [&args.title, &args.domain, &args.kind]
                    .iter()
                    .any(|field| field.trim().is_empty())
                {
                    return Err("Title, domain, and kind are required.");
                }
                Ok(Self::WriteFact(args))
            }
            _ => Err("Unknown RecallOS tool."),
        }
    }
}

pub fn list() -> Value {
    let text = json!({ "type": "string" });
    let timestamp = json!({ "type": "string", "format": "date-time" });
    let tool = |name, description, properties, required, read_only| {
        json!({
            "name": name,
            "description": description,
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": properties,
                "required": required,
            },
            "annotations": {
                "readOnlyHint": read_only,
                "destructiveHint": false,
                "idempotentHint": false,
                "openWorldHint": false,
            },
        })
    };
    json!({ "tools": [
        tool("recall_profile", "Get living profile digests from the granted domains.", json!({
            "domain": text,
        }), Vec::<&str>::new(), true),
        tool("recall_search", "Search the granted graph with source citations.", json!({
            "query": text,
            "domains": { "type": "array", "minItems": 1, "items": text },
            "kinds": { "type": "array", "items": text },
            "limit": { "type": "integer", "minimum": 1, "maximum": 100 },
            "embedding": { "type": "array", "minItems": 1, "maxItems": 4096, "items": { "type": "number" },
                "description": "Omit for built-in local text ranking. Supply a vector only to query source embeddings produced by the same client model." },
        }), vec!["query"], true),
        tool("recall_entity", "Open an entity and its scoped neighborhood with source excerpts.", json!({
            "id_or_query": text,
            "depth": { "type": "integer", "minimum": 0, "maximum": 3, "default": 1 },
        }), vec!["id_or_query"], true),
        tool("recall_timeline", "Read deadlines and other dated records in the granted domains.", json!({
            "domain": text, "from_iso": timestamp, "to_iso": timestamp,
        }), Vec::<&str>::new(), true),
        tool("recall_write_fact", "Create an audited fact or a pending suggestion according to the token's write policy.", json!({
            "title": text, "domain": text, "kind": text, "summary": text,
            "properties": { "type": "object" },
        }), vec!["title", "domain", "kind"], false),
    ] })
}
