use super::{cancelled, ChatHost, ChatRequest, Event, PreviousTurn};
use crate::{
    connection::{ChatSnapshot, Hub},
    edits::{Edits, SelectedFile},
    transport::{self, Error, Result},
};
use hmac::{Hmac, Mac};
use recallos_codex::{
    chat_overview, ChatTurn, ChatWorkspace, CodexError, CodexEvent, CodexRunner, ContextNode,
    Proposal, ProposalRequest, ProposalTask, SelectedDocument,
};
use reqwest::{Client, Method};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::Sha256;
use std::{
    collections::{BTreeSet, VecDeque},
    env,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[cfg(test)]
mod tests;

const MAX_DRAFTS: usize = 32;
const DRAFT_LIFETIME: Duration = Duration::from_secs(30 * 60);
const MAX_DRAFT_FIELD_BYTES: usize = 8 * 1024;
const MAX_CODEX_REQUEST_BYTES: usize = 128 * 1024;

pub(crate) struct LocalChat {
    key: Uuid,
    drafts: Mutex<VecDeque<Draft>>,
}

impl Default for LocalChat {
    fn default() -> Self {
        Self {
            key: Uuid::new_v4(),
            drafts: Mutex::default(),
        }
    }
}

struct Draft {
    selection: String,
    id: String,
    message: String,
    answer: String,
    replacement: Option<String>,
    created: Instant,
}

impl LocalChat {
    pub fn clear(&self) {
        self.drafts
            .lock()
            .expect("chat drafts lock poisoned")
            .clear();
    }

    pub(super) fn selection(&self, file: &SelectedFile) -> String {
        let mut mac =
            Hmac::<Sha256>::new_from_slice(self.key.as_bytes()).expect("HMAC accepts a UUID key");
        mac.update(file.path.as_os_str().as_encoded_bytes());
        mac.update(b"\0");
        mac.update(file.text.as_bytes());
        format!("{:x}", mac.finalize().into_bytes())
    }

    fn restore(&self, prepared: &mut Prepared, selection: &str, previous: &[PreviousTurn]) {
        let ProposalTask::Chat { history, .. } = &mut prepared.request.task else {
            return;
        };
        let mut drafts = self.drafts.lock().expect("chat drafts lock poisoned");
        expire(&mut drafts);

        // Only restore in entries the hub retained after revalidating their graph scope.
        for (turn, id) in history.iter_mut().zip(&prepared.history_ids) {
            let Some(draft) = drafts.iter().find(|draft| {
                draft.id == *id && draft.selection == selection && draft.message == turn.message
            }) else {
                continue;
            };
            if turn.answer.is_empty() {
                turn.answer.clone_from(&draft.answer);
            }
            if previous
                .iter()
                .any(|turn| turn.id == *id && turn.pending_file)
            {
                turn.pending_replacement.clone_from(&draft.replacement);
            }
        }
    }

    fn remember(&self, mut draft: Draft) {
        draft
            .answer
            .truncate(draft.answer.floor_char_boundary(MAX_DRAFT_FIELD_BYTES));
        draft.replacement = draft
            .replacement
            .filter(|text| text.len() <= MAX_DRAFT_FIELD_BYTES);
        let mut drafts = self.drafts.lock().expect("chat drafts lock poisoned");
        expire(&mut drafts);
        if drafts.len() == MAX_DRAFTS {
            drafts.pop_front();
        }
        drafts.push_back(draft);
    }

    fn standalone_history(&self, previous: &[PreviousTurn], selection: &str) -> Vec<ChatTurn> {
        let mut drafts = self.drafts.lock().expect("chat drafts lock poisoned");
        expire(&mut drafts);
        let mut seen = BTreeSet::new();
        previous
            .iter()
            .filter(|turn| seen.insert(&turn.id))
            .filter_map(|turn| {
                let draft = drafts.iter().find(|draft| {
                    draft.id == turn.id
                        && (draft.selection.is_empty() || draft.selection == selection)
                })?;
                Some(ChatTurn {
                    message: draft.message.clone(),
                    answer: draft.answer.clone(),
                    pending_operations: Vec::new(),
                    pending_replacement: if turn.pending_file {
                        draft.replacement.clone()
                    } else {
                        None
                    },
                })
            })
            .collect()
    }
}

fn expire(drafts: &mut VecDeque<Draft>) {
    drafts.retain(|draft| draft.created.elapsed() < DRAFT_LIFETIME);
}

#[derive(Deserialize)]
struct Prepared {
    id: String,
    request: ProposalRequest,
    history_ids: Vec<String>,
}

#[derive(Deserialize)]
struct Completed {
    operations: Vec<Value>,
    context_id: Option<String>,
}

pub(super) struct StandaloneTurn<'a> {
    pub chat: &'a LocalChat,
    pub edits: &'a Edits,
    pub stop: &'a CancellationToken,
    pub context: StandaloneContext,
}

pub(super) enum StandaloneContext {
    NoHub,
    Cached(Option<ChatSnapshot>),
}

impl StandaloneTurn<'_> {
    pub async fn stream(
        self,
        request: &ChatRequest,
        file: Option<Arc<SelectedFile>>,
        make_runner: impl FnOnce() -> Result<CodexRunner>,
        mut send: impl FnMut(Event) -> Result<()> + Send,
    ) -> Result<()> {
        let Self {
            chat,
            edits,
            stop,
            context,
        } = self;
        let cached = matches!(&context, StandaloneContext::Cached(_));
        request.check_size()?;
        if request.host != ChatHost::Local
            || (!cached
                && (request.node_ids.as_ref().is_some_and(|ids| !ids.is_empty())
                    || request
                        .domains
                        .as_ref()
                        .is_some_and(|domains| !domains.is_empty())))
        {
            return Err(Error::new(
                "invalid_request",
                "Chat without a hub needs the local Codex CLI and cannot include graph context.",
            ));
        }
        let (document, mut selection) = if let Some(file) = &file {
            file.check_snapshot()?;
            (
                Some(SelectedDocument {
                    name: file.name.clone(),
                    text: file.text.clone(),
                }),
                chat.selection(file),
            )
        } else {
            (None, String::new())
        };
        if let StandaloneContext::Cached(Some(snapshot)) = &context {
            selection = format!(
                "cached:{}:{selection}",
                serde_json::to_string(&snapshot.domains).map_err(|_| invalid_context())?
            );
        } else if cached {
            selection = format!("cached-empty:{selection}");
        }
        let previous = if cached {
            &request.cached_previous_turns
        } else {
            &request.previous_turns
        };
        let history = chat.standalone_history(previous.as_deref().unwrap_or_default(), &selection);
        let (allowed_domains, nodes, workspace) =
            if let StandaloneContext::Cached(Some(snapshot)) = context {
                let query = if topicless_follow_up(&request.message) {
                    history
                        .iter()
                        .rev()
                        .find(|turn| !topicless_follow_up(&turn.message))
                        .map_or(request.message.as_str(), |turn| turn.message.as_str())
                } else {
                    &request.message
                };
                let nodes = cached_nodes(
                    snapshot.nodes,
                    query,
                    request.node_ids.as_deref().unwrap_or_default(),
                );
                send(Event::Progress {
                    text: if nodes.is_empty() {
                        "No matching records in the cached graph"
                    } else {
                        "Read cached graph context"
                    }
                    .to_owned(),
                })?;
                (
                    snapshot.domains,
                    nodes,
                    Some(ChatWorkspace {
                        cached_graph: true,
                        can_edit_graph: false,
                        connectors: Vec::new(),
                        requested_connectors: Vec::new(),
                        search_exhausted: false,
                        automated_mail: false,
                    }),
                )
            } else {
                if cached {
                    send(Event::Progress {
                        text: "No cached graph available".to_owned(),
                    })?;
                }
                (Vec::new(), Vec::new(), None)
            };
        let mut context = ProposalRequest {
            task: ProposalTask::Chat {
                message: request.message.clone(),
                history,
            },
            allowed_domains,
            nodes,
            edges: Vec::new(),
            sources: Vec::new(),
            workspace,
            document,
        };
        fit_document(&mut context)?;
        let proposal = run_turn(request, &context, stop, make_runner, &mut send).await?;
        if stop.is_cancelled() {
            return Err(cancelled());
        }
        if !proposal.operations.is_empty() {
            return Err(runner_error(CodexError::InvalidProposal));
        }
        if let Some(content) = &proposal.file_rewrite {
            send(file_preview(edits, file, content)?)?;
        }
        let id = Uuid::new_v4().to_string();
        chat.remember(Draft {
            selection,
            id: id.clone(),
            message: request.message.clone(),
            answer: proposal.message,
            replacement: proposal.file_rewrite,
            created: Instant::now(),
        });
        send(Event::Context { id })?;
        send(Event::Done)
    }
}

fn topicless_follow_up(message: &str) -> bool {
    let lower = message.to_lowercase();
    matches!(
        lower.trim().trim_end_matches(['?', '.', '!']),
        "look through"
            | "look through you do"
            | "look again"
            | "what else"
            | "tell me more"
            | "show me more"
            | "more"
    )
}

fn cached_nodes(
    mut nodes: Vec<ContextNode>,
    message: &str,
    selected: &[String],
) -> Vec<ContextNode> {
    if !selected.is_empty() {
        nodes.retain(|node| selected.contains(&node.id));
    } else if let Some((domain, kind)) = chat_overview(message) {
        nodes.retain(|node| node.domain_id == domain && node.kind == kind);
    } else {
        let lowered = message.to_lowercase();
        let terms: BTreeSet<_> = lowered
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| {
                word.chars().count() >= 4
                    && !matches!(
                        *word,
                        "about"
                            | "what"
                            | "know"
                            | "look"
                            | "through"
                            | "have"
                            | "show"
                            | "find"
                            | "from"
                            | "please"
                            | "that"
                            | "this"
                    )
            })
            .take(12)
            .collect();
        let mut ranked: Vec<_> = nodes
            .into_iter()
            .filter_map(|node| {
                let title = node.title.to_lowercase();
                let summary = node.summary.to_lowercase();
                let score: usize = terms
                    .iter()
                    .map(|term| {
                        2 * usize::from(title.contains(term)) + usize::from(summary.contains(term))
                    })
                    .sum();
                (score > 0).then_some((score, node))
            })
            .collect();
        ranked.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        nodes = ranked.into_iter().take(12).map(|(_, node)| node).collect();
    }
    nodes.truncate(12);
    for node in &mut nodes {
        node.summary = node.summary.chars().take(800).collect();
        if serde_json::to_vec(&node.properties).is_ok_and(|bytes| bytes.len() > 1024) {
            node.properties.clear();
        }
    }
    nodes
}

async fn run_turn(
    input: &ChatRequest,
    context: &ProposalRequest,
    stop: &CancellationToken,
    make_runner: impl FnOnce() -> Result<CodexRunner>,
    send: &mut (impl FnMut(Event) -> Result<()> + Send),
) -> Result<Proposal> {
    make_runner()?
        .propose_stream_with_options(context, stop, &input.options(), |event| {
            let event = match event {
                CodexEvent::Progress(step) => Event::Progress {
                    text: step.as_str().to_owned(),
                },
                CodexEvent::AnswerDelta(text) => Event::TextDelta { text },
                CodexEvent::ReasoningSummaryDelta(text) => Event::SummaryDelta { text },
            };
            if send(event).is_err() {
                stop.cancel();
            }
        })
        .await
        .map_err(runner_error)
}

fn file_preview(edits: &Edits, file: Option<Arc<SelectedFile>>, content: &str) -> Result<Event> {
    let file = file.ok_or_else(invalid_context)?;
    file.check_snapshot()?;
    let name = file.name.clone();
    let preview = edits.completed_chat_preview(file, content.to_owned())?;
    Ok(Event::FileProposal {
        name,
        content: content.to_owned(),
        preview,
    })
}

#[derive(Clone, Copy)]
pub(super) struct LocalTurn<'a> {
    pub client: &'a Client,
    pub hub: &'a Hub,
    pub edits: &'a Edits,
    pub stop: &'a CancellationToken,
}

impl LocalTurn<'_> {
    pub async fn stream_with_cache(
        self,
        request: &ChatRequest,
        body: Value,
        file: Option<Arc<SelectedFile>>,
        make_runner: impl Fn() -> Result<CodexRunner>,
        mut send: impl FnMut(Event) -> Result<()> + Send,
    ) -> Result<()> {
        let mut started = false;
        let result = self
            .stream(request, body, file.clone(), &make_runner, |event| {
                started = true;
                send(event)
            })
            .await;
        if !matches!(&result, Err(error) if error.is_offline() && !started) {
            return result;
        }
        let snapshot = self.hub.chat_snapshot(request.domains.as_deref()).await?;
        send(Event::CachedContext)?;
        StandaloneTurn {
            chat: &self.hub.cached_chat,
            edits: self.edits,
            stop: self.stop,
            context: StandaloneContext::Cached(snapshot),
        }
        .stream(request, file, make_runner, send)
        .await
    }

    pub async fn stream(
        self,
        request: &ChatRequest,
        body: Value,
        file: Option<Arc<SelectedFile>>,
        make_runner: impl FnOnce() -> Result<CodexRunner>,
        mut send: impl FnMut(Event) -> Result<()> + Send,
    ) -> Result<()> {
        let scope = self.hub.probe_for_chat(self.client).await?;
        let domains = request.domains.as_ref().unwrap_or(&scope.allowed_domains);
        if domains.is_empty()
            || !domains
                .iter()
                .all(|domain| scope.allowed_domains.contains(domain))
        {
            return Err(Error::new(
                "forbidden",
                "The hub credential cannot access a requested chat domain.",
            ));
        }
        let selection = body["file_selection"].as_str().map(str::to_owned);
        let mut prepared: Prepared = self.post("/v1/chat/prepare", body).await?;
        prepared.validate(request, domains, file.as_deref())?;
        send(Event::Progress {
            text: "Read scoped graph context".to_owned(),
        })?;
        if let Some(workspace) = &prepared.request.workspace {
            let connectors = workspace.requested().cloned().collect::<Vec<_>>();
            if !connectors.is_empty() {
                send(Event::ConnectorContext { connectors })?;
            }
        }

        if let Some(file) = &file {
            file.check_snapshot()?;
            prepared.request.document = Some(SelectedDocument {
                name: file.name.clone(),
                text: file.text.clone(),
            });
            if let Some(selection) = &selection {
                self.hub.local_chat.restore(
                    &mut prepared,
                    selection,
                    request.previous_turns.as_deref().unwrap_or_default(),
                );
            }
            fit_document(&mut prepared.request)?;
        }
        let proposal = run_turn(
            request,
            &prepared.request,
            self.stop,
            make_runner,
            &mut send,
        )
        .await?;
        self.check_pairing()?;

        let operations =
            serde_json::to_value(&proposal.operations).map_err(|_| invalid_context())?;
        let completed: Completed = self
            .post(
                "/v1/chat/complete",
                json!({
                    "id": prepared.id,
                    "proposal": {
                        "message": if file.is_some() { "" } else { &proposal.message },
                        "operations": operations,
                        "file_rewrite": null,
                    },
                }),
            )
            .await?;
        if !completed.operations.is_empty() && operations.as_array() != Some(&completed.operations)
            || completed
                .context_id
                .as_ref()
                .is_some_and(|id| !valid_id(id))
        {
            return Err(invalid_context());
        }
        self.check_pairing()?;

        if let Some(content) = &proposal.file_rewrite {
            send(file_preview(self.edits, file, content)?)?;
        }
        if !completed.operations.is_empty() {
            send(Event::Proposal {
                operations: completed.operations,
            })?;
        }
        if let Some(id) = &completed.context_id {
            send(Event::Context { id: id.clone() })?;
        }
        send(Event::Done)?;
        if let (Some(selection), Some(id)) = (selection, completed.context_id) {
            self.hub.local_chat.remember(Draft {
                selection,
                id,
                message: request.message.clone(),
                answer: proposal.message,
                replacement: proposal.file_rewrite,
                created: Instant::now(),
            });
        }
        Ok(())
    }

    async fn post<T: serde::de::DeserializeOwned>(&self, path: &str, body: Value) -> Result<T> {
        let data = transport::request(
            self.client,
            &self.hub.origin,
            &self.hub.authorization,
            Method::POST,
            path,
            Some(body),
        )
        .await?;
        serde_json::from_value(data).map_err(|_| invalid_context())
    }

    fn check_pairing(&self) -> Result<()> {
        if self.stop.is_cancelled() || self.hub.stopped.is_cancelled() {
            return Err(cancelled());
        }
        Ok(())
    }
}

impl Prepared {
    fn validate(
        &self,
        input: &ChatRequest,
        domains: &[String],
        file: Option<&SelectedFile>,
    ) -> Result<()> {
        let ProposalTask::Chat { message, history } = &self.request.task else {
            return Err(invalid_context());
        };
        let allowed: BTreeSet<_> = domains.iter().collect();
        let received: BTreeSet<_> = self.request.allowed_domains.iter().collect();
        let nodes: BTreeSet<_> = self.request.nodes.iter().map(|node| &node.id).collect();
        let previous = input.previous_turns.as_deref().unwrap_or_default();
        if !valid_id(&self.id)
            || message != &input.message
            || self.request.document.as_ref().is_some_and(|document| {
                !document.text.is_empty() || file.is_none_or(|file| file.name != document.name)
            })
            || allowed != received
            || nodes.len() > 20
            || input
                .node_ids
                .as_ref()
                .is_some_and(|ids| !ids.is_empty() && nodes != ids.iter().collect())
            || self
                .request
                .nodes
                .iter()
                .any(|node| !allowed.contains(&node.domain_id))
            || self
                .request
                .sources
                .iter()
                .any(|source| !allowed.contains(&source.domain_id))
            || history.len() > previous.len()
            || history
                .iter()
                .any(|turn| turn.pending_replacement.is_some())
            || self.history_ids.len() != history.len()
            || self.history_ids.iter().collect::<BTreeSet<_>>().len() != self.history_ids.len()
            || self
                .history_ids
                .iter()
                .any(|id| !previous.iter().any(|turn| &turn.id == id))
        {
            return Err(invalid_context());
        }
        Ok(())
    }
}

fn fit_document(request: &mut ProposalRequest) -> Result<()> {
    if request_fits(request) {
        return Ok(());
    }
    request.sources.clear();
    for node in &mut request.nodes {
        node.properties.clear();
        node.summary.clear();
    }
    while !request_fits(request) {
        let ProposalTask::Chat { history, .. } = &mut request.task else {
            return Err(invalid_context());
        };
        if history.is_empty() {
            return Err(Error::new(
                "body_too_large",
                "The selected file and chat context exceed the Codex request limit. Select a smaller file or fewer nodes.",
            ));
        }
        history.remove(0);
    }
    Ok(())
}

fn request_fits(request: &ProposalRequest) -> bool {
    serde_json::to_vec(request).is_ok_and(|bytes| bytes.len() <= MAX_CODEX_REQUEST_BYTES)
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|byte| byte.is_ascii_graphic())
}

fn invalid_context() -> Error {
    Error::new(
        "invalid_response",
        "The hub returned invalid Chat context or proposals.",
    )
}

pub(crate) fn runner() -> Result<CodexRunner> {
    let home = env::home_dir().filter(|path| path.is_absolute());
    let binary = env::var_os("RECALLOS_CODEX_BIN")
        .map(PathBuf::from)
        .or_else(|| {
            #[cfg(target_os = "macos")]
            {
                return home
                    .iter()
                    .map(|home| home.join(".local/bin/codex"))
                    .chain(["/opt/homebrew/bin/codex", "/usr/local/bin/codex"].map(PathBuf::from))
                    .find(|path| path.is_file());
            }
            #[cfg(not(target_os = "macos"))]
            None
        })
        .filter(|path| path.is_absolute() && path.is_file())
        .ok_or_else(|| {
            Error::new(
                "codex_unavailable",
                "Install the Codex CLI to run Chat on this computer.",
            )
        })?;
    let auth_file = env::var_os("RECALLOS_CODEX_AUTH_FILE")
        .map(PathBuf::from)
        .or_else(|| env::var_os("CODEX_HOME").map(|home| PathBuf::from(home).join("auth.json")))
        .or_else(|| home.map(|home| home.join(".codex/auth.json")))
        .filter(|path| path.is_absolute())
        .ok_or_else(|| runner_error(CodexError::Authentication))?;
    let runner = CodexRunner::new(binary, auth_file);
    Ok(match env::var("RECALLOS_CODEX_MODEL") {
        Ok(model) => runner.with_model(model),
        Err(_) => runner,
    })
}

pub(crate) fn runner_error(error: CodexError) -> Error {
    match error {
        CodexError::Cancelled => cancelled(),
        CodexError::Authentication => Error::new(
            "codex_authentication",
            "Sign in to the local Codex CLI before running Chat on this computer.",
        ),
        CodexError::InvalidRequest(_) => Error::new("codex_invalid_request", &error.to_string()),
        _ => Error::new("codex_error", &error.to_string()),
    }
}
