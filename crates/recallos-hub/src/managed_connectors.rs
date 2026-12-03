use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use recallos_core::{Client, ClientInput, Error, IssuedClient, Store, WritePolicy};
use recallos_pi_browser_bridge::{
    generate_key, write_private, Config, Credential, Secrets, Source,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use url::{Host, Url};
use zeroize::Zeroizing;

use crate::{with_client, Authenticated, Hub, HubResult, Incoming, Outcome, Problem};

const PROVIDERS: [&str; 9] = [
    "organato", "canvas", "github", "gdrive", "gmail", "gcal", "outlook", "onenote", "notion",
];

pub(crate) struct ManagedConnectors {
    root: PathBuf,
    hub_url: String,
    runtime: tokio::runtime::Handle,
    configured: Mutex<BTreeMap<String, watch::Sender<Arc<Config>>>>,
}

#[derive(Clone, Serialize)]
pub(crate) struct Connection {
    connector: String,
    device: String,
    domain_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    base_url: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    needs_reconnect: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    browser_signin: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    client_id: String,
    domain_id: String,
    base_url: Option<String>,
    #[serde(default, deserialize_with = "read_optional_credential")]
    credential: Option<Zeroizing<String>>,
    browser_oauth: Option<BrowserOAuth>,
    #[serde(default)]
    reconnect: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BrowserOAuth {
    client_id: String,
    #[serde(deserialize_with = "read_credential")]
    client_secret: Zeroizing<String>,
    #[serde(deserialize_with = "read_credential")]
    refresh_token: Zeroizing<String>,
}

fn read_credential<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Zeroizing<String>, D::Error> {
    String::deserialize(deserializer).map(Zeroizing::new)
}

fn read_optional_credential<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Zeroizing<String>>, D::Error> {
    Option::<String>::deserialize(deserializer).map(|value| value.map(Zeroizing::new))
}

fn valid_secret(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 16 * 1024
        && value.bytes().all(|byte| (33..127).contains(&byte))
}

fn supports_client(connector: &str, id: &str) -> bool {
    match connector {
        "gdrive" | "gmail" | "gcal" => id.ends_with(".apps.googleusercontent.com"),
        "notion" => id.len() == 36 && id.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-'),
        _ => false,
    }
}

pub(crate) async fn connect(
    hub: &Hub,
    auth: &Authenticated,
    request: Incoming,
) -> HubResult<Outcome> {
    let connector = request.id()?;
    if !PROVIDERS.contains(&connector.as_str()) {
        return Err(Error::Invalid("This source uses a file or folder").into());
    }
    let input: Input = request.json(48 * 1024).await?;
    let managed = hub.managed_connectors.clone().ok_or(Error::NotFound(
        "Quick setup is unavailable on this hub. Upgrade the hub or use Advanced setup.",
    ))?;
    with_client(hub, auth, move |store, client| {
        client.require_admin()?;
        client.require_auto_writer()?;
        if client.id != input.client_id || !client.allowed_domains.contains(&input.domain_id) {
            return Err(Error::Forbidden("The pairing or destination domain changed").into());
        }
        match (&input.credential, &input.browser_oauth) {
            (Some(token), None) if valid_secret(token.trim()) => {}
            (None, Some(auth))
                if supports_client(&connector, &auth.client_id)
                    && input.base_url.is_none()
                    && valid_secret(&auth.client_id)
                    && valid_secret(&auth.client_secret)
                    && valid_secret(&auth.refresh_token) => {}
            _ => return Err(Error::Invalid("Supply one supported provider credential").into()),
        }
        let (connection, domains) = managed.save(store, client, connector, input)?;
        Ok(Outcome::json(connection)?.domains(Some(domains)))
    })
    .await
}

impl ManagedConnectors {
    pub(crate) fn open(root: PathBuf, hub_url: String) -> io::Result<Self> {
        private_dir(&root)?;
        let mut managed = Self {
            root: root.canonicalize()?,
            hub_url,
            runtime: tokio::runtime::Handle::current(),
            configured: Mutex::default(),
        };
        for connector in PROVIDERS {
            if managed
                .root
                .join(connector)
                .join("config.json")
                .try_exists()?
            {
                let config = managed.read(connector).map_err(io::Error::other)?;
                if config.source.name() != connector || config.device != device_id(connector) {
                    return Err(io::Error::other("Invalid managed connector config"));
                }
                let approved = match &config.source {
                    Source::Organato { base, .. } => base_url(Some(base), true).is_ok(),
                    Source::Canvas { base, .. } => base_url(Some(base), false).is_ok(),
                    _ => true,
                };
                if !approved {
                    eprintln!("Skipped {connector}: its saved address is outside the hub's approved origins.");
                    continue;
                }
                let worker = managed.start(config);
                managed
                    .configured
                    .get_mut()
                    .map_err(|_| io::Error::other("Managed connectors unavailable"))?
                    .insert(connector.to_owned(), worker);
            }
        }
        Ok(managed)
    }

    pub(crate) fn list(&self, db: &Store, client: &Client) -> HubResult<Vec<Connection>> {
        let configured = self.configured.lock().map_err(|_| Problem::internal())?;
        let mut visible = Vec::new();
        for worker in configured.values() {
            let config = worker.borrow();
            let (_, domains) = worker_route(db, &config)?;
            if domains
                .iter()
                .all(|domain| client.allowed_domains.contains(domain))
            {
                let needs_reconnect = match hub_credential(db, &config) {
                    Ok(_) => false,
                    Err(error) if error.status == axum::http::StatusCode::UNAUTHORIZED => true,
                    Err(error) => return Err(error),
                };
                visible.push(connection(&config, needs_reconnect));
            }
        }
        Ok(visible)
    }

    pub(crate) fn require_worker_client(
        &self,
        db: &Store,
        connector: &str,
        device: &str,
        client: &Client,
    ) -> HubResult<()> {
        let configured = self.configured.lock().map_err(|_| Problem::internal())?;
        if let Some(worker) = configured.get(connector) {
            let config = worker.borrow();
            if config.device == device {
                let matches = match &config.hub_client_id {
                    Some(owner) => owner == &client.id,
                    None => hub_credential(db, &config).is_ok_and(|owner| owner.id == client.id),
                };
                if !matches {
                    return Err(Error::NotFound("Connector worker not found").into());
                }
            }
        }
        Ok(())
    }

    pub(crate) fn rotate(
        &self,
        db: &mut Store,
        admin: &Client,
        id: &str,
    ) -> HubResult<IssuedClient> {
        admin.require_admin()?;
        let configured = self.configured.lock().map_err(|_| Problem::internal())?;
        for worker in configured.values() {
            let config = worker.borrow();
            let (owner, domains) = worker_route(db, &config)?;
            if owner.as_deref() == Some(id)
                || (owner.is_none()
                    && hub_credential(db, &config).is_ok_and(|client| client.id == id))
            {
                require_domains(admin, &domains)?;
                return rotate_credential(db, admin, id, &config);
            }
        }
        Ok(db.rotate_client(admin, id)?)
    }

    fn read(&self, connector: &str) -> recallos_pi_browser_bridge::Result<Config> {
        let mut config = Config::read(&self.root.join(connector).join("config.json"))?;
        config.hub.clone_from(&self.hub_url);
        Ok(config)
    }

    fn save(
        &self,
        db: &mut Store,
        admin: &Client,
        connector: String,
        input: Input,
    ) -> HubResult<(Connection, Vec<String>)> {
        let mut configured = self.configured.lock().map_err(|_| Problem::internal())?;
        if let Some(worker) = configured.get(&connector) {
            let config = worker.borrow().clone();
            return Self::update(db, admin, worker, &config, &input);
        }

        let directory = self.root.join(&connector);
        let token_file = directory.join("provider-token");
        let key_file = directory.join("credential.key");
        let device = device_id(&connector);
        if db.connector_worker_route(&connector, &device)?.is_some() {
            return Err(Error::Conflict("This connector device is already in use").into());
        }
        let source = provider(&connector, input.base_url.as_deref(), token_file.clone())?;
        private_dir(&directory).map_err(storage_error)?;
        if !key_file.try_exists().map_err(storage_error)? {
            generate_key(&key_file).map_err(storage_error)?;
        }
        let mut config = Config {
            hub: self.hub_url.clone(),
            hub_token_file: directory.join("hub-token"),
            hub_client_id: None,
            credential_key_file: Some(key_file),
            domain: input.domain_id.clone(),
            device,
            state_dir: directory,
            interval_seconds: 900,
            source,
        };
        let secrets = open_secrets(&config)?;
        if let Some(auth) = &input.browser_oauth {
            configure_oauth(&mut config, auth, &secrets)?;
        } else if let Some(token) = &input.credential {
            secrets
                .write(&token_file, token.trim().as_bytes())
                .map_err(storage_error)?;
        }
        issue_worker(db, admin, &mut config, &secrets)?;

        let result = connection(&config, false);
        configured.insert(connector, self.start(config));
        Ok((result, vec![input.domain_id]))
    }

    fn update(
        db: &mut Store,
        admin: &Client,
        worker: &watch::Sender<Arc<Config>>,
        config: &Config,
        input: &Input,
    ) -> HubResult<(Connection, Vec<String>)> {
        let (owner, domains) = worker_route(db, config)?;
        require_domains(admin, &domains)?;
        if config.domain != input.domain_id {
            return Err(
                Error::Conflict("The connection's original destination cannot be changed").into(),
            );
        }

        let connector = config.source.name();
        let address = match input.base_url.as_deref() {
            Some(url) if matches!(connector, "organato" | "canvas") => {
                Some(base_url(Some(url), connector == "organato")?)
            }
            Some(_) => {
                return Err(Error::Invalid("This provider supplies its own server address").into())
            }
            None => None,
        };
        let changed_address = address
            .as_deref()
            .filter(|base| Some(*base) != source_address(&config.source));
        let secrets = open_secrets(config)?;
        let hub_token = Zeroizing::new(
            secrets
                .read(&config.hub_token_file)
                .map_err(storage_error)?,
        );
        let (worker_client, hub_token_valid) = match db.authenticate(&hub_token) {
            Ok(client) => (Some(client), true),
            Err(Error::Unauthorized) if input.reconnect => {
                let client = owner.as_deref().map(|id| db.client_by_id(id)).transpose();
                match client {
                    Ok(client) => (client, false),
                    Err(Error::Unauthorized) => (None, false),
                    Err(error) => return Err(error.into()),
                }
            }
            Err(Error::Unauthorized) => return Err(Error::Conflict(
                "The connector's hub credential is no longer valid. Refresh Connectors and choose Reconnect."
            ).into()),
            Err(error) => return Err(error.into()),
        };
        if let Some(client) = &worker_client {
            if owner.as_ref().is_some_and(|id| id != &client.id) {
                return Err(Error::Conflict("The connector worker identity changed").into());
            }
            client.require_auto_writer()?;
            require_domains(client, &domains)?;
        }

        if let Some(auth) = &input.browser_oauth {
            let mut updated = config.clone();
            configure_oauth(&mut updated, auth, &secrets)?;
            match worker_client {
                None => issue_worker(db, admin, &mut updated, &secrets)?,
                Some(client) => {
                    if !hub_token_valid {
                        rotate_credential(db, admin, &client.id, config)?;
                    }
                    persist_config(&updated)?;
                }
            }
            let result = connection(&updated, false);
            let paths = updated.credential_paths();
            let retired = config
                .credential_paths()
                .into_iter()
                .skip(1)
                .filter(|path| !paths.contains(path))
                .collect::<Vec<_>>();
            worker.send_replace(Arc::new(updated));
            for old in retired {
                let _ = fs::remove_file(old);
            }
            return Ok((result, domains));
        }

        let credential_paths = config.credential_paths();
        let [_, token_file] = credential_paths.as_slice() else {
            return Err(Error::Invalid("Use browser sign-in to update this connection").into());
        };
        let current_token = Zeroizing::new(secrets.read(token_file).map_err(storage_error)?);
        let token = input
            .credential
            .as_ref()
            .ok_or_else(Problem::internal)?
            .trim();
        if hub_token_valid && changed_address.is_none() && token == current_token.as_str() {
            return Ok((connection(config, false), domains));
        }

        let mut updated = config.clone();
        if let Some(address) = changed_address {
            // Switch the address and its credential together via the atomic config update.
            // A run already using the old config can only read that address's credential.
            let new_file = config.state_dir.join(format!(
                "provider-token-{:x}",
                Sha256::digest(address.as_bytes())
            ));
            secrets
                .write(&new_file, token.as_bytes())
                .map_err(storage_error)?;
            updated.source = provider(connector, Some(address), new_file)?;
        } else if token != current_token.as_str() {
            secrets
                .write(token_file, token.as_bytes())
                .map_err(storage_error)?;
        }

        match worker_client {
            None => issue_worker(db, admin, &mut updated, &secrets)?,
            Some(client) => {
                if !hub_token_valid {
                    rotate_credential(db, admin, &client.id, config)?;
                }
                if changed_address.is_some() {
                    persist_config(&updated)?;
                }
            }
        }
        let result = connection(&updated, false);
        worker.send_replace(Arc::new(updated));
        if changed_address.is_some() {
            let _ = fs::remove_file(token_file);
        }
        Ok((result, domains))
    }

    fn start(&self, config: Config) -> watch::Sender<Arc<Config>> {
        let (sender, receiver) = watch::channel(Arc::new(config));
        let connector = sender.borrow().source.name().to_owned();
        self.runtime.spawn(async move {
            if recallos_pi_browser_bridge::run_managed(receiver).await.is_err() {
                eprintln!("RecallOS could not start the {connector} connector. Check its hub credential and state directory.");
            }
        });
        sender
    }
}

fn open_secrets(config: &Config) -> HubResult<Secrets> {
    let key = config
        .credential_key_file
        .as_deref()
        .ok_or_else(Problem::internal)?;
    Secrets::open(Some(key)).map_err(storage_error)
}

fn configure_oauth(config: &mut Config, auth: &BrowserOAuth, secrets: &Secrets) -> HubResult<()> {
    let mut digest = Sha256::new();
    for part in [
        auth.client_id.as_str(),
        auth.client_secret.as_str(),
        auth.refresh_token.as_str(),
    ] {
        digest.update(part);
        digest.update([0]);
    }
    let version = format!("{:x}", digest.finalize());
    let client_secret_file = config.state_dir.join(format!("oauth-client-{version}"));
    let refresh_token_file = config.state_dir.join(format!("oauth-refresh-{version}"));
    let credential = Credential::OAuth {
        client_id: auth.client_id.clone(),
        client_secret_file: Some(client_secret_file.clone()),
        tenant: None,
        refresh_token_file: refresh_token_file.clone(),
    };
    let existing = match &mut config.source {
        Source::Gdrive { credential, .. }
        | Source::Gmail { credential }
        | Source::Gcal { credential }
        | Source::Notion { credential } => credential,
        _ => return Err(Problem::internal()),
    };
    // A replay for the current grant must preserve a refresh token rotated by the worker.
    if matches!(existing, Credential::OAuth { refresh_token_file: current, .. } if *current == refresh_token_file)
    {
        return Ok(());
    }
    secrets
        .write(&client_secret_file, auth.client_secret.as_bytes())
        .map_err(storage_error)?;
    secrets
        .write(&refresh_token_file, auth.refresh_token.as_bytes())
        .map_err(storage_error)?;
    *existing = credential;
    Ok(())
}

fn hub_credential(db: &Store, config: &Config) -> HubResult<Client> {
    let secrets = open_secrets(config)?;
    let token = Zeroizing::new(
        secrets
            .read(&config.hub_token_file)
            .map_err(storage_error)?,
    );
    Ok(db.authenticate(&token)?)
}

fn worker_route(db: &Store, config: &Config) -> HubResult<(Option<String>, Vec<String>)> {
    let (owner, mut domains) = db
        .connector_worker_route(config.source.name(), &config.device)?
        .map_or((None, vec![]), |(owner, domains)| (Some(owner), domains));
    if let Some(expected) = &config.hub_client_id {
        if owner.as_ref().is_some_and(|owner| owner != expected) {
            return Err(Error::Conflict("The connector worker identity changed").into());
        }
    }
    if !domains.contains(&config.domain) {
        domains.push(config.domain.clone());
    }
    Ok((config.hub_client_id.clone().or(owner), domains))
}

fn require_domains(client: &Client, domains: &[String]) -> HubResult<()> {
    if !domains
        .iter()
        .all(|domain| client.allowed_domains.contains(domain))
    {
        return Err(Error::Forbidden("Connection routing is outside your domain grants").into());
    }
    Ok(())
}

fn issue_worker(
    db: &mut Store,
    admin: &Client,
    config: &mut Config,
    secrets: &Secrets,
) -> HubResult<()> {
    let issued = db.create_client(
        admin,
        ClientInput {
            name: format!("Connector · {}", config.source.name()),
            allowed_domains: vec![config.domain.clone()],
            write_policy: WritePolicy::AutoWithUndo,
        },
    )?;
    config.hub_client_id = Some(issued.client.id.clone());
    let token = Zeroizing::new(issued.token);
    let persist = secrets
        .write(&config.hub_token_file, token.as_bytes())
        .map_err(storage_error)
        .and_then(|()| persist_config(config));
    if let Err(error) = persist {
        let _ = db.delete_client(admin, &issued.client.id);
        return Err(error);
    }
    Ok(())
}

fn rotate_credential(
    db: &mut Store,
    admin: &Client,
    id: &str,
    config: &Config,
) -> HubResult<IssuedClient> {
    let secrets = open_secrets(config)?;
    let previous = Zeroizing::new(
        secrets
            .read(&config.hub_token_file)
            .map_err(storage_error)?,
    );
    let mut writing = false;
    let result = db.rotate_client_with(admin, id, |replacement| {
        writing = true;
        secrets
            .write(&config.hub_token_file, replacement.as_bytes())
            .map_err(storage_error)
    });
    if writing && result.is_err() {
        let _ = secrets.write(&config.hub_token_file, previous.as_bytes());
    }
    result
}

fn persist_config(config: &Config) -> HubResult<()> {
    let json = serde_json::to_vec(config)?;
    write_private(&config.state_dir.join("config.json"), &json).map_err(storage_error)
}

fn source_address(source: &Source) -> Option<&str> {
    match source {
        Source::Organato { base, .. } | Source::Canvas { base, .. } => Some(base),
        _ => None,
    }
}

fn connection(config: &Config, needs_reconnect: bool) -> Connection {
    Connection {
        connector: config.source.name().to_owned(),
        device: config.device.clone(),
        domain_id: config.domain.clone(),
        base_url: source_address(&config.source).map(str::to_owned),
        needs_reconnect,
        browser_signin: matches!(
            &config.source,
            Source::Gdrive {
                credential: Credential::OAuth { .. },
                ..
            } | Source::Gmail {
                credential: Credential::OAuth { .. }
            } | Source::Gcal {
                credential: Credential::OAuth { .. }
            } | Source::Notion {
                credential: Credential::OAuth { .. }
            }
        ),
    }
}

fn device_id(connector: &str) -> String {
    format!("hub-{connector}")
}

fn provider(connector: &str, url: Option<&str>, token_file: PathBuf) -> HubResult<Source> {
    if url.is_some() && !matches!(connector, "organato" | "canvas") {
        return Err(Error::Invalid("This provider supplies its own server address").into());
    }
    let token = || Credential::AccessToken {
        token_file: token_file.clone(),
    };
    Ok(match connector {
        "organato" => Source::Organato {
            base: base_url(url, true)?,
            token_file,
        },
        "canvas" => Source::Canvas {
            base: base_url(url, false)?,
            token_file,
        },
        "github" => Source::Github {
            token_file: Some(token_file),
            repositories: None,
        },
        "gdrive" => Source::Gdrive {
            credential: token(),
            folder_domains: BTreeMap::new(),
        },
        "gmail" => Source::Gmail {
            credential: token(),
        },
        "gcal" => Source::Gcal {
            credential: token(),
        },
        "notion" => Source::Notion {
            credential: token(),
        },
        "outlook" => Source::OutlookGraph {
            credential: token(),
        },
        "onenote" => Source::OnenoteGraph {
            credential: token(),
        },
        _ => return Err(Error::Invalid("Unknown API connector").into()),
    })
}

fn base_url(input: Option<&str>, organato: bool) -> HubResult<String> {
    let invalid = || {
        Error::Invalid(
            "Enter the provider's HTTPS address without a query, fragment, or login details",
        )
    };
    let mut url = Url::parse(input.unwrap_or("").trim()).map_err(|_| invalid())?;
    let loopback = match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        Some(Host::Domain(name)) => name == "localhost",
        None => return Err(invalid().into()),
    };
    if !(url.scheme() == "https" || (url.scheme() == "http" && loopback))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid().into());
    }
    let setting = if organato {
        "RECALLOS_ORGANATO_ORIGINS"
    } else {
        "RECALLOS_CANVAS_ORIGINS"
    };
    if !approved_origin(&url, organato, &std::env::var(setting).unwrap_or_default()) {
        return Err(Error::Forbidden(
            "This provider address has not been approved by the hub operator",
        )
        .into());
    }
    match (organato, url.path().trim_end_matches('/')) {
        (true, "" | "/api/v1") => url.set_path("/api/v1"),
        (false, "" | "/api/v1") => url.set_path("/"),
        _ => return Err(Error::Invalid("Use the provider's server address").into()),
    }
    Ok(url.to_string())
}

fn approved_origin(url: &Url, organato: bool, extra: &str) -> bool {
    let origin = url.origin().ascii_serialization();
    if extra.split(',').any(|allowed| allowed.trim() == origin) {
        return true;
    }
    if url.scheme() != "https" || url.port().is_some() {
        return false;
    }
    let host = url.host_str().unwrap_or_default();
    if organato {
        matches!(host, "organato.etphli.workers.dev" | "organato.vercel.app")
    } else {
        host.ends_with(".instructure.com")
    }
}

#[cfg(test)]
mod origin_tests {
    use super::*;
    #[test]
    fn managed_connections_use_provider_specific_trusted_origins() {
        let ok =
            |s: &str, organato, extra| approved_origin(&Url::parse(s).unwrap(), organato, extra);
        assert!(ok("https://school.instructure.com", false, ""));
        assert!(ok("https://organato.etphli.workers.dev", true, ""));
        assert!(!ok(
            "https://school.instructure.com.attacker.invalid",
            false,
            ""
        ));
        assert!(!ok("https://school.instructure.com:9000", false, ""));
        assert!(!ok("https://school.instructure.com", true, ""));
        assert!(!ok("http://127.0.0.1:1234", true, ""));
        assert!(ok("http://127.0.0.1:1234", true, "http://127.0.0.1:1234"));
        assert!(!ok("http://127.0.0.1:1255", true, "http://127.0.0.1:1234"));
    }
}

fn private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(path) {
        Ok(()) => Ok(()),
        Err(error)
            if error.kind() == io::ErrorKind::AlreadyExists
                && fs::symlink_metadata(path)?.is_dir() =>
        {
            Ok(())
        }
        Err(error) => Err(error),
    }
}

fn storage_error(_: impl std::fmt::Display) -> Problem {
    Problem::internal()
}
