use crate::{
    connection::{Desktop, Hub},
    edits::{Edits, Preview, SelectedFile},
    transport::{self, Error, Result},
};
use recallos_codex::{ChatCatalog, ChatOptions, ChatSpeed};
use reqwest::{header, Client, Method};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{ipc::Channel, State};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

mod local;
pub(crate) use local::LocalChat;
pub(crate) use local::{runner as desktop_runner, runner_error as desktop_runner_error};

const MAX_EVENT_BYTES: usize = 1024 * 1024;
const MAX_STREAM_BYTES: usize = 4 * 1024 * 1024;

pub(crate) struct Streams {
    active: Mutex<HashMap<Uuid, CancellationToken>>,
    file_scope: Uuid,
    standalone: LocalChat,
}

impl Default for Streams {
    fn default() -> Self {
        Self {
            active: Mutex::default(),
            file_scope: Uuid::new_v4(),
            standalone: LocalChat::default(),
        }
    }
}

struct StreamRegistration<'a> {
    streams: &'a Streams,
    id: Uuid,
    stop: CancellationToken,
}

impl Drop for StreamRegistration<'_> {
    fn drop(&mut self) {
        self.stop.cancel();
        self.streams
            .active
            .lock()
            .expect("stream registry lock poisoned")
            .remove(&self.id);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChatRequest {
    message: String,
    node_ids: Option<Vec<String>>,
    domains: Option<Vec<String>>,
    file_id: Option<Uuid>,
    previous_turns: Option<Vec<PreviousTurn>>,
    cached_previous_turns: Option<Vec<PreviousTurn>>,
    #[serde(default)]
    host: ChatHost,
    #[serde(default)]
    standalone: bool,
    model: Option<String>,
    speed: Option<ChatSpeed>,
    effort: Option<String>,
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ChatHost {
    Local,
    #[default]
    Hub,
}

#[derive(Deserialize, Serialize)]
struct PreviousTurn {
    id: String,
    #[serde(default)]
    pending_graph: bool,
    #[serde(default)]
    pending_file: bool,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WireEvent {
    ConnectorContext {
        connectors: Vec<recallos_codex::ChatConnector>,
    },
    Progress {
        text: String,
    },
    SummaryDelta {
        text: String,
    },
    TextDelta {
        text: String,
    },
    Proposal {
        operations: Vec<Value>,
    },
    FileProposal {
        content: String,
    },
    Context {
        id: String,
    },
    Done,
    Error {
        message: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Event {
    CachedContext,
    ConnectorContext {
        connectors: Vec<recallos_codex::ChatConnector>,
    },
    Progress {
        text: String,
    },
    SummaryDelta {
        text: String,
    },
    TextDelta {
        text: String,
    },
    Proposal {
        operations: Vec<Value>,
    },
    FileProposal {
        name: String,
        content: String,
        preview: Preview,
    },
    Context {
        id: String,
    },
    Done,
    Error {
        message: String,
    },
}

#[tauri::command]
pub(crate) async fn get_chat_models(
    desktop: State<'_, Desktop>,
    host: ChatHost,
) -> Result<ChatCatalog> {
    match host {
        ChatHost::Local => local::runner()?
            .chat_catalog()
            .await
            .map_err(local::runner_error),
        ChatHost::Hub => {
            let hub = desktop.hub().await?;
            paired(&hub, &CancellationToken::new(), async {
                let data = transport::request(
                    &desktop.client,
                    &hub.origin,
                    &hub.authorization,
                    Method::GET,
                    "/v1/chat/models",
                    None,
                )
                .await?;
                serde_json::from_value(data).map_err(|_| {
                    Error::new(
                        "invalid_response",
                        "The hub returned an invalid Chat model list.",
                    )
                })
            })
            .await
        }
    }
}

#[tauri::command]
pub(crate) async fn stream_chat(
    desktop: State<'_, Desktop>,
    streams: State<'_, Streams>,
    edits: State<'_, Edits>,
    id: Uuid,
    request: ChatRequest,
    on_event: Channel<Event>,
) -> Result<()> {
    let registration = streams.register(id)?;
    let file = request.file_id.map(|id| edits.file(id)).transpose()?;
    let stop = &registration.stop;
    if request.standalone {
        return local::StandaloneTurn {
            chat: &streams.standalone,
            edits: &edits,
            stop,
            context: local::StandaloneContext::NoHub,
        }
        .stream(&request, file, local::runner, |event| {
            if stop.is_cancelled() {
                return Err(cancelled());
            }
            on_event.send(event).map_err(|_| cancelled())
        })
        .await;
    }
    let hub = desktop.hub().await?;
    let body = request.body(&streams, &hub, file.as_deref())?;
    let send = |event| {
        if stop.is_cancelled() || hub.stopped.is_cancelled() {
            return Err(cancelled());
        }
        on_event.send(event).map_err(|_| cancelled())
    };
    paired(&hub, stop, async {
        match request.host {
            ChatHost::Local => {
                local::LocalTurn {
                    client: &desktop.client,
                    hub: &hub,
                    edits: &edits,
                    stop,
                }
                .stream_with_cache(&request, body, file, local::runner, send)
                .await
            }
            ChatHost::Hub => {
                if file.is_some() {
                    validate_hosted_scope(&desktop.client, &hub, &request).await?;
                }
                let body = serde_json::to_vec(&body).map_err(|_| invalid_stream())?;
                read_stream(&desktop.client, &hub, body, file, &edits, send).await
            }
        }
    })
    .await
}

impl ChatRequest {
    fn check_size(&self) -> Result<()> {
        if self.message.len() > 8192
            || self.node_ids.as_ref().is_some_and(|nodes| nodes.len() > 20)
            || [&self.previous_turns, &self.cached_previous_turns]
                .into_iter()
                .flatten()
                .any(|turns| turns.len() > 4 || turns.iter().any(|turn| turn.id.len() > 64))
            || self.model.as_ref().is_some_and(|model| model.len() > 256)
        {
            return Err(Error::new(
                "body_too_large",
                "The chat message or context is too large.",
            ));
        }
        Ok(())
    }

    fn body(&self, streams: &Streams, hub: &Hub, file: Option<&SelectedFile>) -> Result<Value> {
        self.check_size()?;
        let mut body = json!({"message": self.message});
        if let Some(node_ids) = &self.node_ids {
            body["node_ids"] = json!(node_ids);
        }
        if let Some(domains) = &self.domains {
            body["domains"] = json!(domains);
        }
        if let Some(previous_turns) = &self.previous_turns {
            body["previous_turns"] = json!(previous_turns);
        }
        if let Some(file) = file {
            let (content, selection) = match self.host {
                ChatHost::Local => ("", hub.local_chat.selection(file)),
                ChatHost::Hub => {
                    let mut digest = Sha256::new();
                    digest.update(streams.file_scope.as_bytes());
                    digest.update(hub.authorization.as_bytes());
                    digest.update(file.path.as_os_str().as_encoded_bytes());
                    (file.text.as_str(), format!("{:x}", digest.finalize()))
                }
            };
            body["file"] = json!({"name": file.name, "content": content});
            body["file_selection"] = json!(selection);
        }
        if self.host == ChatHost::Hub
            && (self.model.is_some() || self.speed.is_some() || self.effort.is_some())
        {
            body["options"] = json!(self.options());
        }
        if serde_json::to_vec(&body)
            .map_err(|_| invalid_stream())?
            .len()
            > MAX_EVENT_BYTES
        {
            return Err(Error::new(
                "body_too_large",
                "The chat request is too large.",
            ));
        }
        Ok(body)
    }

    fn options(&self) -> ChatOptions {
        ChatOptions {
            model: self.model.clone(),
            speed: self.speed.unwrap_or_default(),
            effort: self.effort.clone(),
        }
    }
}

async fn validate_hosted_scope(client: &Client, hub: &Hub, request: &ChatRequest) -> Result<()> {
    let scope = hub.probe(client).await?;
    let domains = request.domains.as_ref().unwrap_or(&scope.allowed_domains);
    if domains.is_empty()
        || domains
            .iter()
            .any(|domain| !scope.allowed_domains.contains(domain))
    {
        return Err(Error::new(
            "forbidden",
            "The hub credential cannot access a requested chat domain.",
        ));
    }
    for id in request.node_ids.iter().flatten() {
        let path = format!("/v1/nodes/{id}");
        let route = transport::Route::parse("GET", &path)?;
        let detail =
            transport::hub_request(client, &hub.origin, &hub.authorization, &route, None).await?;
        if !detail["node"]["domain_id"]
            .as_str()
            .is_some_and(|domain| domains.iter().any(|allowed| allowed == domain))
        {
            return Err(Error::new(
                "forbidden",
                "The selected chat node is outside the requested domains.",
            ));
        }
    }
    Ok(())
}

async fn paired<T>(
    hub: &Hub,
    stop: &CancellationToken,
    stream: impl Future<Output = Result<T>>,
) -> Result<T> {
    let result = tokio::select! {
        biased;
        _ = stop.cancelled() => Err(cancelled()),
        _ = hub.stopped.cancelled() => Err(cancelled()),
        result = stream => result,
    };
    if let Err(error) = &result {
        hub.observe_auth_denial(error).await;
    }
    result
}

#[tauri::command]
pub(crate) fn cancel_chat(streams: State<'_, Streams>, id: Uuid) {
    if let Some(stop) = streams
        .active
        .lock()
        .expect("stream registry lock poisoned")
        .get(&id)
    {
        stop.cancel();
    }
}

impl Streams {
    fn register(&self, id: Uuid) -> Result<StreamRegistration<'_>> {
        let mut streams = self.active.lock().expect("stream registry lock poisoned");
        if streams.contains_key(&id) || streams.len() >= 8 {
            return Err(Error::new(
                "chat_in_progress",
                "This chat is already running or there are too many active chats.",
            ));
        }
        let stop = CancellationToken::new();
        streams.insert(id, stop.clone());
        Ok(StreamRegistration {
            streams: self,
            id,
            stop,
        })
    }
}

async fn read_stream(
    client: &Client,
    hub: &Hub,
    body: Vec<u8>,
    file: Option<Arc<SelectedFile>>,
    edits: &Edits,
    mut send: impl FnMut(Event) -> Result<()>,
) -> Result<()> {
    let mut url = hub.origin.clone();
    url.set_path("/v1/chat/stream");
    let mut response = client
        .post(url)
        .header(header::AUTHORIZATION, hub.authorization.clone())
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "text/event-stream")
        .timeout(Duration::from_secs(10 * 60))
        .body(body)
        .send()
        .await
        .map_err(Error::from_network)?;
    if !response.status().is_success() {
        return Err(transport::http_error(response).await);
    }
    let mime = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok());
    if !mime.is_some_and(|value| value.split(';').next() == Some("text/event-stream")) {
        return Err(invalid_stream());
    }

    let mut decoder = Decoder::default();
    let mut operations = None;
    let mut file_proposal = None;
    let mut context = None;
    while let Some(chunk) = response.chunk().await.map_err(Error::from_network)? {
        for event in decoder.feed(&chunk)? {
            match event {
                WireEvent::ConnectorContext { connectors } => {
                    send(Event::ConnectorContext { connectors })?;
                }
                WireEvent::Progress { text } => send(Event::Progress { text })?,
                WireEvent::SummaryDelta { text } => send(Event::SummaryDelta { text })?,
                WireEvent::TextDelta { text } => send(Event::TextDelta { text })?,
                WireEvent::Proposal {
                    operations: proposed,
                } => operations = Some(proposed),
                WireEvent::FileProposal { content } => file_proposal = Some(content),
                WireEvent::Context { id } => context = Some(id),
                WireEvent::Done => {
                    if let Some(content) = file_proposal {
                        let file = file.ok_or_else(invalid_stream)?;
                        let name = file.name.clone();
                        let preview = edits.completed_chat_preview(file, content.clone())?;
                        send(Event::FileProposal {
                            name,
                            content,
                            preview,
                        })?;
                    }
                    if let Some(operations) = operations {
                        send(Event::Proposal { operations })?;
                    }
                    if let Some(id) = context {
                        send(Event::Context { id })?;
                    }
                    send(Event::Done)?;
                    return Ok(());
                }
                WireEvent::Error { message } => {
                    send(Event::Error {
                        message: message.clone(),
                    })?;
                    return Err(Error::new("chat_error", &message));
                }
                WireEvent::Unknown => {}
            }
        }
    }
    Err(Error::new(
        "chat_interrupted",
        "The chat stream closed before the hub finished.",
    ))
}

#[derive(Default)]
struct Decoder {
    bytes_seen: usize,
    line: Vec<u8>,
    data: Vec<u8>,
}

impl Decoder {
    fn feed(&mut self, chunk: &[u8]) -> Result<Vec<WireEvent>> {
        self.bytes_seen += chunk.len();
        if self.bytes_seen > MAX_STREAM_BYTES {
            return Err(invalid_stream());
        }
        let mut events = Vec::new();
        for bytes in chunk.split_inclusive(|byte| *byte == b'\n') {
            self.line.extend(bytes);
            if self.line.len() + self.data.len() > MAX_EVENT_BYTES {
                return Err(invalid_stream());
            }
            if !self.line.ends_with(b"\n") {
                continue;
            }
            let line = self
                .line
                .strip_suffix(b"\r\n")
                .unwrap_or(&self.line[..self.line.len() - 1]);
            if line.is_empty() && !self.data.is_empty() {
                events.push(serde_json::from_slice(&self.data).map_err(|_| invalid_stream())?);
                self.data.clear();
            } else if let Some(data) = line.strip_prefix(b"data:") {
                if !self.data.is_empty() {
                    self.data.push(b'\n');
                }
                self.data.extend(data.strip_prefix(b" ").unwrap_or(data));
            }
            self.line.clear();
        }
        Ok(events)
    }
}

fn invalid_stream() -> Error {
    Error::new("invalid_stream", "The hub returned an invalid chat stream.")
}
fn cancelled() -> Error {
    Error::new("cancelled", "The chat was cancelled.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_hub::{self, Reply};

    #[test]
    fn decodes_chunked_and_multiline_events() {
        let mut decoder = Decoder::default();
        assert!(decoder
            .feed(b": ping\r\n\r\ndata: {\"type\": \"text_")
            .unwrap()
            .is_empty());
        let events = decoder
            .feed(b"delta\",\r\ndata: \"text\": \"done\"}\r\n\r\n")
            .unwrap();
        assert!(matches!(events.as_slice(), [WireEvent::TextDelta { text }] if text == "done"));
    }

    #[tokio::test]
    async fn only_public_events_cross_ipc_and_proposals_require_done() {
        const PUBLIC: &str = concat!(
            "data: {\"type\":\"private_reasoning\",\"text\":\"hidden\"}\n\n",
            "data: {\"type\":\"summary_delta\",\"text\":\"Working\",\"private\":\"hidden\"}\n\n",
            "data: {\"type\":\"proposal\",\"operations\":[{\"op\":\"archive_node\",\"id\":\"test\"}]}\n\n",
            "data: {\"type\":\"context\",\"id\":\"opaque-id\"}\n\n",
        );
        for complete in [false, true] {
            let body = if complete {
                format!("{PUBLIC}data: {{\"type\":\"done\"}}\n\n")
            } else {
                PUBLIC.to_owned()
            };
            let (url, server) = test_hub::serve(vec![Reply {
                route: "POST /v1/chat/stream HTTP",
                status: 200,
                content_type: "text/event-stream",
                body,
            }]);
            let directory = tempfile::tempdir().unwrap();
            let hub = test_hub::hub(url, directory.path());
            let mut events = Vec::new();
            let client = crate::transport::client().unwrap();
            let result = read_stream(
                &client,
                &hub,
                b"{}".to_vec(),
                None,
                &Edits::default(),
                |event| {
                    events.push(serde_json::to_value(event).unwrap());
                    Ok(())
                },
            )
            .await;
            server.join().unwrap();
            assert_eq!(
                events[0],
                json!({"type": "summary_delta", "text": "Working"})
            );
            if complete {
                result.unwrap();
                assert_eq!(events[1]["type"], "proposal");
                assert_eq!(events[2], json!({"type": "context", "id": "opaque-id"}));
                assert_eq!(events[3]["type"], "done");
            } else {
                assert_eq!(result.unwrap_err().code, "chat_interrupted");
                assert_eq!(events.len(), 1);
            }
        }
    }
}
