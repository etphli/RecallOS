use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    sync::Mutex,
};

use recallos_core::{Client, ClientInput, Error, Store, WritePolicy};
use recallos_pi_browser_bridge::{
    generate_key, write_private, Config, Credential, Secrets, Source,
};
use serde::{Deserialize, Serialize};
use url::{Host, Url};
use zeroize::Zeroizing;

use crate::{with_client, Authenticated, Hub, HubResult, Incoming, Outcome, Problem};

const PROVIDERS: [&str; 8] = [
    "organato", "canvas", "github", "gdrive", "gmail", "gcal", "outlook", "onenote",
];

pub(crate) struct ManagedConnectors {
    root: PathBuf,
    hub_url: String,
    runtime: tokio::runtime::Handle,
    configured: Mutex<BTreeMap<String, Connection>>,
}

#[derive(Clone, Serialize)]
pub(crate) struct Connection {
    connector: String,
    device: String,
    domain_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    client_id: String,
    domain_id: String,
    base_url: Option<String>,
    credential: String,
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
    let Input {
        client_id,
        domain_id,
        base_url,
        credential,
    } = request.json(24 * 1024).await?;
    let credential = Zeroizing::new(credential);
    let managed = hub.managed_connectors.clone().ok_or(Error::NotFound(
        "Quick setup is unavailable on this hub. Upgrade the hub or use Advanced setup.",
    ))?;
    with_client(hub, auth, move |store, client| {
        client.require_admin()?;
        client.require_auto_writer()?;
        if client.id != client_id || !client.allowed_domains.contains(&domain_id) {
            return Err(Error::Forbidden("The pairing or destination domain changed").into());
        }
        let token = credential.trim();
        if token.is_empty()
            || token.len() > 16 * 1024
            || token.bytes().any(|byte| !(33..127).contains(&byte))
        {
            return Err(Error::Invalid("Paste a valid API key or access token").into());
        }
        let connection = managed.save(store, client, connector, domain_id, base_url, token)?;
        let domains = vec![connection.domain_id.clone()];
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
                managed
                    .configured
                    .get_mut()
                    .map_err(|_| io::Error::other("Managed connectors unavailable"))?
                    .insert(connector.to_owned(), connection(&config));
                managed.start(config);
            }
        }
        Ok(managed)
    }

    pub(crate) fn list(&self, client: &Client) -> Vec<Connection> {
        let Ok(configured) = self.configured.lock() else {
            return Vec::new();
        };
        configured
            .values()
            .filter(|entry| client.allowed_domains.contains(&entry.domain_id))
            .cloned()
            .collect()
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
        domain: String,
        url: Option<String>,
        token: &str,
    ) -> HubResult<Connection> {
        let mut configured = self.configured.lock().map_err(|_| Problem::internal())?;
        let directory = self.root.join(&connector);
        let token_file = directory.join("provider-token");
        let key_file = directory.join("credential.key");
        let hub_token_file = directory.join("hub-token");
        let config_path = directory.join("config.json");

        if let Some(existing) = configured.get(&connector) {
            if existing.domain_id != domain || url.is_some() {
                return Err(Error::Conflict(
                    "Only the credential can be changed on an existing connection",
                )
                .into());
            }
            let secrets = Secrets::open(Some(&key_file)).map_err(storage_error)?;
            let worker_token =
                Zeroizing::new(secrets.read(&hub_token_file).map_err(storage_error)?);
            let worker = db.authenticate(&worker_token).map_err(|_| {
                Error::Forbidden("The connector's hub credential was revoked or rotated")
            })?;
            worker.require_auto_writer()?;
            if !worker.allowed_domains.contains(&domain) {
                return Err(Error::Forbidden("The worker lost access to this domain").into());
            }
            secrets
                .write(&token_file, token.as_bytes())
                .map_err(storage_error)?;
            // If a run is already queued or running, the next run reads the replacement.
            let _ = db.control_connector(admin, &connector, &existing.device, None);
            return Ok(existing.clone());
        }

        let source = provider(&connector, url.as_deref(), token_file.clone())?;
        private_dir(&directory).map_err(storage_error)?;
        if !key_file.try_exists().map_err(storage_error)? {
            generate_key(&key_file).map_err(storage_error)?;
        }
        let secrets = Secrets::open(Some(&key_file)).map_err(storage_error)?;
        let config = Config {
            hub: self.hub_url.clone(),
            hub_token_file,
            credential_key_file: Some(key_file),
            domain: domain.clone(),
            device: device_id(&connector),
            state_dir: directory,
            interval_seconds: 900,
            source,
        };
        let config_json = serde_json::to_vec(&config).map_err(storage_error)?;
        let issued = db.create_client(
            admin,
            ClientInput {
                name: format!("Connector · {connector}"),
                allowed_domains: vec![domain],
                write_policy: WritePolicy::AutoWithUndo,
            },
        )?;
        let hub_token = Zeroizing::new(issued.token);
        let persist = secrets
            .write(&token_file, token.as_bytes())
            .and_then(|()| secrets.write(&config.hub_token_file, hub_token.as_bytes()))
            .and_then(|()| write_private(&config_path, &config_json));
        if let Err(error) = persist {
            let _ = db.delete_client(admin, &issued.client.id);
            return Err(storage_error(error));
        }

        let result = connection(&config);
        configured.insert(connector, result.clone());
        self.start(config);
        Ok(result)
    }

    fn start(&self, config: Config) {
        self.runtime.spawn(async move {
            if recallos_pi_browser_bridge::run(&config, false).await.is_err() {
                eprintln!("RecallOS could not start the {} connector. Check its hub credential and state directory.", config.source.name());
            }
        });
    }
}

fn connection(config: &Config) -> Connection {
    Connection {
        connector: config.source.name().to_owned(),
        device: config.device.clone(),
        domain_id: config.domain.clone(),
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
