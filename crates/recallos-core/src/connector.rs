use crate::{
    access::Scope, encode, id, ingest::IngestRouting, now, storage::json_column, Client,
    ConnectorHealth, Error, IngestedRecord, Result, Store, WritePolicy,
};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const HEARTBEAT_SECONDS: i64 = 30;
const QUEUE_SECONDS: i64 = 120;
const RUN_SECONDS: i64 = 360;

#[derive(Debug, Deserialize)]
pub struct ConnectorWorkerRequest {
    device: String,
    #[serde(flatten)]
    action: WorkerAction,
}

impl ConnectorWorkerRequest {
    pub fn device(&self) -> &str {
        &self.device
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum WorkerAction {
    Poll {
        session: String,
        domain_id: String,
        folder_domains: Vec<String>,
        continuous: bool,
        due: bool,
    },
    Ingest {
        run_id: String,
        records: Vec<IngestedRecord>,
    },
    Finish {
        run_id: String,
        status: ConnectorHealth,
        message: Option<String>,
    },
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Activity {
    #[default]
    Idle,
    Queued {
        until: i64,
    },
    Running {
        id: String,
        until: i64,
    },
}

#[derive(Deserialize, Serialize)]
struct RunResult {
    id: String,
    finished_at: String,
    status: ConnectorHealth,
    message: Option<String>,
    domains: Vec<String>,
}

#[derive(Deserialize, Serialize)]
struct WorkerState {
    config_domain: String,
    folder_domains: Vec<String>,
    default_domain: Option<String>,
    continuous: bool,
    session: String,
    heartbeat_until: i64,
    activity: Activity,
    last_run: Option<RunResult>,
}

struct Worker {
    connector: String,
    device: String,
    owner: String,
    state: WorkerState,
}

impl WorkerState {
    fn domain(&self) -> &str {
        self.default_domain
            .as_deref()
            .unwrap_or(&self.config_domain)
    }

    fn routing_domains(&self) -> Vec<String> {
        let mut domains = self.folder_domains.clone();
        domains.push(self.config_domain.clone());
        domains.push(self.domain().to_owned());
        domains.sort();
        domains.dedup();
        domains
    }

    fn config_granted(&self, grants: &[String]) -> bool {
        grants.contains(&self.config_domain)
            && self
                .folder_domains
                .iter()
                .all(|domain| grants.contains(domain))
    }

    fn expire_run(&mut self, time: i64) {
        if let Activity::Running { id, until } = &self.activity {
            if *until <= time {
                self.last_run = Some(RunResult {
                    id: id.clone(),
                    finished_at: DateTime::from_timestamp(*until, 0)
                        .map(|t| t.to_rfc3339_opts(SecondsFormat::Secs, true))
                        .unwrap_or_else(now),
                    status: ConnectorHealth::Error,
                    message: Some("Worker stopped reporting before the run finished.".into()),
                    domains: self.routing_domains(),
                });
                self.activity = Activity::Idle;
            }
        }
    }

    fn active(&self, run_id: &str) -> Result<()> {
        match &self.activity {
            Activity::Running { id, until } if id == run_id && *until > Utc::now().timestamp() => {
                Ok(())
            }
            _ => Err(Error::Conflict("Connector run is no longer active")),
        }
    }
}

impl Worker {
    fn view(&self, db: &Connection, caller: &Client) -> Result<Value> {
        let time = Utc::now().timestamp();
        let state = &self.state;
        let owner_grants = self.write_grants(db)?;
        let ready = self.authorized(&owner_grants);
        let available_domains: Vec<_> = caller
            .allowed_domains
            .iter()
            .filter(|domain| {
                caller.is_admin
                    && caller.write_policy == WritePolicy::AutoWithUndo
                    && state.config_granted(&owner_grants)
                    && owner_grants.contains(domain)
            })
            .collect();
        let (activity, running) = match state.activity {
            Activity::Running { .. } => ("running", true),
            Activity::Queued { until } if until > time => ("queued", false),
            Activity::Queued { .. } => ("expired", false),
            Activity::Idle => ("idle", false),
        };
        Ok(json!({
            "connector": self.connector,
            "device": self.device,
            "domain_id": state.domain(),
            "available_domains": available_domains,
            "continuous": state.continuous,
            "online": ready && state.continuous && (state.heartbeat_until > time || running),
            "worker_authorized": ready,
            "activity": activity,
            "last_run": state.last_run.as_ref().filter(|run| run.domains.iter().all(|domain|
                caller.allowed_domains.contains(domain)
            )).map(|run| json!({
                "finished_at": run.finished_at, "status": run.status, "message": run.message,
            })),
        }))
    }

    fn write_grants(&self, db: &Connection) -> Result<Vec<String>> {
        let (policy, grants) = db.query_row(
            "SELECT write_policy,allowed_domains_json FROM api_clients WHERE id=?1",
            [&self.owner],
            |row| Ok((row.get::<_, String>(0)?, json_column(row, 1)?)),
        )?;
        Ok(if policy == "auto_with_undo" {
            grants
        } else {
            vec![]
        })
    }

    fn authorized(&self, grants: &[String]) -> bool {
        self.state
            .routing_domains()
            .iter()
            .all(|domain| grants.contains(domain))
    }

    fn visible_to(&self, client: &Client) -> bool {
        self.authorized(&client.allowed_domains)
    }
}

fn worker_row(row: &Row<'_>) -> rusqlite::Result<Worker> {
    Ok(Worker {
        connector: row.get(0)?,
        device: row.get(1)?,
        owner: row.get(2)?,
        state: json_column(row, 3)?,
    })
}

fn load(db: &Connection, connector: &str, device: &str) -> Result<Option<Worker>> {
    Ok(db
        .query_row(
            "SELECT connector, device, client_id, state_json FROM connector_workers
         WHERE connector=?1 AND device=?2",
            params![connector, device],
            worker_row,
        )
        .optional()?)
}

fn save(db: &Connection, worker: &Worker) -> Result<()> {
    db.execute(
        "INSERT INTO connector_workers VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(connector, device) DO UPDATE SET state_json=excluded.state_json",
        params![
            worker.connector,
            worker.device,
            worker.owner,
            encode(&worker.state)?
        ],
    )?;
    Ok(())
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
}

impl Store {
    pub fn connector_worker_route(
        &self,
        connector: &str,
        device: &str,
    ) -> Result<Option<(String, Vec<String>)>> {
        Ok(load(&self.db, connector, device)?
            .map(|worker| (worker.owner, worker.state.routing_domains())))
    }

    pub fn connector_workers(&self, client: &Client) -> Result<Vec<Value>> {
        let mut query = self.db.prepare(
            "SELECT connector, device, client_id, state_json FROM connector_workers
             ORDER BY connector, device",
        )?;
        let mut workers = Vec::new();
        for row in query.query_map([], worker_row)? {
            let mut worker = row?;
            if worker.visible_to(client) {
                worker.state.expire_run(Utc::now().timestamp());
                workers.push(worker.view(&self.db, client)?);
            }
        }
        Ok(workers)
    }

    pub fn control_connector(
        &mut self,
        client: &Client,
        connector: &str,
        device: &str,
        domain: Option<String>,
    ) -> Result<Value> {
        client.require_admin()?;
        client.require_auto_writer()?;
        let tx = self.transaction()?;
        let mut worker = load(&tx, connector, device)?
            .filter(|worker| worker.visible_to(client))
            .ok_or(Error::NotFound("Connector worker not found"))?;
        let time = Utc::now().timestamp();
        worker.state.expire_run(time);
        if matches!(worker.state.activity, Activity::Running { .. }) {
            return Err(Error::Conflict("A sync is already running"));
        }
        let grants = worker.write_grants(&tx)?;
        if let Some(domain) = domain {
            if !grants.contains(&domain) || !client.allowed_domains.contains(&domain) {
                return Err(Error::Forbidden(
                    "Both you and the worker need access to the new domain",
                ));
            }
            worker.state.default_domain = Some(domain);
            if !worker.authorized(&grants) {
                return Err(Error::Forbidden(
                    "The worker token needs access to its configured domains",
                ));
            }
        } else {
            if matches!(worker.state.activity, Activity::Queued { until } if until > time) {
                return Err(Error::Conflict("A sync is already queued"));
            }
            if !worker.authorized(&grants) {
                return Err(Error::Forbidden(
                    "The worker token needs write access to its configured domains",
                ));
            }
            if !worker.state.continuous || worker.state.heartbeat_until <= time {
                return Err(Error::Conflict(
                    "The worker is offline or only runs on demand",
                ));
            }
            worker.state.activity = Activity::Queued {
                until: time + QUEUE_SECONDS,
            };
        }
        save(&tx, &worker)?;
        let view = worker.view(&tx, client)?;
        tx.commit()?;
        Ok(view)
    }

    pub fn connector_worker_action(
        &mut self,
        client: &Client,
        connector: String,
        request: ConnectorWorkerRequest,
    ) -> Result<Value> {
        client.require_auto_writer()?;
        let ConnectorWorkerRequest { device, action } = request;
        if !valid_id(&connector) || !valid_id(&device) {
            return Err(Error::Invalid("Invalid connector or device ID"));
        }
        let tx = self.transaction()?;
        let existing = load(&tx, &connector, &device)?;
        if existing
            .as_ref()
            .is_some_and(|worker| worker.owner != client.id)
        {
            return Err(Error::NotFound("Connector worker not found"));
        }
        let time = Utc::now().timestamp();

        let response = match action {
            WorkerAction::Poll {
                session,
                domain_id,
                mut folder_domains,
                continuous,
                due,
            } => {
                if !valid_id(&session) {
                    return Err(Error::Invalid("Invalid worker session"));
                }
                folder_domains.sort();
                folder_domains.dedup();
                let mut worker = existing.unwrap_or_else(|| Worker {
                    connector,
                    device,
                    owner: client.id.clone(),
                    state: WorkerState {
                        config_domain: domain_id.clone(),
                        folder_domains: vec![],
                        default_domain: None,
                        continuous,
                        session: session.clone(),
                        heartbeat_until: 0,
                        activity: Activity::Idle,
                        last_run: None,
                    },
                });
                let state = &mut worker.state;
                state.expire_run(time);
                if matches!(state.activity, Activity::Running { .. })
                    || (state.session != session && state.heartbeat_until > time)
                {
                    return Err(Error::Conflict("Another session is using this worker ID"));
                }
                state.config_domain = domain_id;
                state.folder_domains = folder_domains;
                Scope::select(&client.allowed_domains, Some(&state.routing_domains()))?;
                state.session = session;
                state.continuous = continuous;
                state.heartbeat_until = if continuous {
                    time + HEARTBEAT_SECONDS
                } else {
                    0
                };
                let queued = matches!(state.activity, Activity::Queued { until } if until > time);
                let run_id = (due || queued).then(id);
                if let Some(id) = &run_id {
                    state.activity = Activity::Running {
                        id: id.clone(),
                        until: time + RUN_SECONDS,
                    };
                }
                let response = json!({"domain_id": state.domain(), "run_id": run_id});
                save(&tx, &worker)?;
                response
            }
            action => {
                let mut worker = existing.ok_or(Error::NotFound("Connector worker not found"))?;
                let state = &mut worker.state;
                if !state
                    .routing_domains()
                    .iter()
                    .all(|domain| client.allowed_domains.contains(domain))
                {
                    return Err(Error::Forbidden(
                        "The worker token needs access to its configured domains",
                    ));
                }
                match action {
                    WorkerAction::Ingest { run_id, records } => {
                        state.active(&run_id)?;
                        if records.iter().any(|record| {
                            record.connector != connector
                                || record.device_id.as_deref() != Some(device.as_str())
                                || (record.domain_id != state.domain()
                                    && !state.folder_domains.contains(&record.domain_id))
                        }) {
                            return Err(Error::Forbidden(
                                "Record is outside this worker's identity or routing domains",
                            ));
                        }
                        serde_json::to_value(Store::ingest_records(
                            &tx,
                            client,
                            &records,
                            IngestRouting::PreserveExisting,
                        )?)?
                    }
                    WorkerAction::Finish {
                        run_id,
                        status,
                        message,
                    } => {
                        if message.as_ref().is_some_and(|message| message.len() > 2048) {
                            return Err(Error::Invalid(
                                "Connector status message exceeds 2048 bytes",
                            ));
                        }
                        if !state.last_run.as_ref().is_some_and(|run| run.id == run_id) {
                            state.active(&run_id)?;
                            state.last_run = Some(RunResult {
                                id: run_id,
                                finished_at: now(),
                                status,
                                message,
                                domains: state.routing_domains(),
                            });
                            state.activity = Activity::Idle;
                            state.heartbeat_until = if state.continuous {
                                time + HEARTBEAT_SECONDS
                            } else {
                                0
                            };
                            save(&tx, &worker)?;
                        }
                        json!({"acknowledged": true})
                    }
                    WorkerAction::Poll { .. } => unreachable!(),
                }
            }
        };
        tx.commit()?;
        Ok(response)
    }
}
