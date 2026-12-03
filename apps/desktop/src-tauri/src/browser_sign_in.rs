use crate::{
    connection::{Desktop, Hub, Scope},
    local_files::{self, DialogGate},
    transport::{Error, Result, Route},
};
use recallos_connectors::google::GoogleService;
use recallos_pi_browser_bridge::OAuthProvider;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use tauri::{AppHandle, State};
use zeroize::Zeroizing;

#[derive(Deserialize)]
struct DesktopClient {
    installed: ClientConfig,
}

#[derive(Deserialize)]
struct ClientConfig {
    client_id: String,
    client_secret: String,
}

fn google_entry(app: &AppHandle) -> Result<keyring::Entry> {
    keyring::Entry::new(&app.config().identifier, "google-desktop-client-v1")
        .map_err(|_| google_store_error())
}

fn google_store_error() -> Error {
    Error::new(
        "google_client_store",
        "RecallOS could not access the computer’s credential store.",
    )
}

fn read_google_client(data: &[u8]) -> Result<ClientConfig> {
    let client: DesktopClient = serde_json::from_slice(data).map_err(|_| invalid_client())?;
    let client = client.installed;
    if !client.client_id.ends_with(".apps.googleusercontent.com")
        || client.client_id.len() > 500
        || !client
            .client_id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
        || client.client_secret.is_empty()
        || client.client_secret.len() > 500
    {
        return Err(invalid_client());
    }
    Ok(client)
}

#[tauri::command]
pub(crate) async fn google_client_setup(
    app: AppHandle,
    gate: State<'_, DialogGate>,
    configure: Option<bool>,
) -> Result<Option<bool>> {
    let entry = google_entry(&app)?;
    if configure != Some(true) {
        return match entry.get_password() {
            Ok(value) => Ok(Some(
                read_google_client(Zeroizing::new(value).as_bytes()).is_ok(),
            )),
            Err(keyring::Error::NoEntry) => Ok(Some(false)),
            Err(_) => Err(google_store_error()),
        };
    }
    let _dialog = gate.lock().await;
    let Some(path) =
        local_files::pick(&app, false, "Choose the Google Desktop OAuth client JSON").await
    else {
        return Ok(None);
    };
    let path = path.canonicalize().map_err(|_| invalid_client())?;
    let parent = path.parent().ok_or_else(invalid_client)?;
    let name = path.file_name().ok_or_else(invalid_client)?;
    let directory = local_files::directory(parent).map_err(|_| invalid_client())?;
    let file = local_files::regular_file(&directory, std::path::Path::new(name))
        .map_err(|_| invalid_client())?;
    let bytes =
        Zeroizing::new(local_files::bounded_read(&file, 16 * 1024).map_err(|_| invalid_client())?);
    read_google_client(&bytes)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| invalid_client())?;
    entry.set_password(text).map_err(|_| google_store_error())?;
    Ok(Some(true))
}

#[tauri::command]
pub(crate) async fn connect_google(
    app: AppHandle,
    gate: State<'_, DialogGate>,
    desktop: State<'_, Desktop>,
    connector: String,
    domain_id: String,
    reconnect: bool,
) -> Result<Option<bool>> {
    let (service, name) = match connector.as_str() {
        "gdrive" => (GoogleService::Drive, "Google Drive"),
        "gmail" => (GoogleService::Gmail, "Gmail"),
        "gcal" => (GoogleService::Calendar, "Google Calendar"),
        _ => return Err(Error::new("google_source", "Choose a Google connector.")),
    };
    let hub = desktop.hub().await?;
    let scope = hub.probe(&desktop.client).await?;
    scope.require_ingest(&domain_id)?;
    let saved = Zeroizing::new(google_entry(&app)?.get_password().map_err(
        |failure| match failure {
            keyring::Error::NoEntry => invalid_client(),
            _ => google_store_error(),
        },
    )?);
    let client = read_google_client(saved.as_bytes())?;
    let client_id = client.client_id;
    let client_secret = Zeroizing::new(client.client_secret);
    let _dialog = gate.lock().await;
    let message = format!(
        "Google will ask for read access to {name}. If you approve, RecallOS saves the connection on {} and begins syncing to {}.",
        hub.origin, domain_id.escape_debug()
    );
    if !local_files::confirm(&app, &format!("Connect {name} to RecallOS?"), message).await {
        return Ok(None);
    }
    drop(_dialog);
    finish(
        &desktop,
        hub,
        scope,
        BrowserGrant {
            connector,
            domain_id,
            reconnect,
            provider: OAuthProvider::Google(service),
            client_id,
            client_secret,
        },
    )
    .await
}

#[tauri::command]
pub(crate) async fn connect_notion(
    app: AppHandle,
    gate: State<'_, DialogGate>,
    desktop: State<'_, Desktop>,
    domain_id: String,
    reconnect: bool,
    client_id: String,
    client_secret: String,
) -> Result<Option<bool>> {
    let secret = Zeroizing::new(client_secret);
    if uuid::Uuid::parse_str(&client_id).is_err() || secret.is_empty() || secret.len() > 500 {
        return Err(Error::new(
            "notion_client",
            "Enter the client ID and secret from your Notion OAuth integration.",
        ));
    }
    let hub = desktop.hub().await?;
    let scope = hub.probe(&desktop.client).await?;
    scope.require_ingest(&domain_id)?;
    let dialog = gate.lock().await;
    let message = format!(
        "Choose the pages to share in Notion. After you approve, RecallOS saves the connection on {} and begins syncing to {}.",
        hub.origin, domain_id.escape_debug()
    );
    if !local_files::confirm(&app, "Connect Notion to RecallOS?", message).await {
        return Ok(None);
    }
    drop(dialog);
    finish(
        &desktop,
        hub,
        scope,
        BrowserGrant {
            connector: "notion".into(),
            domain_id,
            reconnect,
            provider: OAuthProvider::Notion,
            client_id,
            client_secret: secret,
        },
    )
    .await
}

struct BrowserGrant {
    connector: String,
    domain_id: String,
    reconnect: bool,
    provider: OAuthProvider,
    client_id: String,
    client_secret: Zeroizing<String>,
}

async fn finish(
    desktop: &Desktop,
    hub: Arc<Hub>,
    scope: Scope,
    grant: BrowserGrant,
) -> Result<Option<bool>> {
    let BrowserGrant {
        connector,
        domain_id,
        reconnect,
        provider,
        client_id,
        client_secret,
    } = grant;
    let refresh_token = tokio::select! {
        _ = hub.stopped.cancelled() => return Err(Error::changed()),
        result = provider.consent(&client_id, Some(&client_secret), None, |url| {
            open::that_detached(url.as_str())?;
            Ok(())
        }) => Zeroizing::new(result.map_err(|_| Error::new(
            "provider_sign_in", "Sign-in did not finish. Check the provider’s message in your browser, then try again."
        ))?),
    };
    let current = desktop.hub().await?;
    if !Arc::ptr_eq(&current, &hub) {
        return Err(Error::changed());
    }
    let path = format!("/v1/connectors/{connector}/connection");
    let route = Route::parse("PUT", &path)?;
    hub.request(
        &desktop.client,
        &route,
        Some(json!({
            "client_id": scope.id, "domain_id": domain_id, "reconnect": reconnect,
            "browser_oauth": {
                "client_id": client_id,
                "client_secret": client_secret.as_str(),
                "refresh_token": refresh_token.as_str(),
            },
        })),
    )
    .await?;
    Ok(Some(true))
}

fn invalid_client() -> Error {
    Error::new(
        "google_client",
        "Choose the JSON downloaded for a Google OAuth client of type Desktop app.",
    )
}
