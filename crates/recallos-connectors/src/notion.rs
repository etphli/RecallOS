use async_trait::async_trait;
use reqwest::{
    Method,
    header::{HeaderMap, HeaderValue},
};
use serde_json::json;
use std::collections::HashSet;

use crate::{
    ApiClient, ConnectorSync, Error, IngestedRecord, MAX_TEXT_BYTES, Result, Scope, SyncResult,
    bounded, http::MAX_PAGES, id, list, string,
};

const API_VERSION: &str = "2026-12-01";

pub struct Notion {
    api: ApiClient,
    scope: Scope,
}

impl Notion {
    pub fn new(token: String, scope: Scope) -> Result<Self> {
        Self::with_base("https://api.notion.com/v1", token, scope)
    }

    fn with_base(base: &str, token: String, scope: Scope) -> Result<Self> {
        let mut headers = HeaderMap::new();
        headers.insert("notion-version", HeaderValue::from_static(API_VERSION));
        Ok(Self {
            api: ApiClient::new(base, token)?.with_headers(headers),
            scope,
        })
    }
}

#[async_trait]
impl ConnectorSync for Notion {
    async fn sync(&self, _: Option<&str>) -> Result<SyncResult> {
        let route = self.api.endpoint(&["search"])?;
        let mut cursor = None::<String>;
        let mut seen = HashSet::new();
        let mut result = SyncResult::default();
        for _ in 0..MAX_PAGES {
            let mut query = json!({"filter":{"property":"object","value":"page"}, "page_size":50});
            if let Some(cursor) = &cursor {
                query["start_cursor"] = json!(cursor);
            }
            let page = self
                .api
                .retry_limited_json(Method::POST, route.clone(), Some(&query))
                .await?;
            for item in list(&page, "results")? {
                if item["in_trash"] == true || item["archived"] == true {
                    continue;
                }
                let page_id = id(item, "id")?;
                let address = self.api.endpoint(&["pages", &page_id, "markdown"])?;
                let document = self
                    .api
                    .retry_limited_json(Method::GET, address, None)
                    .await?;
                let title = item["properties"]
                    .as_object()
                    .into_iter()
                    .flat_map(|properties| properties.values())
                    .find(|property| property["type"] == "title")
                    .and_then(|property| property["title"].as_array())
                    .map(|parts| {
                        parts
                            .iter()
                            .map(|part| string(part, "plain_text"))
                            .collect::<String>()
                    })
                    .unwrap_or_default();
                let text = document["markdown"].as_str().ok_or(Error::Format)?;
                if document["truncated"] == true || text.len() > MAX_TEXT_BYTES {
                    result.warnings += 1;
                }
                let mut record =
                    IngestedRecord::new("notion", page_id, &self.scope, "note", &title);
                record.raw_text = bounded(text, MAX_TEXT_BYTES);
                if let Some(url) = item["url"]
                    .as_str()
                    .filter(|url| url.starts_with("https://"))
                {
                    record.raw_uri = Some(url.to_owned());
                }
                result.push(record)?;
            }
            if page["has_more"] == false {
                return Ok(result);
            }
            let next = page["next_cursor"]
                .as_str()
                .filter(|cursor| !cursor.is_empty())
                .ok_or(Error::Format)?;
            if !seen.insert(next.to_owned()) {
                return Err(Error::Limit);
            }
            cursor = Some(next.to_owned());
        }
        Err(Error::Limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        http::{HeaderMap, StatusCode},
        response::IntoResponse,
        routing::{get, post},
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[tokio::test]
    async fn imports_only_shared_pages_with_notion_provenance() {
        let searches = Arc::new(AtomicUsize::new(0));
        let calls = searches.clone();
        let search = post(
            move |headers: HeaderMap, Json(query): Json<serde_json::Value>| async move {
                assert_eq!(headers["authorization"], "Bearer fixture");
                assert_eq!(headers["notion-version"], API_VERSION);
                assert_eq!(query["filter"]["value"], "page");
                if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    return (StatusCode::TOO_MANY_REQUESTS, [("Retry-After", "0")]).into_response();
                }
                Json(json!({"has_more":false,"results":[
                    {"id":"shared-page","url":"https://www.notion.so/shared-page","properties":{
                        "Name":{"type":"title","title":[{"plain_text":"Project notes"}]}
                    }},
                    {"id":"archived-page","archived":true,"properties":{}},
                ]}))
                .into_response()
            },
        );
        let markdown =
            get(|| async { Json(json!({"markdown":"# Shared notes","truncated":false})) });
        let router = Router::new()
            .route("/v1/search", search)
            .route("/v1/pages/shared-page/markdown", markdown);
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let notion = Notion::with_base(
            &format!("http://{address}/v1"),
            "fixture".into(),
            Scope {
                domain: "projects".into(),
                device: "test".into(),
            },
        )
        .unwrap();
        let result = notion.sync(None).await.unwrap();
        server.abort();
        assert_eq!(searches.load(Ordering::SeqCst), 2);
        let [page] = result.records.as_slice() else {
            panic!("Expected one shared page")
        };
        assert_eq!(page.title, "Project notes");
        assert_eq!(page.connector, "notion");
        assert_eq!(page.raw_text, "# Shared notes");
        assert_eq!(page.domain_id, "projects");
        assert_eq!(
            page.raw_uri.as_deref(),
            Some("https://www.notion.so/shared-page")
        );
    }
}
