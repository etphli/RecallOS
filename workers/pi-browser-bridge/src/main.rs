mod config;
mod oauth;

use std::{path::Path, time::Duration};

use config::{Config, Source, State, secret};
use recallos_connectors::{ApiClient, ConnectorSync, Error, IngestedRecord, files::LocalFiles};
use reqwest::Method;
use serde_json::json;
use sha2::{Digest, Sha256};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

const BATCH_BYTES: usize = 512 * 1024;
const BATCH_RECORDS: usize = 50;

#[tokio::main]
async fn main() -> std::process::ExitCode {
    match command().await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

async fn command() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [help] if help == "--help" || help == "-h" => {
            println!("RecallOS connector worker\n\n  run CONFIG [--once]\n  authorize CONFIG");
            Ok(())
        }
        [command, path] if command == "run" => run(&Config::read(Path::new(path))?, false).await,
        [command, path, flag] if command == "run" && flag == "--once" => {
            run(&Config::read(Path::new(path))?, true).await
        }
        [command, path] if command == "authorize" => {
            let config = Config::read(Path::new(path))?;
            let (provider, credential) = config
                .source
                .oauth()
                .ok_or("This source has no browser consent flow")?;
            let _state = State::open(&config)?;
            provider.authorize(credential).await?;
            println!("Authorization saved.");
            Ok(())
        }
        _ => Err("Usage: recallos-pi-browser-bridge run CONFIG [--once] | authorize CONFIG".into()),
    }
}

async fn run(config: &Config, once: bool) -> Result<()> {
    let state = State::open(config)?;
    let hub = ApiClient::new(&config.hub, secret(&config.hub_token_file)?)?;
    probe(&hub, config).await?;
    let state_key = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(
            &config.hub,
            &config.domain,
            &config.device,
            &config.source,
        ))?)
    );
    let mut interval = tokio::time::interval(Duration::from_secs(config.interval_seconds));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    let mut local = None;
    let mut watcher = None;
    let (sender, mut changed) = tokio::sync::mpsc::channel(1);
    if !once
        && let Source::LocalFs {
            root,
            root_id,
            max_file_bytes,
        } = &config.source
    {
        let files = LocalFiles::new(
            root.clone(),
            root_id.clone(),
            config.scope(),
            *max_file_bytes,
        )?;
        watcher = Some(files.watch(sender)?);
        local = Some(files);
    }

    loop {
        tokio::select! {
            _ = interval.tick() => {},
            _ = changed.recv(), if watcher.is_some() => {
                tokio::time::sleep(Duration::from_millis(500)).await;
                while changed.try_recv().is_ok() {}
            }
        }
        let result = sync(&hub, config, &state, &state_key, local.as_ref()).await;
        if let Err(ref error) = result {
            eprintln!("{} sync failed: {error}", config.source.name());
        }
        if once {
            return result;
        }
    }
}

async fn probe(hub: &ApiClient, config: &Config) -> Result<()> {
    let client = hub.get_json(&["v1", "access", "me"]).await?;
    let domains = client["allowed_domains"]
        .as_array()
        .ok_or("Unexpected hub access response")?;
    let granted = |domain: &str| domains.iter().any(|entry| entry.as_str() == Some(domain));
    let has_folders = match &config.source {
        Source::Gdrive { folder_domains, .. } => {
            folder_domains.values().all(|domain| granted(domain))
        }
        _ => true,
    };
    if !granted(&config.domain) || !has_folders || client["write_policy"] != "auto_with_undo" {
        return Err(
            "The hub token requires auto_with_undo and every connector domain grant".into(),
        );
    }
    Ok(())
}

async fn sync(
    hub: &ApiClient,
    config: &Config,
    state: &State,
    state_key: &str,
    local: Option<&LocalFiles>,
) -> Result<()> {
    let cursor = state.cursor(state_key)?;
    let synced = match local {
        Some(local) => local.sync(cursor.as_deref()).await.map_err(Into::into),
        None => match config.source.connector(config.scope()).await {
            Ok(connector) => connector.sync(cursor.as_deref()).await.map_err(Into::into),
            Err(error) => Err(error),
        },
    };
    let synced = match synced {
        Ok(synced) => synced,
        Err(error) => {
            let (state, message) = match error.downcast_ref::<Error>() {
                Some(Error::Http(401) | Error::Reauth) => (
                    "needs_reauth",
                    "Renew authorization or import an approved export.",
                ),
                Some(Error::Http(403)) => (
                    "error",
                    "The provider denied access. Check the granted permissions.",
                ),
                _ => ("error", "Source sync failed. Check the worker log."),
            };
            if let Err(status_error) = status(hub, config, state, Some(message)).await {
                eprintln!("Connector status update failed: {status_error}");
            }
            return Err(error);
        }
    };

    if let Err(error) = ingest(hub, &synced.records).await {
        let _ = status(
            hub,
            config,
            "error",
            Some("The hub could not accept the sync batch."),
        )
        .await;
        return Err(error);
    }
    let warning = (synced.warnings > 0).then(|| {
        format!(
            "{} item(s) or document contents could not be imported.",
            synced.warnings
        )
    });
    // Report status before saving the cursor. Any failed hub write can replay the same source keys.
    status(hub, config, "connected", warning.as_deref()).await?;
    if let Some(cursor) = &synced.next_cursor {
        state.save(state_key, cursor)?;
    }
    println!(
        "{} sync acknowledged {} record(s)",
        config.source.name(),
        synced.records.len()
    );
    Ok(())
}

async fn ingest(hub: &ApiClient, records: &[IngestedRecord]) -> Result<()> {
    // Preflight every record before making a write so a local size error doesn't partially commit.
    let sizes: Vec<usize> = records
        .iter()
        .map(|record| serde_json::to_vec(record).map(|bytes| bytes.len() + 1))
        .collect::<std::result::Result<_, _>>()?;
    if sizes.iter().any(|size| *size + 16 > BATCH_BYTES) {
        return Err("A projected record exceeds the hub batch byte limit".into());
    }
    let mut start = 0;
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
        let result = hub
            .send_json(
                Method::POST,
                &["v1", "ingest"],
                &json!({ "records": &records[start..end] }),
            )
            .await?;
        let acknowledged = result["results"].as_array().is_some_and(|results| {
            results.len() == end - start
                && results.iter().all(|result| {
                    result["source_id"].is_string()
                        && result["node_id"].is_string()
                        && matches!(
                            result["status"].as_str(),
                            Some("created" | "updated" | "unchanged")
                        )
                })
        });
        if !acknowledged {
            return Err("The hub returned an incomplete ingest acknowledgement".into());
        }
        start = end;
    }
    Ok(())
}

async fn status(
    hub: &ApiClient,
    config: &Config,
    state: &str,
    message: Option<&str>,
) -> Result<()> {
    hub.send_json(
        Method::PUT,
        &["v1", "connectors", config.source.name()],
        &json!({
            "domain_id": config.domain, "status": state, "message": message,
        }),
    )
    .await?;
    Ok(())
}
