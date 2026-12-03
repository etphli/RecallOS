use crate::{
    connection::{Desktop, Hub},
    local_files::{self, DialogGate},
    transport::{self, Error, Result, Route},
};
use recallos_connectors::{
    imports::{self, ImportFormat},
    provider_exports::{import_bytes, ProviderPreset, MAX_EXPORT_BYTES},
    Error as ConnectorError, IngestedRecord, Scope,
};
use reqwest::{Client, Method};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{io, ops::Range, path::Path, sync::Arc, time::Duration};
use tauri::{AppHandle, State};
use tokio::sync::Mutex;
use uuid::Uuid;

const BATCH_BYTES: usize = 4 * 1024 * 1024;
const BATCH_RECORDS: usize = 100;
const ENVELOPE_BYTES: usize = b"{\"records\":[]}".len();

#[derive(Default)]
pub(crate) struct ImportGate(Mutex<()>);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImportRequest {
    provider: String,
    domain_id: String,
    client_id: String,
    hub_url: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct ImportSummary {
    confirmed: usize,
}

#[tauri::command]
pub(crate) async fn import_provider_export(
    app: AppHandle,
    gate: State<'_, DialogGate>,
    imports: State<'_, ImportGate>,
    desktop: State<'_, Desktop>,
    request: ImportRequest,
) -> Result<Option<ImportSummary>> {
    let _import = imports
        .0
        .try_lock()
        .map_err(|_| Error::new("import_busy", "A file import is already in progress."))?;
    let hub = desktop.hub().await?;
    if transport::hub_origin(&request.hub_url)? != hub.origin {
        return Err(Error::changed());
    }
    let preset = ExportPreset::find(&request.provider)?;

    let dialog = gate.lock().await;
    request.check_access(&desktop.client, &hub).await?;
    let Some(path) = local_files::pick(&app, false, "Choose an export file").await else {
        return Ok(None);
    };
    require_current(&desktop, &hub).await?;
    let scope = request.import_scope(desktop.device_id()?);
    let prepared =
        tauri::async_runtime::spawn_blocking(move || PreparedImport::read(preset, &path, &scope))
            .await
            .map_err(|_| {
                Error::new(
                    "invalid_export",
                    "Could not prepare this export for import.",
                )
            })??;

    let Some(confirmed) = prepared
        .confirm(&desktop.client, &hub, &request, |message| {
            local_files::confirm(&app, "Import this export?", message)
        })
        .await?
    else {
        return Ok(None);
    };
    drop(dialog);
    require_current(&desktop, &hub).await?;
    confirmed.upload().await.map(Some)
}

async fn require_current(desktop: &Desktop, hub: &Arc<Hub>) -> Result<()> {
    if let Ok(current) = desktop.hub().await {
        if Arc::ptr_eq(&current, hub) && !hub.stopped.is_cancelled() {
            return Ok(());
        }
    }
    Err(Error::changed())
}

impl ImportRequest {
    async fn check_access(&self, client: &Client, hub: &Hub) -> Result<()> {
        let scope = hub.probe(client).await.map_err(private_hub_error)?;
        if scope.id != self.client_id {
            return Err(Error::changed());
        }
        scope.require_ingest(&self.domain_id)
    }

    async fn domain_name(&self, client: &Client, hub: &Hub) -> Result<String> {
        self.check_access(client, hub).await?;
        let route = Route::parse("GET", "/v1/domains")?;
        let response = hub
            .request(client, &route, None)
            .await
            .map_err(private_hub_error)?;
        if response.offline {
            return Err(Error::offline());
        }
        response.data["domains"]
            .as_array()
            .and_then(|domains| domains.iter().find(|domain| domain["id"] == self.domain_id))
            .and_then(|domain| domain["display_name"].as_str())
            .map(str::to_owned)
            .ok_or_else(|| Error::new("forbidden", "The destination domain is unavailable."))
    }

    fn import_scope(&self, device_id: Uuid) -> Scope {
        let mut hash = Sha256::new();
        hash.update(device_id.as_bytes());
        hash.update(self.client_id.as_bytes());
        Scope {
            domain: self.domain_id.clone(),
            device: format!("desktop-export-{hash:x}", hash = hash.finalize()),
        }
    }
}

struct PreparedImport {
    provider_name: &'static str,
    name: String,
    records: Vec<IngestedRecord>,
    batches: Vec<Range<usize>>,
    warnings: usize,
}

enum ExportPreset {
    Catalog(&'static ProviderPreset),
    BuiltIn(ImportFormat, &'static str),
}

impl ExportPreset {
    fn find(id: &str) -> Result<Self> {
        Ok(match id {
            "outlook" => Self::BuiltIn(ImportFormat::Outlook, "Outlook"),
            "onenote" => Self::BuiltIn(ImportFormat::OneNote, "OneNote"),
            "claude" => Self::BuiltIn(ImportFormat::Claude, "Claude"),
            "breezer" => Self::BuiltIn(ImportFormat::Breezer, "Breezer"),
            "canva" => Self::BuiltIn(ImportFormat::Canva, "Canva"),
            _ => Self::Catalog(ProviderPreset::find(id).map_err(|_| {
                Error::new("invalid_export", "Choose a supported file export preset.")
            })?),
        })
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Catalog(preset) => preset.name,
            Self::BuiltIn(_, name) => name,
        }
    }
}

impl PreparedImport {
    fn read(preset: ExportPreset, path: &Path, scope: &Scope) -> Result<Self> {
        let name = path.file_name().ok_or_else(file_error)?;
        if matches!(&preset, ExportPreset::Catalog(preset) if !preset.accepts(path)) {
            return Err(Error::new(
                "invalid_export",
                &format!("Choose a supported {} export file.", preset.name()),
            ));
        }
        let parent = path
            .parent()
            .ok_or_else(file_error)?
            .canonicalize()
            .map_err(|_| file_error())?;
        let directory = local_files::directory(&parent).map_err(|_| file_error())?;
        let file =
            local_files::regular_file(&directory, Path::new(name)).map_err(|_| file_error())?;
        let bytes = local_files::bounded_read(&file, MAX_EXPORT_BYTES).map_err(|error| {
            if error.kind() == io::ErrorKind::InvalidData {
                Error::new("export_limit", "Choose an export file of 8 MiB or less.")
            } else {
                file_error()
            }
        })?;

        // Replacing a file at the same path updates its records. Another file, domain,
        // or desktop client gets a separate identity even if a provider reuses its IDs.
        let mut hash = Sha256::new();
        hash.update(parent.join(name).as_os_str().as_encoded_bytes());
        hash.update([0]);
        hash.update(scope.domain.as_bytes());
        let name = name.to_string_lossy();
        let key = format!("{:x}/{name}", hash.finalize());
        let parsed = match preset {
            ExportPreset::Catalog(preset) => import_bytes(preset.id, &key, &bytes, scope),
            ExportPreset::BuiltIn(format, _) => {
                imports::import_bytes(format, path, Some(&key), scope, &bytes)
            }
        }
        .map_err(parse_error)?;
        if parsed.records.is_empty() {
            return Err(Error::new(
                "empty_export",
                "This file has no importable records for the selected preset.",
            ));
        }

        Ok(Self {
            provider_name: preset.name(),
            name: name.into_owned(),
            batches: plan_batches(&parsed.records)?,
            records: parsed.records,
            warnings: parsed.warnings,
        })
    }

    async fn confirm<'a>(
        self,
        client: &'a Client,
        hub: &'a Hub,
        request: &'a ImportRequest,
        show: impl AsyncFnOnce(String) -> bool,
    ) -> Result<Option<ConfirmedImport<'a>>> {
        let domain_name = request.domain_name(client, hub).await?;
        let count = self.records.len();
        let records = if count == 1 { "record" } else { "records" };
        let mut message = format!(
            "Send {count} {records} from \"{}\" ({}) to \"{}\" ({}) on {}?",
            dialog_text(&self.name),
            self.provider_name,
            dialog_text(&domain_name),
            dialog_text(&request.domain_id),
            hub.origin,
        );
        if self.warnings > 0 {
            message.push_str("\n\nSome entries in this file could not be read.");
        }
        Ok(show(message).await.then_some(ConfirmedImport {
            prepared: self,
            client,
            hub,
            request,
        }))
    }
}

struct ConfirmedImport<'a> {
    prepared: PreparedImport,
    client: &'a Client,
    hub: &'a Hub,
    request: &'a ImportRequest,
}

impl ConfirmedImport<'_> {
    async fn upload(self) -> Result<ImportSummary> {
        let total = self.prepared.records.len();
        let mut confirmed = 0;
        for batch in self.prepared.batches {
            let records = &self.prepared.records[batch];
            upload_batch(self.client, self.hub, self.request, records)
                .await
                .map_err(|error| upload_error(error, confirmed, total))?;
            confirmed += records.len();
        }
        Ok(ImportSummary { confirmed })
    }
}

fn plan_batches(records: &[IngestedRecord]) -> Result<Vec<Range<usize>>> {
    let mut batches = Vec::new();
    let mut start = 0;
    let mut bytes = ENVELOPE_BYTES;
    for (index, record) in records.iter().enumerate() {
        // Reserve one byte per item for the separator.
        let size = serde_json::to_vec(record).map_err(|_| file_error())?.len() + 1;
        if ENVELOPE_BYTES + size > BATCH_BYTES {
            return Err(Error::new(
                "export_limit",
                "A record is too large to upload. Export it with fewer fields or less text.",
            ));
        }
        if bytes + size > BATCH_BYTES || index - start == BATCH_RECORDS {
            batches.push(start..index);
            start = index;
            bytes = ENVELOPE_BYTES;
        }
        bytes += size;
    }
    if start < records.len() {
        batches.push(start..records.len());
    }
    Ok(batches)
}

async fn upload_batch(
    client: &Client,
    hub: &Hub,
    request: &ImportRequest,
    records: &[IngestedRecord],
) -> Result<()> {
    let result = match send_batch(client, hub, request, records).await {
        Err(error)
            if error.is_offline()
                || matches!(error.code.as_str(), "hub_transport" | "invalid_response") =>
        {
            hub.stopped
                .run_until_cancelled(tokio::time::sleep(Duration::from_millis(300)))
                .await
                .ok_or_else(Error::changed)?;
            // The same source identities make this safe even if the first POST committed.
            send_batch(client, hub, request, records).await
        }
        result => result,
    };
    if let Err(error) = &result {
        hub.observe_auth_denial(error).await;
    }
    result.map_err(private_hub_error)
}

async fn send_batch(
    client: &Client,
    hub: &Hub,
    request: &ImportRequest,
    records: &[IngestedRecord],
) -> Result<()> {
    request.check_access(client, hub).await?;
    let value = hub
        .stopped
        .run_until_cancelled(transport::request(
            client,
            &hub.origin,
            &hub.authorization,
            Method::POST,
            "/v1/ingest",
            Some(json!({ "records": records })),
        ))
        .await
        .ok_or_else(Error::changed)??;
    let acknowledged = value["results"].as_array().is_some_and(|results| {
        results.len() == records.len()
            && results.iter().all(|result| {
                result["source_id"].is_string()
                    && result["node_id"].is_string()
                    && matches!(
                        result["status"].as_str(),
                        Some("created" | "updated" | "unchanged")
                    )
            })
    });
    if acknowledged {
        Ok(())
    } else {
        Err(Error::new(
            "invalid_response",
            "The hub did not confirm this batch.",
        ))
    }
}

fn dialog_text(value: &str) -> String {
    value
        .chars()
        .take(160)
        .collect::<String>()
        .escape_debug()
        .to_string()
}

fn file_error() -> Error {
    Error::new(
        "export_file",
        "Could not read the selected file. Choose a regular file on this device.",
    )
}

fn parse_error(error: ConnectorError) -> Error {
    match error {
        ConnectorError::AmbiguousDelimiter => Error::new("ambiguous_delimiter", &error.to_string()),
        ConnectorError::Ocr(guidance) => Error::new("ocr_unavailable", guidance),
        ConnectorError::Limit => Error::new(
            "export_limit",
            "This export has too much data. Split it into smaller files.",
        ),
        _ => Error::new(
            "invalid_export",
            "Could not read this export. Check that the file matches the selected preset.",
        ),
    }
}

fn private_hub_error(error: Error) -> Error {
    if error.is_auth_denial() || error.code == "forbidden" {
        Error::new(
            "forbidden",
            "The hub credential cannot ingest into this domain.",
        )
    } else if error.is_offline() {
        Error::offline()
    } else if error.code == "connection_changed" {
        Error::changed()
    } else {
        Error::new("export_hub", "The hub could not confirm the import.")
    }
}

fn upload_error(mut error: Error, confirmed: usize, total: usize) -> Error {
    if error.code == "connection_changed" || error.code == "forbidden" {
        error.message = format!(
            "{} The hub confirmed {confirmed} of {total} records.",
            error.message
        );
    } else {
        error.message = format!(
            "{} The hub confirmed {confirmed} of {total} records. To retry, choose the same file and domain.",
            error.message,
        );
    }
    error
}

#[cfg(test)]
mod tests;
