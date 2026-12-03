use super::{build_request, proposal_context, ChatInput, PreparedChat, TurnScope, CHAT_BODY_LIMIT};
use crate::{with_client, Authenticated, Hub, HubResult, Incoming, Outcome, Problem};
use recallos_codex::{ChatTurn, Proposal, ProposalRequest, ProposalTask};
use recallos_core::Error;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const MAX_PREPARATIONS: usize = 128;
const PREPARATION_LIFETIME: Duration = Duration::from_secs(5 * 60);

struct PendingTurn {
    id: String,
    owner: String,
    created: Instant,
    scope: TurnScope,
    message: Option<String>,
}

#[derive(Default)]
pub(crate) struct Preparations(VecDeque<PendingTurn>);

impl Preparations {
    fn expire(&mut self) {
        while self
            .0
            .front()
            .is_some_and(|entry| entry.created.elapsed() >= PREPARATION_LIFETIME)
        {
            self.0.pop_front();
        }
    }

    fn insert(&mut self, turn: PendingTurn) {
        self.expire();
        if self.0.len() == MAX_PREPARATIONS {
            self.0.pop_front();
        }
        self.0.push_back(turn);
    }

    fn take(&mut self, id: &str, owner: &str) -> HubResult<PendingTurn> {
        self.expire();
        let position = self
            .0
            .iter()
            .position(|entry| entry.id == id && entry.owner == owner);
        position
            .and_then(|index| self.0.remove(index))
            .ok_or_else(|| Error::NotFound("Chat preparation expired or was already used").into())
    }
}

#[derive(Serialize)]
struct PreparedOutput<'a> {
    id: &'a str,
    request: &'a ProposalRequest,
    history_ids: Vec<String>,
}

pub(crate) async fn prepare(
    hub: &Hub,
    auth: &Authenticated,
    request: Incoming,
) -> HubResult<Outcome> {
    let input: ChatInput = request.json(CHAT_BODY_LIMIT).await?;
    input.validate(true)?;
    let PreparedChat {
        request,
        scope,
        history_ids,
    } = build_request(hub, auth, input, true).await?;
    let outcome = Outcome::json(PreparedOutput {
        id: &auth.event,
        request: &request,
        history_ids,
    })?
    .domains(Some(scope.domains.clone()))
    .node_ids(scope.provenance.nodes.iter().cloned().collect());

    let ProposalTask::Chat { message, .. } = request.task else {
        unreachable!()
    };
    hub.chat_preparations
        .lock()
        .map_err(|_| Problem::internal())?
        .insert(PendingTurn {
            id: auth.event.clone(),
            owner: auth.id.clone(),
            created: Instant::now(),
            message: scope.remember.then_some(message),
            scope,
        });
    Ok(outcome)
}

#[derive(Deserialize)]
struct CompleteInput {
    id: String,
    proposal: Proposal,
}

pub(crate) async fn complete(
    hub: &Hub,
    auth: &Authenticated,
    request: Incoming,
) -> HubResult<Outcome> {
    let CompleteInput { id, proposal } = request.json(CHAT_BODY_LIMIT).await?;
    let PendingTurn { scope, message, .. } = hub
        .chat_preparations
        .lock()
        .map_err(|_| Problem::internal())?
        .take(&id, &auth.id)?;
    let (scope, operations, answer) = with_client(hub, auth, move |db, client| {
        let mut client = client.clone();
        scope.check(db, &mut client)?;
        if client.write_policy != scope.write_policy {
            return Err(Error::Forbidden("Chat write access changed during the turn").into());
        }
        let mut graph = db.context_graph(&scope.domains, &scope.node_ids)?;
        graph.edges.retain(|edge| scope.edge_ids.contains(&edge.id));
        if graph.edges.len() != scope.edge_ids.len() {
            return Err(Error::Forbidden("Chat context changed during the turn").into());
        }
        let validation_context = proposal_context(
            ProposalTask::Chat {
                message: String::new(),
                history: Vec::new(),
            },
            scope.domains.clone(),
            graph,
            Vec::new(),
            None,
        );
        proposal
            .validate(&validation_context)
            .map_err(|_| Error::Invalid("Invalid or out-of-scope Chat proposal"))?;
        let operations = scope.validate_operations(db, &client, proposal.operations)?;
        let answer = if scope.file.is_some() {
            String::new()
        } else {
            proposal.message
        };
        Ok((scope, operations, answer))
    })
    .await?;
    let context_id = message.and_then(|message| {
        scope.remember(
            hub,
            auth.id.clone(),
            auth.event.clone(),
            ChatTurn {
                message,
                answer,
                pending_operations: operations.clone(),
                pending_replacement: None,
            },
        )
    });
    Ok(
        Outcome::json(json!({ "operations": operations, "context_id": context_id }))?
            .domains(Some(scope.domains))
            .node_ids(scope.provenance.nodes.into_iter().collect()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use recallos_core::WritePolicy;

    fn preparation(id: usize, created: Instant) -> PendingTurn {
        PendingTurn {
            id: id.to_string(),
            owner: "desktop".into(),
            created,
            scope: TurnScope {
                domains: vec!["school".into()],
                node_ids: Vec::new(),
                edge_ids: Default::default(),
                provenance: Default::default(),
                write_policy: WritePolicy::None,
                file: None,
                remember: false,
                retrieval: None,
            },
            message: None,
        }
    }

    #[test]
    fn preparations_expire_and_evict_the_oldest_at_capacity() {
        let mut pending = Preparations::default();
        let now = Instant::now();
        pending.insert(preparation(0, now - PREPARATION_LIFETIME));
        assert!(pending.take("0", "desktop").is_err());
        for id in 0..=MAX_PREPARATIONS {
            pending.insert(preparation(id, now));
        }
        assert_eq!(pending.0.len(), MAX_PREPARATIONS);
        assert!(pending.take("0", "desktop").is_err());
        assert!(pending.take("1", "another client").is_err());
        assert!(pending.take("1", "desktop").is_ok());
        assert!(pending.take("1", "desktop").is_err());
    }
}
