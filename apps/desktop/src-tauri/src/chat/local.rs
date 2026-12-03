use super::{cancelled, ChatRequest, Event, PreviousTurn};
use crate::{
    connection::Hub,
    edits::{Edits, SelectedFile},
    transport::{self, Error, Result},
};
use hmac::{Hmac, Mac};
use recallos_codex::{
    CodexError, CodexEvent, CodexRunner, ProposalRequest, ProposalTask, SelectedDocument,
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

pub(super) struct LocalTurn<'a> {
    pub client: &'a Client,
    pub hub: &'a Hub,
    pub edits: &'a Edits,
    pub stop: &'a CancellationToken,
}

impl LocalTurn<'_> {
    pub async fn stream(
        self,
        request: &ChatRequest,
        body: Value,
        file: Option<Arc<SelectedFile>>,
        make_runner: impl FnOnce() -> Result<CodexRunner>,
        mut send: impl FnMut(Event) -> Result<()> + Send,
    ) -> Result<()> {
        let scope = self.hub.probe(self.client).await?;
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
            prepared.fit_document()?;
        }
        let proposal = make_runner()?
            .propose_stream_with_options(
                &prepared.request,
                self.stop,
                &request.options(),
                |event| {
                    let event = match event {
                        CodexEvent::Progress(step) => Event::Progress {
                            text: step.as_str().to_owned(),
                        },
                        CodexEvent::AnswerDelta(text) => Event::TextDelta { text },
                        CodexEvent::ReasoningSummaryDelta(text) => Event::SummaryDelta { text },
                    };
                    if send(event).is_err() {
                        self.stop.cancel();
                    }
                },
            )
            .await
            .map_err(runner_error)?;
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
            let file = file.ok_or_else(invalid_context)?;
            file.check_snapshot()?;
            let name = file.name.clone();
            let preview = self.edits.completed_chat_preview(file, content.clone())?;
            send(Event::FileProposal {
                name,
                content: content.clone(),
                preview,
            })?;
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

    fn fit_document(&mut self) -> Result<()> {
        if request_fits(&self.request) {
            return Ok(());
        }
        self.request.sources.clear();
        for node in &mut self.request.nodes {
            node.properties.clear();
            node.summary.clear();
        }
        while !request_fits(&self.request) {
            let ProposalTask::Chat { history, .. } = &mut self.request.task else {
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
