use crate::{chat, with_client, Authenticated, Hub, HubResult, Incoming, Outcome, Problem};
use axum::http::{Method, StatusCode};
use recallos_core::{
    BatchInput, BatchStatus, ClarificationDefer, ClarificationResolution, ClientInput,
    ConnectorStatusInput, ConnectorWorkerRequest, Domain, Error, IngestedRecord, Search,
};
use serde::Deserialize;
use serde_json::json;

const SMALL_BODY: usize = 1024 * 1024;

#[derive(Deserialize)]
struct ListQuery {
    domains: Option<String>,
    kinds: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct SearchQuery {
    #[serde(default)]
    q: String,
    domains: Option<String>,
    kinds: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct Depth {
    depth: Option<usize>,
}

#[derive(Deserialize)]
struct Window {
    domain: Option<String>,
    from_iso: Option<String>,
    to_iso: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct Records {
    records: Vec<IngestedRecord>,
}

#[derive(Deserialize)]
struct ConnectorControl {
    device: String,
}

#[derive(Deserialize)]
struct ConnectorSettings {
    device: String,
    domain_id: String,
}

fn csv(value: String) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect()
}

pub(crate) async fn dispatch(
    hub: &Hub,
    auth: &Authenticated,
    request: Incoming,
) -> HubResult<Outcome> {
    match (&request.method, request.path.as_deref()) {
        (&Method::POST, Some("/v1/chat/prepare")) => chat::prepare(hub, auth, request).await,
        (&Method::POST, Some("/v1/chat/complete")) => chat::complete(hub, auth, request).await,
        (&Method::GET, Some("/v1/chat/models")) => chat::models(hub).await,
        (&Method::GET, Some("/v1/ai/status")) => {
            let chat = match &hub.codex {
                Some(runner) => match runner.chat_catalog().await {
                    Ok(catalog) => json!({"state":"available","model":catalog.default_model}),
                    Err(_) => json!({"state":"unavailable"}),
                },
                None => json!({"state":"disabled"}),
            };
            let background = match &hub.codex {
                Some(runner) if hub.background_worker_enabled => {
                    match runner.background_model().await {
                        Ok(model) => json!({"state":"available","model":model}),
                        Err(_) => json!({"state":"unavailable"}),
                    }
                }
                _ => json!({"state":"disabled"}),
            };
            Outcome::json(json!({"chat":chat,"background":background}))
        }
        (&Method::GET, Some("/v1/domains")) => {
            with_client(hub, auth, |db, client| {
                Outcome::json(json!({"domains":db.domains(&client.allowed_domains)?}))
            })
            .await
        }
        (&Method::POST, Some("/v1/domains")) => {
            let input: Domain = request.json(SMALL_BODY).await?;
            with_client(hub, auth, move |db, client| {
                let domain = db.add_domain(client, input)?;
                let domains = vec![domain.id.clone()];
                Ok(Outcome::json(domain)?
                    .status(StatusCode::CREATED)
                    .domains(Some(domains)))
            })
            .await
        }
        (&Method::GET, Some("/v1/graph")) => {
            let query: ListQuery = request.query()?;
            with_client(hub, auth, move |db, client| {
                let domains = query.domains.map(csv);
                let graph = db.graph(
                    &client.allowed_domains,
                    domains.as_deref(),
                    &query.kinds.map(csv).unwrap_or_default(),
                    query.limit.unwrap_or(5000),
                )?;
                Ok(Outcome::json(graph)?
                    .domains(domains.or_else(|| Some(client.allowed_domains.clone()))))
            })
            .await
        }
        (&Method::GET, Some("/v1/search")) => {
            let query: SearchQuery = request.query()?;
            search(
                hub,
                auth,
                Search {
                    query: query.q,
                    domains: query.domains.map(csv),
                    kinds: query.kinds.map(csv).unwrap_or_default(),
                    limit: query.limit,
                    embedding: None,
                },
            )
            .await
        }
        (&Method::POST, Some("/v1/search")) => {
            search(hub, auth, request.json(SMALL_BODY).await?).await
        }
        (&Method::GET, Some("/v1/nodes/{id}")) => {
            let id = request.id()?;
            let query: Depth = request.query()?;
            with_client(hub, auth, move |db, client| {
                let result =
                    db.neighborhood(&client.allowed_domains, &id, query.depth.unwrap_or(1))?;
                let domains = result
                    .nodes
                    .iter()
                    .map(|node| node.domain_id.clone())
                    .chain(
                        result
                            .sources
                            .iter()
                            .map(|source| source.domain_hint.clone()),
                    )
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .collect();
                // The IDs of edge sources also use the full authenticated scope.
                let domains = if result.edges.iter().any(|edge| edge.source_id.is_some()) {
                    client.allowed_domains.clone()
                } else {
                    domains
                };
                Ok(Outcome::json(result)?.domains(Some(domains)))
            })
            .await
        }
        (&Method::GET, Some("/v1/profile")) => {
            let query: Window = request.query()?;
            with_client(hub, auth, move |db, client| {
                let nodes = db.profile(&client.allowed_domains, query.domain.as_deref())?;
                Ok(Outcome::json(json!({"nodes":nodes}))?.domains(Some(
                    query
                        .domain
                        .map_or_else(|| client.allowed_domains.clone(), |domain| vec![domain]),
                )))
            })
            .await
        }
        (&Method::GET, Some("/v1/timeline")) => {
            let query: Window = request.query()?;
            with_client(hub, auth, move |db, client| {
                let nodes = db.timeline(
                    &client.allowed_domains,
                    query.domain.as_deref(),
                    query.from_iso.as_deref(),
                    query.to_iso.as_deref(),
                    query.limit.unwrap_or(50),
                )?;
                Ok(Outcome::json(json!({"nodes":nodes}))?.domains(Some(
                    query
                        .domain
                        .map_or_else(|| client.allowed_domains.clone(), |domain| vec![domain]),
                )))
            })
            .await
        }
        (&Method::POST, Some("/v1/batches/preview" | "/v1/batches")) => {
            let preview = request.path.as_deref() == Some("/v1/batches/preview");
            let batch: BatchInput = request.json(SMALL_BODY).await?;
            with_client(hub, auth, move |db, client| {
                let result = if preview {
                    db.preview(client, &batch)?
                } else {
                    db.apply(client, &batch)?
                };
                let status = if result.status == BatchStatus::Proposed {
                    StatusCode::ACCEPTED
                } else {
                    StatusCode::OK
                };
                Ok(Outcome::json(result)?
                    .status(status)
                    .domains(Some(client.allowed_domains.clone())))
            })
            .await
        }
        (&Method::POST, Some("/v1/batches/{id}/revert")) => {
            let id = request.id()?;
            with_client(hub, auth, move |db, client| {
                Ok(Outcome::json(db.revert(client, &id)?)?
                    .domains(Some(client.allowed_domains.clone())))
            })
            .await
        }
        (&Method::GET, Some("/v1/proposals")) => {
            with_client(hub, auth, |db, client| {
                Outcome::json(json!({"proposals":db.proposals(client)?}))
            })
            .await
        }
        (&Method::POST, Some("/v1/proposals/{id}/apply" | "/v1/proposals/{id}/reject")) => {
            let approve = request.path.as_deref() == Some("/v1/proposals/{id}/apply");
            let id = request.id()?;
            with_client(hub, auth, move |db, client| {
                Ok(match db.review_proposal(client, &id, approve)? {
                    Some(batch) => Outcome::json(batch)?,
                    None => Outcome::empty(),
                }
                .domains(Some(client.allowed_domains.clone())))
            })
            .await
        }
        (&Method::POST, Some("/v1/ingest")) => {
            let input: Records = request.json(32 * SMALL_BODY).await?;
            with_client(hub, auth, move |db, client| {
                Ok(Outcome::json(db.ingest(client, &input.records)?)?
                    .domains(Some(client.allowed_domains.clone())))
            })
            .await
        }
        (&Method::GET, Some("/v1/clarifications")) => {
            let query: ListQuery = request.query()?;
            with_client(hub, auth, move |db, client| {
                let domains = query.domains.map(csv);
                let clarifications =
                    db.clarifications(client, domains.as_deref(), query.limit.unwrap_or(20))?;
                let choices = if clarifications.is_empty() {
                    vec![]
                } else {
                    db.domains(&client.allowed_domains)?
                };
                Ok(
                    Outcome::json(json!({"clarifications":clarifications, "domains":choices}))?
                        .domains(Some(client.allowed_domains.clone())),
                )
            })
            .await
        }
        (&Method::POST, Some("/v1/clarifications/{id}/defer")) => {
            let id = request.id()?;
            let input: ClarificationDefer = request.json(SMALL_BODY).await?;
            with_client(hub, auth, move |db, client| {
                Ok(Outcome::json(db.defer_clarification(client, &id, input)?)?
                    .domains(Some(client.allowed_domains.clone())))
            })
            .await
        }
        (&Method::POST, Some("/v1/clarifications/{id}/resolve")) => {
            let id = request.id()?;
            let input: ClarificationResolution = request.json(SMALL_BODY).await?;
            with_client(hub, auth, move |db, client| {
                Ok(
                    Outcome::json(db.resolve_clarification(client, &id, input)?)?
                        .domains(Some(client.allowed_domains.clone())),
                )
            })
            .await
        }
        (&Method::GET, Some("/v1/connectors")) => {
            let managed = hub.managed_connectors.clone();
            with_client(hub, auth, move |db, client| {
                let connections = managed
                    .as_ref()
                    .map(|entries| entries.list(db, client))
                    .transpose()?
                    .unwrap_or_default();
                Outcome::json(json!({
                    "connectors": db.connector_status(&client.allowed_domains)?,
                    "workers": db.connector_workers(client)?,
                    "quick_setup": managed.is_some(),
                    "managed": connections,
                }))
            })
            .await
        }
        (&Method::PUT, Some("/v1/connectors/{id}/connection")) => {
            crate::managed_connectors::connect(hub, auth, request).await
        }
        (&Method::PUT, Some("/v1/connectors/{id}/settings")) => {
            let id = request.id()?;
            let input: ConnectorSettings = request.json(SMALL_BODY).await?;
            with_client(hub, auth, move |db, client| {
                Outcome::json(db.control_connector(
                    client,
                    &id,
                    &input.device,
                    Some(input.domain_id),
                )?)
            })
            .await
        }
        (&Method::POST, Some("/v1/connectors/{id}/sync")) => {
            let id = request.id()?;
            let input: ConnectorControl = request.json(SMALL_BODY).await?;
            with_client(hub, auth, move |db, client| {
                Ok(
                    Outcome::json(db.control_connector(client, &id, &input.device, None)?)?
                        .status(StatusCode::ACCEPTED),
                )
            })
            .await
        }
        (&Method::POST, Some("/v1/connectors/{id}/worker")) => {
            let id = request.id()?;
            let input: ConnectorWorkerRequest = request.json(SMALL_BODY).await?;
            let managed = hub.managed_connectors.clone();
            with_client(hub, auth, move |db, client| {
                if let Some(managed) = managed {
                    managed.require_worker_client(db, &id, input.device(), client)?;
                }
                Outcome::json(db.connector_worker_action(client, id, input)?)
            })
            .await
        }
        (&Method::PUT, Some("/v1/connectors/{id}")) => {
            let id = request.id()?;
            let input: ConnectorStatusInput = request.json(SMALL_BODY).await?;
            with_client(hub, auth, move |db, client| {
                let domains = vec![input.domain_id.clone()];
                Ok(Outcome::json(db.set_connector_status(client, id, input)?)?
                    .domains(Some(domains)))
            })
            .await
        }
        (&Method::GET, Some("/v1/access/me")) => {
            with_client(hub, auth, |_, client| {
                Ok(Outcome::json(client)?.domains(Some(client.allowed_domains.clone())))
            })
            .await
        }
        (&Method::GET, Some("/v1/access/clients")) => {
            with_client(hub, auth, |db, client| {
                Outcome::json(json!({"clients":db.list_clients(client)?}))
            })
            .await
        }
        (&Method::POST, Some("/v1/access/clients")) => {
            let input: ClientInput = request.json(SMALL_BODY).await?;
            with_client(hub, auth, move |db, client| {
                let domains = input.allowed_domains.clone();
                Ok(Outcome::json(db.create_client(client, input)?)?
                    .status(StatusCode::CREATED)
                    .domains(Some(domains)))
            })
            .await
        }
        (&Method::PUT, Some("/v1/access/clients/{id}")) => {
            let id = request.id()?;
            let input: ClientInput = request.json(SMALL_BODY).await?;
            with_client(hub, auth, move |db, client| {
                Ok(Outcome::json(db.update_client(client, &id, input)?)?
                    .domains(Some(client.allowed_domains.clone())))
            })
            .await
        }
        (&Method::DELETE, Some("/v1/access/clients/{id}")) => {
            let id = request.id()?;
            with_client(hub, auth, move |db, client| {
                db.delete_client(client, &id)?;
                Ok(Outcome::empty().domains(Some(client.allowed_domains.clone())))
            })
            .await
        }
        (&Method::POST, Some("/v1/access/clients/{id}/rotate")) => {
            let id = request.id()?;
            let managed = hub.managed_connectors.clone();
            with_client(hub, auth, move |db, client| {
                let issued = match managed {
                    Some(managed) => managed.rotate(db, client, &id)?,
                    None => db.rotate_client(client, &id)?,
                };
                let domains = issued.client.allowed_domains.clone();
                Ok(Outcome::json(issued)?.domains(Some(domains)))
            })
            .await
        }
        (&Method::GET, Some("/v1/access/audit")) => {
            let query: ListQuery = request.query()?;
            with_client(hub, auth, move |db, client| {
                Outcome::json(json!({"events":db.access_audit(client,query.limit.unwrap_or(100))?}))
            })
            .await
        }
        (_, None) => Err(Error::NotFound("Endpoint not found").into()),
        _ => Err(Problem::new(
            StatusCode::METHOD_NOT_ALLOWED,
            "method_not_allowed",
            "Method not allowed",
        )),
    }
}

async fn search(hub: &Hub, auth: &Authenticated, search: Search) -> HubResult<Outcome> {
    with_client(hub, auth, move |db, client| {
        let results = db.search(&client.allowed_domains, &search)?;
        Ok(Outcome::json(json!({"results":results}))?.domains(
            search
                .domains
                .or_else(|| Some(client.allowed_domains.clone())),
        ))
    })
    .await
}
