use crate::{with_client, Authenticated, Hub, HubResult, Incoming, Problem};
use axum::{
    http::{HeaderValue, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
};
use futures_util::Stream;
use recallos_codex::{
    CancellationToken, CodexEvent, ContextEdge, ContextNode, ProposalRequest, ProposalTask,
    SelectedDocument, SourceExcerpt,
};
use recallos_core::{Error, Graph, Operation, Search, Source, WritePolicy};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    convert::Infallible,
    pin::Pin,
    task::{Context, Poll},
};
use tokio::sync::mpsc;
use tokio_stream::wrappers::UnboundedReceiverStream;

#[derive(Deserialize)]
struct ChatInput {
    message: String,
    #[serde(default)]
    node_ids: Vec<String>,
    domains: Option<Vec<String>>,
    file: Option<SelectedFile>,
}

#[derive(Deserialize)]
struct SelectedFile {
    name: String,
    content: String,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ChatEvent {
    Progress { text: String },
    SummaryDelta { text: String },
    TextDelta { text: String },
    Proposal { operations: Vec<Operation> },
    FileProposal { name: String, content: String },
    Done,
    Error { message: String },
}

struct ChatStream {
    receiver: UnboundedReceiverStream<Result<Event, Infallible>>,
    cancellation: CancellationToken,
}

impl Stream for ChatStream {
    type Item = Result<Event, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.receiver).poll_next(cx)
    }
}

impl Drop for ChatStream {
    fn drop(&mut self) {
        self.cancellation.cancel();
    }
}

type Sender = mpsc::UnboundedSender<Result<Event, Infallible>>;

fn send(sender: &Sender, event: ChatEvent) -> bool {
    Event::default()
        .json_data(event)
        .is_ok_and(|event| sender.send(Ok(event)).is_ok())
}

pub(crate) async fn start(
    hub: &Hub,
    auth: &Authenticated,
    request: Incoming,
) -> HubResult<Response> {
    let input: ChatInput = request.json(256 * 1024).await?;
    if input.message.trim().is_empty() || input.message.len() > 8192 || input.node_ids.len() > 20 {
        return Err(Error::Invalid(
            "Chat needs a message up to 8192 bytes and at most 20 selected nodes",
        )
        .into());
    }
    if let Some(file) = &input.file {
        if file.content.len() > 64 * 1024
            || file.content.contains('\0')
            || file.name.trim().is_empty()
            || file.name.len() > 255
            || matches!(file.name.as_str(), "." | "..")
            || file.name.contains(['/', '\\', ':'])
            || file.name.chars().any(char::is_control)
        {
            return Err(Error::Invalid(
                "Select one text file up to 64 KiB and pass only its plain name",
            )
            .into());
        }
    }
    let runner = hub.codex.clone().ok_or(Problem::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "codex_unavailable",
        "Codex is unavailable on this hub",
    ))?;
    let permit = hub.codex_slots.clone().try_acquire_owned().map_err(|_| {
        Problem::new(
            StatusCode::TOO_MANY_REQUESTS,
            "busy",
            "All Codex turns are in progress",
        )
    })?;

    let (context, node_ids) = with_client(hub, auth, move |db, client| {
        let domains = input
            .domains
            .unwrap_or_else(|| client.allowed_domains.clone());
        if domains.is_empty() {
            return Err(Error::Invalid("Select at least one domain for Chat").into());
        }
        if domains
            .iter()
            .any(|domain| !client.allowed_domains.contains(domain))
        {
            return Err(Error::Forbidden("Requested domain is outside the caller's grants").into());
        }
        let node_ids: BTreeSet<_> = input.node_ids.into_iter().collect();
        let mut node_ids: Vec<_> = node_ids.into_iter().collect();
        if node_ids.is_empty() {
            let search = Search {
                query: input.message.chars().take(512).collect(),
                limit: Some(16),
                ..Search::default()
            };
            node_ids = db
                .search(&domains, &search)?
                .into_iter()
                .map(|result| result.node.id)
                .collect();
            if node_ids.is_empty() {
                node_ids = db
                    .graph(&domains, None, &[], 12)?
                    .nodes
                    .into_iter()
                    .map(|node| node.id)
                    .collect();
            }
        }
        let graph = db.context_graph(&domains, &node_ids)?;
        let sources = db.context_sources(&domains, &node_ids)?;
        let mut request = proposal_context(
            ProposalTask::Chat {
                message: input.message,
            },
            domains,
            graph,
            sources,
            input.file.map(|file| SelectedDocument {
                name: file.name,
                text: file.content,
            }),
        );
        if serde_json::to_vec(&request)?.len() > 120 * 1024 {
            request.sources.clear();
            for node in &mut request.nodes {
                node.properties.clear();
                node.summary.clear();
            }
            if serde_json::to_vec(&request)?.len() > 120 * 1024 {
                return Err(Error::Invalid("Encoded Chat context is too large").into());
            }
        }
        Ok((request, node_ids))
    })
    .await?;
    let (sender, receiver) = mpsc::unbounded_channel();
    let cancellation = CancellationToken::new();
    let upstream = cancellation.clone();
    let client_id = auth.id.clone();
    let event_id = auth.event.clone();
    let hub = hub.clone();

    tokio::spawn(async move {
        let _permit = permit;
        send(
            &sender,
            ChatEvent::Progress {
                text: "Read scoped graph context".to_owned(),
            },
        );
        let mut has_text = false;
        let proposal = runner
            .propose_stream(&context, &upstream, |event| {
                let event = match event {
                    CodexEvent::Progress(step) => ChatEvent::Progress {
                        text: step.as_str().to_owned(),
                    },
                    CodexEvent::AnswerDelta(text) => {
                        has_text |= !text.is_empty();
                        ChatEvent::TextDelta { text }
                    }
                    CodexEvent::ReasoningSummaryDelta(text) => ChatEvent::SummaryDelta { text },
                };
                if !send(&sender, event) {
                    upstream.cancel();
                }
            })
            .await;
        let status = if upstream.is_cancelled() {
            499
        } else {
            match proposal {
                Ok(proposal) => {
                    let domains = context.allowed_domains.clone();
                    let operations = proposal.operations;
                    let validation = hub
                        .run(move |db| {
                            let mut client = db.client_by_id(&client_id)?;
                            if domains
                                .iter()
                                .any(|domain| !client.allowed_domains.contains(domain))
                            {
                                return Err(Error::Forbidden(
                                    "Chat access changed during the turn",
                                )
                                .into());
                            }
                            client.allowed_domains = domains;
                            if operations.is_empty() || client.write_policy == WritePolicy::None {
                                return Ok(Vec::new());
                            }
                            db.validate_batch(&client, &operations)?;
                            Ok(operations)
                        })
                        .await;
                    match validation {
                        Ok(operations) => {
                            if !has_text && !proposal.message.is_empty() {
                                send(
                                    &sender,
                                    ChatEvent::TextDelta {
                                        text: proposal.message,
                                    },
                                );
                            }
                            if !operations.is_empty() {
                                send(&sender, ChatEvent::Proposal { operations });
                            }
                            if let (Some(file), Some(content)) =
                                (context.document, proposal.file_rewrite)
                            {
                                send(
                                    &sender,
                                    ChatEvent::FileProposal {
                                        name: file.name,
                                        content,
                                    },
                                );
                            }
                            if send(&sender, ChatEvent::Done) {
                                200
                            } else {
                                499
                            }
                        }
                        Err(error) => {
                            send(
                                &sender,
                                ChatEvent::Error {
                                    message: error.message.to_owned(),
                                },
                            );
                            error.status.as_u16()
                        }
                    }
                }
                Err(error) => {
                    eprintln!("recallos-hub: Codex Chat failed: {error}");
                    send(
                        &sender,
                        ChatEvent::Error {
                            message: "Codex could not complete this turn".to_owned(),
                        },
                    );
                    502
                }
            }
        };
        if let Err(error) = hub
            .finish(event_id, context.allowed_domains, node_ids, status)
            .await
        {
            eprintln!(
                "recallos-hub: could not finalize Chat access audit ({})",
                error.code
            );
        }
    });
    let mut response = Sse::new(ChatStream {
        receiver: UnboundedReceiverStream::new(receiver),
        cancellation,
    })
    .keep_alive(KeepAlive::default())
    .into_response();
    response
        .headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    Ok(response)
}

pub(crate) fn proposal_context(
    task: ProposalTask,
    allowed_domains: Vec<String>,
    graph: Graph,
    sources: Vec<Source>,
    document: Option<SelectedDocument>,
) -> ProposalRequest {
    ProposalRequest {
        task,
        allowed_domains,
        nodes: graph
            .nodes
            .into_iter()
            .map(|node| ContextNode {
                id: node.id,
                domain_id: node.domain_id,
                kind: node.kind,
                title: node.title,
                summary: node.summary.chars().take(800).collect(),
                properties: if serde_json::to_vec(&node.properties)
                    .is_ok_and(|bytes| bytes.len() <= 1024)
                {
                    node.properties
                } else {
                    Default::default()
                },
                user_locked: node.user_locked,
            })
            .collect(),
        edges: graph
            .edges
            .into_iter()
            .take(100)
            .map(|edge| ContextEdge {
                id: edge.id,
                from_node_id: edge.from_node_id,
                to_node_id: edge.to_node_id,
                relation: edge.relation,
                user_locked: edge.user_locked,
            })
            .collect(),
        sources: sources
            .into_iter()
            .take(15)
            .map(|source| SourceExcerpt {
                id: source.id,
                domain_id: source.domain_hint,
                text: source.raw_text.chars().take(1400).collect(),
            })
            .collect(),
        document,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;

    #[tokio::test]
    async fn dropping_the_sse_consumer_cancels_its_upstream_turn() {
        let (sender, receiver) = mpsc::unbounded_channel();
        let upstream = CancellationToken::new();
        let mut stream = ChatStream {
            receiver: UnboundedReceiverStream::new(receiver),
            cancellation: upstream.clone(),
        };
        assert!(send(
            &sender,
            ChatEvent::TextDelta {
                text: "answer".to_owned()
            }
        ));
        assert!(stream.next().await.unwrap().is_ok());
        drop(stream);
        assert!(upstream.is_cancelled());
        assert!(!send(&sender, ChatEvent::Done));
    }
}
