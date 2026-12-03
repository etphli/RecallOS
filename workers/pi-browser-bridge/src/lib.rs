mod config;
pub use config::{Config, Credential, Source};
mod oauth;
mod secrets;

use std::{future::pending, path::Path, sync::Arc, time::Duration};

use config::State;
use recallos_connectors::{ApiClient, Error, IngestedRecord, files::LocalFiles};
use reqwest::Method;
pub use secrets::{Secrets, generate_key, write_private};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::watch;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

const BATCH_BYTES: usize = 512 * 1024;
const BATCH_RECORDS: usize = 50;
const COMMANDS: &str = "  run CONFIG [--once]\n  authorize CONFIG\n  credential-keygen KEY_FILE\n  credential-import CONFIG CREDENTIAL_FILE < PRIVATE_INPUT\n  credential-migrate CONFIG CREDENTIAL_FILE";

pub async fn command() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [help] if help == "--help" || help == "-h" => {
            println!("RecallOS connector worker\n\n{COMMANDS}");
            Ok(())
        }
        [command, path] if command == "run" => run(&Config::read(Path::new(path))?, false).await,
        [command, path, flag] if command == "run" && flag == "--once" => {
            run(&Config::read(Path::new(path))?, true).await
        }
        [command, path] if command == "authorize" => {
            let config = Config::read(Path::new(path))?;
            let secrets = Secrets::open(config.credential_key_file.as_deref())?;
            let (provider, credential) = config
                .source
                .oauth()
                .ok_or("This source has no browser consent flow")?;
            let _state = State::open(&config)?;
            provider.authorize(credential, &secrets).await?;
            println!("Authorization saved.");
            Ok(())
        }
        [command, key] if command == "credential-keygen" => generate_key(Path::new(key)),
        [command, config, path]
            if command == "credential-import" || command == "credential-migrate" =>
        {
            let config = Config::read(Path::new(config))?;
            let path = Path::new(path);
            if !config.credential_paths().contains(&path) {
                return Err("Use a credential file path from the worker config".into());
            }
            let secrets = Secrets::open(config.credential_key_file.as_deref())?;
            let _state = State::open(&config)?;
            if command == "credential-import" {
                secrets.import(path)
            } else {
                secrets.migrate(path)
            }
        }
        _ => Err(format!("Usage: recallos-pi-browser-bridge <command>\n{COMMANDS}").into()),
    }
}

#[derive(Deserialize)]
struct Plan {
    domain_id: String,
    run_id: Option<String>,
}

pub async fn run(config: &Config, once: bool) -> Result<()> {
    run_worker(config, once, None).await
}

pub async fn run_managed(mut changes: watch::Receiver<Arc<Config>>) -> Result<()> {
    let initial = changes.borrow_and_update().clone();
    run_worker(&initial, false, Some(changes)).await
}

async fn run_worker(
    initial: &Config,
    once: bool,
    mut changes: Option<watch::Receiver<Arc<Config>>>,
) -> Result<()> {
    let config = initial;
    let state = State::open(config)?;
    let secrets = Secrets::open(config.credential_key_file.as_deref())?;
    let hub = HubClient {
        api: ApiClient::without_token(&config.hub)?,
        secrets: &secrets,
        token_file: &config.hub_token_file,
    };
    let mut random = [0_u8; 16];
    getrandom::fill(&mut random).map_err(|_| "Could not create worker session ID")?;
    let session = format!("{:032x}", u128::from_be_bytes(random));
    let (sender, mut changed) = tokio::sync::mpsc::channel(1);
    let mut watcher = None;
    let mut next_sync = tokio::time::Instant::now();
    let mut due = true;
    let mut replacement = None;
    loop {
        let config = replacement.as_deref().unwrap_or(initial);
        let folder_domains = match &config.source {
            Source::Gdrive { folder_domains, .. } => folder_domains.values().collect::<Vec<_>>(),
            _ => vec![],
        };
        let request = json!({
            "device": config.device, "action": "poll", "session": session,
            "domain_id": config.domain, "folder_domains": folder_domains,
            "continuous": !once, "due": due,
        });
        let plan = worker_request(&hub, config, request)
            .await
            .and_then(|response| Ok(serde_json::from_value::<Plan>(response)?));
        match plan {
            Ok(Plan {
                domain_id,
                run_id: Some(run_id),
            }) => {
                let state_key = format!(
                    "{:x}",
                    Sha256::digest(serde_json::to_vec(&(
                        &config.hub,
                        &config.domain,
                        &config.device,
                        &config.source,
                    ))?)
                );
                let result = sync(
                    &hub, config, &state, &secrets, &state_key, domain_id, &run_id,
                )
                .await;
                if once {
                    return result;
                }
                if let Err(error) = result {
                    eprintln!("{} sync failed: {error}", config.source.name());
                }
                if watcher.is_none()
                    && let Source::LocalFs {
                        root,
                        root_id,
                        max_file_bytes,
                    } = &config.source
                {
                    match LocalFiles::new(
                        root.clone(),
                        root_id.clone(),
                        config.scope(config.domain.clone()),
                        *max_file_bytes,
                    )
                    .and_then(|files| files.watch(sender.clone()))
                    {
                        Ok(started) => watcher = Some(started),
                        Err(error) => eprintln!("Folder watcher unavailable: {error}"),
                    }
                }
                due = false;
                next_sync =
                    tokio::time::Instant::now() + Duration::from_secs(config.interval_seconds);
            }
            Ok(_) if once => return Err("The hub did not start the requested run".into()),
            Err(error) if once => return Err(error),
            Err(error) => eprintln!(
                "{} could not check in with the hub: {error}",
                config.source.name()
            ),
            Ok(_) => {}
        }

        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(5)) => {},
            _ = tokio::time::sleep_until(next_sync), if !due => { due = true; }
            _ = changed.recv(), if watcher.is_some() => {
                tokio::time::sleep(Duration::from_millis(500)).await;
                while changed.try_recv().is_ok() {}
                due = true;
            }
            changed = async {
                match changes.as_mut() {
                    Some(changes) => {
                        changes.changed().await.ok()?;
                        Some(changes.borrow_and_update().clone())
                    }
                    None => pending().await,
                }
            } => {
                let Some(config) = changed else { return Ok(()); };
                replacement = Some(config);
                due = true;
            }
        }
    }
}

struct HubClient<'a> {
    api: ApiClient,
    secrets: &'a Secrets,
    token_file: &'a Path,
}

async fn worker_request(hub: &HubClient<'_>, config: &Config, body: Value) -> Result<Value> {
    let token = hub.secrets.read(hub.token_file)?;
    let endpoint = &["v1", "connectors", config.source.name(), "worker"];
    let result = hub
        .api
        .clone()
        .with_token(token.clone())
        .send_json(Method::POST, endpoint, &body)
        .await;
    if matches!(result, Err(Error::Http(401))) {
        let current = hub.secrets.read(hub.token_file)?;
        if current != token {
            return Ok(hub
                .api
                .clone()
                .with_token(current)
                .send_json(Method::POST, endpoint, &body)
                .await?);
        }
    }
    Ok(result?)
}

async fn sync(
    hub: &HubClient<'_>,
    config: &Config,
    state: &State,
    secrets: &Secrets,
    state_key: &str,
    domain_id: String,
    run_id: &str,
) -> Result<()> {
    let run = async {
        let cursor = state
            .cursor(state_key)
            .map_err(|error| ("error", "Could not read the worker cursor.", error))?;
        let source = config
            .source
            .connector(config.scope(domain_id), secrets, &config.state_dir)
            .await
            .map_err(source_error)?;
        let synced = source
            .sync(cursor.as_deref())
            .await
            .map_err(|error| source_error(error.into()))?;
        if synced.records.is_empty() && synced.warnings > 0 {
            return Err((
                "error",
                "No records could be imported. Check the source files and worker log.",
                "No records were importable".into(),
            ));
        }
        let pdf_replacement_deferred = ingest(hub, config, run_id, &synced.records).await.map_err(
            |error| {
                (
                    "error",
                    "The hub could not accept the sync batch. Check worker permissions and logs.",
                    error,
                )
            },
        )?;
        if let Some(cursor) = &synced.next_cursor {
            state
                .save(state_key, cursor)
                .map_err(|error| ("error", "Could not save the worker cursor.", error))?;
        }
        let warning = if pdf_replacement_deferred {
            let partial = synced
                .warning_message
                .as_deref()
                .unwrap_or("Partial PDF import.");
            Some(format!(
                "{partial} RecallOS kept the existing text because it could not identify the previously imported file. Reimport with working OCR to replace it."
            ))
        } else {
            synced.warning_message
        };
        Ok::<_, Failure>((synced.records.len(), synced.warnings, warning))
    };
    let result = tokio::time::timeout(Duration::from_secs(300), run)
        .await
        .unwrap_or_else(|error| Err(("error", "The connector run timed out.", error.into())));
    let (status, message) = match &result {
        Ok((_, _, Some(warning))) => ("connected", Some(warning.clone())),
        Ok((_, 0, None)) => ("connected", None),
        Ok((_, warnings, None)) => (
            "connected",
            Some(format!(
                "{warnings} item(s) or document contents could not be imported."
            )),
        ),
        Err((status, message, _)) => (*status, Some((*message).to_owned())),
    };
    let reported = worker_request(
        hub,
        config,
        json!({
            "device": config.device, "action": "finish", "run_id": run_id,
            "status": status, "message": message,
        }),
    )
    .await
    .and_then(|response| {
        if response["acknowledged"] == true {
            Ok(())
        } else {
            Err("The hub did not acknowledge the run result".into())
        }
    });
    if let Err(error) = &reported {
        eprintln!("Connector run result could not be recorded: {error}");
    }
    let (records, _, warning) = result.map_err(|(_, _, error)| error)?;
    reported?;
    if let Some(warning) = warning {
        eprintln!("{warning}");
    }
    println!(
        "{} sync acknowledged {records} record(s)",
        config.source.name()
    );
    Ok(())
}

type Failure = (
    &'static str,
    &'static str,
    Box<dyn std::error::Error + Send + Sync>,
);

fn source_error(error: Box<dyn std::error::Error + Send + Sync>) -> Failure {
    let (status, message) = match error.downcast_ref::<Error>() {
        Some(Error::Http(401) | Error::Reauth) => (
            "needs_reauth",
            "Renew authorization or import an approved export.",
        ),
        Some(Error::AmbiguousDelimiter) => (
            "error",
            "Excel CSV separator is ambiguous. Add sep=; or sep=, on its own first line and retry.",
        ),
        Some(Error::Http(403)) => (
            "error",
            "The provider denied access. Check the granted permissions.",
        ),
        _ => ("error", "Source sync failed. Check the worker log."),
    };
    (status, message, error)
}

async fn ingest(
    hub: &HubClient<'_>,
    config: &Config,
    run_id: &str,
    records: &[IngestedRecord],
) -> Result<bool> {
    // Preflight every record before making a write so a local size error doesn't partially commit.
    let sizes: Vec<usize> = records
        .iter()
        .map(|record| serde_json::to_vec(record).map(|bytes| bytes.len() + 1))
        .collect::<std::result::Result<_, _>>()?;
    if sizes.iter().any(|size| *size + 16 > BATCH_BYTES) {
        return Err("A projected record exceeds the hub batch byte limit".into());
    }
    let mut start = 0;
    let mut pdf_replacement_deferred = false;
    while start < records.len() {
        let mut total = 16;
        let mut end = start;
        while end < records.len()
            && end - start < BATCH_RECORDS
            && total + sizes[end] <= BATCH_BYTES
        {
            total += sizes[end];
            end += 1;
        }
        let result = worker_request(
            hub,
            config,
            json!({
                "device": config.device, "action": "ingest", "run_id": run_id,
                "records": &records[start..end],
            }),
        )
        .await?;
        let Some(results) = result["results"].as_array().filter(|results| {
            results.len() == end - start
                && results.iter().all(|result| {
                    result["source_id"].is_string()
                        && result["node_id"].is_string()
                        && matches!(
                            result["status"].as_str(),
                            Some("created" | "updated" | "unchanged")
                        )
                })
        }) else {
            return Err("The hub returned an incomplete ingest acknowledgement".into());
        };
        pdf_replacement_deferred |= results
            .iter()
            .any(|result| result["pdf_replacement_deferred"] == true);
        start = end;
    }
    Ok(pdf_replacement_deferred)
}
