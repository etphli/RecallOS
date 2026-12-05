mod auto_links;
mod chat;
mod dispatch;
mod managed_connectors;
mod worker;

use axum::{
    body::{to_bytes, Body},
    extract::{FromRequestParts, MatchedPath, RawPathParams, Request, State},
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{any, get},
    Json, Router,
};
use recallos_codex::{CancellationToken, CodexRunner};
use recallos_core::{Client, Error, Store};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
    time::Duration,
};
use tower_http::cors::{AllowOrigin, CorsLayer};

type HubResult<T> = Result<T, Problem>;

#[derive(Clone)]
pub struct Hub {
    store: Arc<Mutex<Store>>,
    codex: Option<Arc<CodexRunner>>,
    background_worker_enabled: bool,
    codex_slots: Arc<tokio::sync::Semaphore>,
    chat_history: Arc<Mutex<chat::History>>,
    chat_preparations: Arc<Mutex<chat::Preparations>>,
    managed_connectors: Option<Arc<managed_connectors::ManagedConnectors>>,
}

impl Hub {
    pub fn new(store: Store, codex: Option<CodexRunner>) -> Self {
        Self {
            store: Arc::new(Mutex::new(store)),
            codex: codex.map(Arc::new),
            background_worker_enabled: false,
            codex_slots: Arc::new(tokio::sync::Semaphore::new(2)),
            chat_history: Arc::default(),
            chat_preparations: Arc::default(),
            managed_connectors: None,
        }
    }

    pub fn with_background_worker(mut self, enabled: bool) -> Self {
        self.background_worker_enabled = enabled;
        self
    }

    pub fn with_managed_connectors(
        mut self,
        root: std::path::PathBuf,
        hub_url: String,
    ) -> std::io::Result<Self> {
        self.managed_connectors = Some(Arc::new(managed_connectors::ManagedConnectors::open(
            root, hub_url,
        )?));
        Ok(self)
    }

    pub fn router(self, origins: Vec<HeaderValue>) -> Router {
        let cors = CorsLayer::new()
            .allow_origin(AllowOrigin::list(origins))
            .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE])
            .allow_methods([Method::GET, Method::POST, Method::PUT, Method::DELETE]);
        Router::new()
            .route("/health", get(|| async { Json(json!({"status":"ok"})) }))
            .route("/v1/domains", any(request))
            .route("/v1/graph", any(request))
            .route("/v1/search", any(request))
            .route("/v1/nodes/{id}", any(request))
            .route("/v1/profile", any(request))
            .route("/v1/timeline", any(request))
            .route("/v1/batches/preview", any(request))
            .route("/v1/batches", any(request))
            .route("/v1/batches/{id}/revert", any(request))
            .route("/v1/proposals", any(request))
            .route("/v1/proposals/{id}/apply", any(request))
            .route("/v1/proposals/{id}/reject", any(request))
            .route("/v1/ingest", any(request))
            .route("/v1/clarifications", any(request))
            .route("/v1/clarifications/{id}/defer", any(request))
            .route("/v1/clarifications/{id}/resolve", any(request))
            .route("/v1/connectors", any(request))
            .route("/v1/connectors/{id}", any(request))
            .route("/v1/connectors/{id}/worker", any(request))
            .route("/v1/connectors/{id}/settings", any(request))
            .route("/v1/connectors/{id}/sync", any(request))
            .route("/v1/connectors/{id}/connection", any(request))
            .route("/v1/access/me", any(request))
            .route("/v1/access/clients", any(request))
            .route("/v1/access/clients/{id}", any(request))
            .route("/v1/access/clients/{id}/rotate", any(request))
            .route("/v1/access/audit", any(request))
            .route("/v1/chat/stream", any(request))
            .route("/v1/chat/prepare", any(request))
            .route("/v1/chat/complete", any(request))
            .route("/v1/chat/models", any(request))
            .route("/v1/ai/status", any(request))
            .fallback(request)
            .with_state(self)
            .layer(cors)
    }

    pub async fn run_codex_worker(
        &self,
        client_id: String,
        interval: Duration,
        cancellation: CancellationToken,
    ) {
        worker::run(self, client_id, interval, cancellation).await;
    }

    async fn run<T, F>(&self, apply: F) -> HubResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Store) -> HubResult<T> + Send + 'static,
    {
        let store = Arc::clone(&self.store);
        tokio::task::spawn_blocking(move || {
            let mut store = store.lock().map_err(|_| Problem::internal())?;
            apply(&mut store)
        })
        .await
        .map_err(|_| Problem::internal())?
    }

    async fn finish(
        &self,
        event: String,
        domains: Vec<String>,
        nodes: Vec<String>,
        status: u16,
    ) -> HubResult<()> {
        self.run(move |store| Ok(store.finish_access(&event, &domains, &nodes, status)?))
            .await
    }
}

struct Problem {
    status: StatusCode,
    code: &'static str,
    message: &'static str,
}

impl Problem {
    fn new(status: StatusCode, code: &'static str, message: &'static str) -> Self {
        Self {
            status,
            code,
            message,
        }
    }

    fn internal() -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Hub operation failed",
        )
    }
}

impl From<Error> for Problem {
    fn from(error: Error) -> Self {
        match error {
            Error::Invalid(message) => {
                Self::new(StatusCode::BAD_REQUEST, "invalid_request", message)
            }
            Error::Unauthorized => Self::new(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "Valid bearer token required",
            ),
            Error::Forbidden(message) => Self::new(StatusCode::FORBIDDEN, "forbidden", message),
            Error::NotFound(message) => Self::new(StatusCode::NOT_FOUND, "not_found", message),
            Error::Conflict(message) => Self::new(StatusCode::CONFLICT, "conflict", message),
            Error::Database(_) | Error::Json(_) => {
                eprintln!("recallos-hub: {error}");
                Self::internal()
            }
        }
    }
}

impl From<serde_json::Error> for Problem {
    fn from(_: serde_json::Error) -> Self {
        Self::internal()
    }
}

impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        let mut response = (
            self.status,
            Json(json!({"error":{"code":self.code,"message":self.message}})),
        )
            .into_response();
        if self.status == StatusCode::UNAUTHORIZED {
            response
                .headers_mut()
                .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        private(response)
    }
}

fn private(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

struct Authenticated {
    id: String,
    grants: Vec<String>,
    event: String,
}

async fn request(State(hub): State<Hub>, request: Request) -> Response {
    match authenticated_request(&hub, request).await {
        Ok(response) => private(response),
        Err(error) => error.into_response(),
    }
}

async fn authenticated_request(hub: &Hub, request: Request) -> HubResult<Response> {
    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|header| header.to_str().ok())
        .and_then(|header| header.split_once(' '))
        .filter(|(scheme, token)| {
            scheme.eq_ignore_ascii_case("Bearer") && !token.contains(char::is_whitespace)
        })
        .map(|(_, token)| token.to_owned())
        .ok_or(Error::Unauthorized)?;
    let path = request
        .extensions()
        .get::<MatchedPath>()
        .map(|path| path.as_str().to_owned());
    let method = request.method().clone();
    let query = request.uri().query().unwrap_or_default().to_owned();
    let endpoint = format!("{} {}", method, path.as_deref().unwrap_or("/unmatched"));
    let auth = hub
        .run(move |store| {
            let client = store.authenticate(&token)?;
            let event = store.begin_access(&client, &endpoint)?;
            Ok(Authenticated {
                id: client.id,
                grants: client.allowed_domains,
                event,
            })
        })
        .await?;

    let (mut parts, body) = request.into_parts();
    let id = RawPathParams::from_request_parts(&mut parts, &())
        .await
        .ok()
        .and_then(|params| {
            params
                .iter()
                .find(|(name, _)| *name == "id")
                .map(|(_, id)| id.to_owned())
        });
    let request = Incoming {
        method,
        path,
        id,
        query,
        body,
        json_body: parts
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|h| h.to_str().ok())
            .is_some_and(|value| value.split(';').next() == Some("application/json")),
    };

    if request.method == Method::POST && request.path.as_deref() == Some("/v1/chat/stream") {
        match chat::start(hub, &auth, request).await {
            Ok(response) => return Ok(response),
            Err(error) => {
                hub.finish(auth.event, auth.grants, vec![], error.status.as_u16())
                    .await?;
                return Err(error);
            }
        }
    }

    let outcome = dispatch::dispatch(hub, &auth, request).await;
    match outcome {
        Ok(outcome) => {
            let (domains, nodes) = outcome.metadata(&auth.grants);
            hub.finish(auth.event, domains, nodes, outcome.status.as_u16())
                .await?;
            Ok(outcome.into_response())
        }
        Err(error) => {
            hub.finish(auth.event, auth.grants, vec![], error.status.as_u16())
                .await?;
            Err(error)
        }
    }
}

struct Incoming {
    method: Method,
    path: Option<String>,
    id: Option<String>,
    query: String,
    body: Body,
    json_body: bool,
}

impl Incoming {
    fn query<T: DeserializeOwned>(&self) -> HubResult<T> {
        serde_urlencoded::from_str(&self.query)
            .map_err(|_| Error::Invalid("Invalid query parameters").into())
    }

    async fn json<T: DeserializeOwned>(self, limit: usize) -> HubResult<T> {
        if !self.json_body {
            return Err(Error::Invalid("Expected an application/json request body").into());
        }
        let body = tokio::time::timeout(Duration::from_secs(30), to_bytes(self.body, limit))
            .await
            .map_err(|_| Error::Invalid("Request body timed out"))?
            .map_err(|error| {
                if std::error::Error::source(&error)
                    .is_some_and(|cause| cause.is::<http_body_util::LengthLimitError>())
                {
                    Problem::new(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "body_too_large",
                        "Request body exceeds the limit",
                    )
                } else {
                    Error::Invalid("Could not read request body").into()
                }
            })?;
        serde_json::from_slice(&body)
            .map_err(|_| Error::Invalid("Invalid JSON request body").into())
    }

    fn id(&self) -> HubResult<String> {
        self.id
            .clone()
            .ok_or(Error::Invalid("Invalid path identifier").into())
    }
}

struct Outcome {
    body: Option<Value>,
    status: StatusCode,
    domains: Option<Vec<String>>,
    node_ids: Vec<String>,
}

impl Outcome {
    fn json(body: impl serde::Serialize) -> HubResult<Self> {
        Ok(Self {
            body: Some(serde_json::to_value(body)?),
            status: StatusCode::OK,
            domains: None,
            node_ids: Vec::new(),
        })
    }

    fn empty() -> Self {
        Self {
            body: None,
            status: StatusCode::NO_CONTENT,
            domains: None,
            node_ids: Vec::new(),
        }
    }

    fn status(mut self, status: StatusCode) -> Self {
        self.status = status;
        self
    }

    fn domains(mut self, domains: Option<Vec<String>>) -> Self {
        self.domains = domains;
        self
    }

    fn node_ids(mut self, node_ids: Vec<String>) -> Self {
        self.node_ids = node_ids;
        self
    }

    fn metadata(&self, grants: &[String]) -> (Vec<String>, Vec<String>) {
        // Include only resource fields defined by this API. User-authored properties are opaque.
        let mut ids: BTreeSet<_> = self.node_ids.iter().cloned().collect();
        let Some(body) = &self.body else {
            return (
                self.domains.clone().unwrap_or_else(|| grants.to_vec()),
                vec![],
            );
        };
        if let Some(node) = body.get("node") {
            note_node(node, &mut ids);
        }
        for node in items(body, "nodes") {
            note_node(node, &mut ids);
        }
        for result in items(body, "results") {
            if let Some(node) = result.get("node") {
                note_node(node, &mut ids);
            }
            if let Some(id) = result.get("node_id").and_then(Value::as_str) {
                ids.insert(id.to_owned());
            }
        }
        for question in items(body, "clarifications").chain(std::iter::once(body)) {
            if let Some(id) = question.get("node_id").and_then(Value::as_str) {
                ids.insert(id.to_owned());
            }
        }
        for change in items(body, "changes") {
            if change.get("entity").and_then(Value::as_str) == Some("node") {
                for key in ["before", "after"] {
                    if let Some(node) = change.get(key) {
                        note_node(node, &mut ids);
                    }
                }
            }
        }
        (
            self.domains.clone().unwrap_or_else(|| grants.to_vec()),
            ids.into_iter().collect(),
        )
    }

    fn into_response(self) -> Response {
        match self.body {
            Some(body) => (self.status, Json(body)).into_response(),
            None => self.status.into_response(),
        }
    }
}

fn items<'a>(body: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    body.get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

fn note_node(node: &Value, ids: &mut BTreeSet<String>) {
    if let Some(id) = node.get("id").and_then(Value::as_str) {
        ids.insert(id.to_owned());
    }
}

async fn with_client<T, F>(hub: &Hub, auth: &Authenticated, apply: F) -> HubResult<T>
where
    T: Send + 'static,
    F: FnOnce(&mut Store, &Client) -> HubResult<T> + Send + 'static,
{
    let client_id = auth.id.clone();
    let authenticated_grants = auth.grants.clone();
    hub.run(move |store| {
        let mut client = store.client_by_id(&client_id)?;
        client
            .allowed_domains
            .retain(|domain| authenticated_grants.contains(domain));
        apply(store, &client)
    })
    .await
}
