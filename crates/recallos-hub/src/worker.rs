use crate::{chat::proposal_context, Hub, HubResult};
use recallos_codex::{CancellationToken, ProposalRequest, ProposalTask};
use recallos_core::{BackgroundCheckpoint, Client, Error, Source, Store};
use sha2::{Digest, Sha256};
use std::time::Duration;

#[derive(PartialEq, Eq)]
enum Work {
    Source { id: String, synced_at: String },
    Profile { fingerprint: String },
}

pub(crate) async fn run(
    hub: &Hub,
    client_id: String,
    interval: Duration,
    cancellation: CancellationToken,
) {
    let Some(runner) = &hub.codex else { return };
    let mut ticker = tokio::time::interval(interval.max(Duration::from_secs(1)));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut prefer_profile = false;
    loop {
        tokio::select! {
            _ = cancellation.cancelled() => return,
            _ = ticker.tick() => {},
        }
        prefer_profile = !prefer_profile;
        let worker_id = client_id.clone();
        let domains = match hub
            .run(move |db| {
                let client = db.client_by_id(&worker_id)?;
                client.require_auto_writer()?;
                Ok(client.allowed_domains)
            })
            .await
        {
            Ok(domains) => domains,
            Err(error) => {
                eprintln!(
                    "recallos-hub: Codex worker client unavailable ({})",
                    error.code
                );
                continue;
            }
        };
        for domain in domains {
            if cancellation.is_cancelled() {
                return;
            }
            let Ok(_permit) = hub.codex_slots.clone().try_acquire_owned() else {
                break;
            };
            let worker_id = client_id.clone();
            let selected = domain.clone();
            let pending = hub
                .run(move |db| prepare(db, &worker_id, &selected, prefer_profile))
                .await;
            let (request, work) = match pending {
                Ok(Some(pending)) => pending,
                Ok(None) => continue,
                Err(error) => {
                    eprintln!(
                        "recallos-hub: could not prepare Codex worker turn ({})",
                        error.code
                    );
                    continue;
                }
            };
            let proposal = tokio::select! {
                _ = cancellation.cancelled() => return,
                result = runner.propose_stream(&request,&cancellation,|_| {}) => result,
            };
            let operations = match proposal {
                Ok(proposal) => proposal.operations,
                Err(error) => {
                    eprintln!("recallos-hub: Codex worker turn failed: {error}");
                    continue;
                }
            };
            let worker_id = client_id.clone();
            if let Err(error) = hub
                .run(move |db| {
                    let client = db.client_by_id(&worker_id)?;
                    let checkpoint = match &work {
                        Work::Source { id, synced_at } => {
                            let current = prepare(db, &worker_id, &domain, false)?;
                            let Some((current_request, current_work)) = current else {
                                return Ok(());
                            };
                            if current_work != work
                                || serde_json::to_vec(&current_request)?
                                    != serde_json::to_vec(&request)?
                            {
                                return Err(Error::Conflict(
                                    "Source or graph context changed during the Codex turn",
                                )
                                .into());
                            }
                            BackgroundCheckpoint::Source { id, synced_at }
                        }
                        Work::Profile { fingerprint } => {
                            let Some((_, current)) = profile(db, &client, &domain)? else {
                                return Ok(());
                            };
                            if current != *fingerprint {
                                return Err(Error::Conflict(
                                    "Profile context changed during the Codex turn",
                                )
                                .into());
                            }
                            BackgroundCheckpoint::Profile {
                                domain_id: &domain,
                                context_hash: fingerprint,
                            }
                        }
                    };
                    Ok(db.finish_background(&client, &domain, &operations, checkpoint)?)
                })
                .await
            {
                eprintln!(
                    "recallos-hub: could not apply Codex worker result ({})",
                    error.code
                );
            }
        }
    }
}

fn prepare(
    db: &Store,
    client_id: &str,
    domain: &str,
    prefer_profile: bool,
) -> HubResult<Option<(ProposalRequest, Work)>> {
    let client = db.client_by_id(client_id)?;
    if prefer_profile {
        if let Some((context, fingerprint)) = profile(db, &client, domain)? {
            return Ok(Some((context, Work::Profile { fingerprint })));
        }
    }
    let grants = [domain.to_owned()];
    if let Some(source) = db
        .pending_background_sources(&client, domain)?
        .into_iter()
        .next()
    {
        let checkpoint = Work::Source {
            id: source.id.clone(),
            synced_at: source.synced_at.clone(),
        };
        let graph = db.graph(&grants, None, &[], 16)?;
        let sources = vec![source];
        let request = proposal_context(
            ProposalTask::Ingestion,
            grants.to_vec(),
            graph,
            sources,
            None,
        );
        return Ok(Some((request, checkpoint)));
    }
    if prefer_profile {
        Ok(None)
    } else {
        Ok(profile(db, &client, domain)?
            .map(|(context, fingerprint)| (context, Work::Profile { fingerprint })))
    }
}

fn profile(
    db: &Store,
    client: &Client,
    domain: &str,
) -> HubResult<Option<(ProposalRequest, String)>> {
    if !client.allowed_domains.iter().any(|grant| grant == domain) {
        return Err(Error::Forbidden("Profile domain is outside the worker's grants").into());
    }
    let grants = [domain.to_owned()];
    let mut graph = db.graph(&grants, None, &[], 25)?;
    graph.nodes.retain(|node| node.kind != "profile_digest");
    graph.nodes.truncate(24);
    graph.edges.retain(|edge| {
        graph.nodes.iter().any(|node| node.id == edge.from_node_id)
            && graph.nodes.iter().any(|node| node.id == edge.to_node_id)
    });
    if graph.nodes.is_empty() {
        return Ok(None);
    }
    let node_ids: Vec<_> = graph.nodes.iter().map(|node| node.id.clone()).collect();
    let sources: Vec<Source> = db.context_sources(&grants, &node_ids)?;
    let task = ProposalTask::Profile {
        domain: domain.to_owned(),
    };
    let mut context = proposal_context(task, grants.to_vec(), graph, sources, None);
    let fingerprint = format!("{:x}", Sha256::digest(serde_json::to_vec(&context)?));
    if db.profile_is_current(client, domain, &fingerprint)? {
        return Ok(None);
    }
    let profile = db.profile(&grants, Some(domain))?;
    let profile_ids: Vec<_> = profile.iter().take(1).map(|node| node.id.clone()).collect();
    let seeded = db.context_graph(&grants, &profile_ids)?;
    let seeded = proposal_context(context.task.clone(), grants.to_vec(), seeded, vec![], None);
    context.nodes.extend(seeded.nodes);
    Ok(Some((context, fingerprint)))
}
