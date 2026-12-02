use std::time::Duration;

use reqwest::{Method, StatusCode, Url, header::HeaderValue};
use serde::Serialize;
use serde_json::Value;

use crate::tools::{Entity, Search};
use crate::tools::{Fact, Tool};

#[derive(Clone)]
pub struct Hub {
    client: reqwest::Client,
    base: Url,
}

pub struct HubError(pub StatusCode);

impl HubError {
    pub fn message(&self) -> &'static str {
        match self.0 {
            StatusCode::BAD_REQUEST => "The hub rejected the request.",
            StatusCode::UNAUTHORIZED => "A valid RecallOS bearer token is required.",
            StatusCode::FORBIDDEN => {
                "This token does not have permission for the requested domains or write policy."
            }
            StatusCode::NOT_FOUND => "No matching entity is visible to this token.",
            StatusCode::CONFLICT => "The graph changed before the edit could be saved.",
            StatusCode::PAYLOAD_TOO_LARGE => "The request is too large for the hub.",
            _ => "The RecallOS hub did not return a usable response.",
        }
    }
}

impl Hub {
    pub fn new(base: &str) -> Result<Self, &'static str> {
        let base = Url::parse(base).map_err(|_| "Invalid RECALLOS_HUB_URL")?;
        if !matches!(base.scheme(), "http" | "https")
            || base.host().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err(
                "RECALLOS_HUB_URL must be an HTTP(S) base URL without credentials, a query, or a fragment",
            );
        }
        let local = base.host_str().is_some_and(|host| {
            host == "localhost"
                || host
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        });
        if base.scheme() == "http" && !local {
            return Err("Remote hub URLs must use HTTPS");
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(Duration::from_secs(25))
            .build()
            .map_err(|_| "Could not configure the hub HTTP client")?;
        Ok(Self { client, base })
    }

    pub async fn authenticate(&self, auth: &HeaderValue) -> Result<(), HubError> {
        let client = self
            .send(self.request(Method::GET, &["access", "me"], auth))
            .await?;
        if !client["id"].is_string() {
            return Err(HubError(StatusCode::BAD_GATEWAY));
        }
        Ok(())
    }

    pub async fn call(&self, tool: Tool, auth: &HeaderValue) -> Result<Value, HubError> {
        match tool {
            Tool::Profile(args) => self.get(&["profile"], &args, auth).await,
            Tool::Search(args) => self.search(&args, auth).await,
            Tool::Entity(args) => self.entity(args, auth).await,
            Tool::Timeline(args) => self.get(&["timeline"], &args, auth).await,
            Tool::WriteFact(args) => self.write(args, auth).await,
        }
    }

    async fn get(
        &self,
        path: &[&str],
        query: &impl Serialize,
        auth: &HeaderValue,
    ) -> Result<Value, HubError> {
        self.send(self.request(Method::GET, path, auth).query(query))
            .await
    }

    async fn search(&self, args: &Search, auth: &HeaderValue) -> Result<Value, HubError> {
        self.send(self.request(Method::POST, &["search"], auth).json(args))
            .await
    }

    async fn entity(&self, args: Entity, auth: &HeaderValue) -> Result<Value, HubError> {
        let query = args.id_or_query.trim();
        if let Ok(id) = uuid::Uuid::parse_str(query) {
            return self
                .get(&["nodes", &id.to_string()], &[("depth", args.depth)], auth)
                .await;
        }
        let result = self
            .search(
                &Search {
                    query: query.into(),
                    domains: None,
                    kinds: None,
                    limit: Some(5),
                    embedding: None,
                },
                auth,
            )
            .await?;
        let candidates = result["results"]
            .as_array()
            .ok_or(HubError(StatusCode::BAD_GATEWAY))?;
        match candidates.as_slice() {
            [] => Err(HubError(StatusCode::NOT_FOUND)),
            [one] => {
                let id = one["node"]["id"]
                    .as_str()
                    .ok_or(HubError(StatusCode::BAD_GATEWAY))?;
                self.get(&["nodes", id], &[("depth", args.depth)], auth)
                    .await
            }
            many => {
                let exact: Vec<_> = many
                    .iter()
                    .filter(|item| {
                        item["node"]["title"]
                            .as_str()
                            .is_some_and(|title| title.eq_ignore_ascii_case(query))
                    })
                    .collect();
                if let [one] = exact.as_slice() {
                    let id = one["node"]["id"]
                        .as_str()
                        .ok_or(HubError(StatusCode::BAD_GATEWAY))?;
                    return self
                        .get(&["nodes", id], &[("depth", args.depth)], auth)
                        .await;
                }
                let candidates: Vec<_> = many
                    .iter()
                    .map(|item| {
                        serde_json::json!({
                            "id": item["node"]["id"],
                            "title": item["node"]["title"],
                            "domain_id": item["node"]["domain_id"],
                            "kind": item["node"]["kind"],
                        })
                    })
                    .collect();
                Ok(serde_json::json!({
                    "message": "Several entities matched. Use one of these IDs to open its neighborhood.",
                    "candidates": candidates,
                }))
            }
        }
    }

    async fn write(&self, fact: Fact, auth: &HeaderValue) -> Result<Value, HubError> {
        let batch = serde_json::json!({ "operations": [{
            "op": "create_node",
            "domain_id": fact.domain,
            "kind": fact.kind,
            "title": fact.title,
            "summary": fact.summary,
            "properties": fact.properties,
        }] });
        self.send(self.request(Method::POST, &["batches"], auth).json(&batch))
            .await
    }

    fn request(
        &self,
        method: Method,
        path: &[&str],
        auth: &HeaderValue,
    ) -> reqwest::RequestBuilder {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .expect("HTTP base URLs are hierarchical")
            .pop_if_empty()
            .push("v1")
            .extend(path.iter().copied());
        self.client
            .request(method, url)
            .header(reqwest::header::AUTHORIZATION, auth.clone())
    }

    async fn send(&self, request: reqwest::RequestBuilder) -> Result<Value, HubError> {
        const MAX_BYTES: usize = 8 * 1024 * 1024;
        let invalid = || HubError(StatusCode::BAD_GATEWAY);
        let mut response = request.send().await.map_err(|_| invalid())?;
        if !response.status().is_success() {
            return Err(HubError(response.status()));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| invalid())? {
            if chunk.len() > MAX_BYTES - bytes.len() {
                return Err(invalid());
            }
            bytes.extend_from_slice(&chunk);
        }
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if !value.is_object() {
            return Err(invalid());
        }
        Ok(value)
    }
}
