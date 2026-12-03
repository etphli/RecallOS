use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::Read,
    path::{Path, PathBuf},
};

use recallos_connectors::{
    ConnectorSync, MAX_FILE_BYTES, Scope,
    canvas::Canvas,
    files::LocalFiles,
    github::GitHub,
    google::{Google, GoogleService},
    imports::{ExportImport, ImportFormat},
    microsoft::{GraphService, MicrosoftGraph},
    notion::Notion,
    organato::Organato,
    provider_exports::{ProviderExport, ProviderPreset},
};
use serde::{Deserialize, Serialize};

use crate::{
    Result,
    oauth::OAuthProvider,
    secrets::{Secrets, write_private},
};

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub hub: String,
    pub hub_token_file: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub_client_id: Option<String>,
    pub credential_key_file: Option<PathBuf>,
    pub domain: String,
    pub device: String,
    pub state_dir: PathBuf,
    #[serde(default = "poll_interval")]
    pub interval_seconds: u64,
    pub source: Source,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Source {
    Organato {
        base: String,
        token_file: PathBuf,
    },
    Canvas {
        base: String,
        token_file: PathBuf,
    },
    Github {
        token_file: Option<PathBuf>,
        #[serde(
            default,
            deserialize_with = "explicit_repositories",
            skip_serializing_if = "Option::is_none"
        )]
        repositories: Option<Vec<String>>,
    },
    Gdrive {
        credential: Credential,
        #[serde(default)]
        folder_domains: BTreeMap<String, String>,
    },
    Gmail {
        credential: Credential,
    },
    Gcal {
        credential: Credential,
    },
    Notion {
        credential: Credential,
    },
    OutlookGraph {
        credential: Credential,
    },
    OnenoteGraph {
        credential: Credential,
    },
    OutlookExport {
        path: PathBuf,
        import_id: Option<String>,
    },
    OnenoteExport {
        path: PathBuf,
        import_id: Option<String>,
    },
    CanvaExport {
        path: PathBuf,
        import_id: Option<String>,
    },
    Claude {
        path: PathBuf,
        import_id: Option<String>,
    },
    Breezer {
        path: PathBuf,
    },
    ProviderExport {
        provider: String,
        path: PathBuf,
    },
    LocalFs {
        root: PathBuf,
        root_id: String,
        #[serde(default = "file_limit")]
        max_file_bytes: usize,
    },
}

fn explicit_repositories<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<Vec<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Vec::deserialize(deserializer).map(Some)
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Credential {
    AccessToken {
        token_file: PathBuf,
    },
    OAuth {
        client_id: String,
        #[serde(default)]
        client_secret_file: Option<PathBuf>,
        #[serde(default)]
        tenant: Option<String>,
        refresh_token_file: PathBuf,
    },
}

impl Config {
    pub fn read(path: &Path) -> Result<Self> {
        let raw = read_small(path)?;
        let config: Self = serde_json::from_str(&raw).map_err(|_| "Invalid worker config JSON")?;
        for id in [&config.domain, &config.device] {
            if id.is_empty()
                || id.len() > 100
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            {
                return Err("Domain and device must be stable IDs using letters, digits, hyphens or underscores".into());
            }
        }
        if config.interval_seconds < 30 {
            return Err("The polling interval must be at least 30 seconds".into());
        }
        if let Source::ProviderExport { provider, path } = &config.source {
            ProviderPreset::find(provider)?;
            if path.file_name().is_none() {
                return Err("Select a provider export file or notes folder".into());
            }
        }
        if let Some(key) = &config.credential_key_file
            && config.credential_paths().contains(&key.as_path())
        {
            return Err("Use a separate file for the credential master key".into());
        }
        Ok(config)
    }

    pub fn credential_paths(&self) -> Vec<&Path> {
        let mut paths = vec![self.hub_token_file.as_path()];
        match &self.source {
            Source::Organato { token_file, .. }
            | Source::Canvas { token_file, .. }
            | Source::Github {
                token_file: Some(token_file),
                ..
            } => paths.push(token_file),
            source => match source.oauth() {
                Some((_, Credential::AccessToken { token_file })) => paths.push(token_file),
                Some((
                    _,
                    Credential::OAuth {
                        client_secret_file,
                        refresh_token_file,
                        ..
                    },
                )) => {
                    paths.extend(client_secret_file.as_deref());
                    paths.push(refresh_token_file);
                }
                None => {}
            },
        }
        paths
    }

    pub fn scope(&self, domain: String) -> Scope {
        Scope {
            domain,
            device: self.device.clone(),
        }
    }
}

impl Source {
    pub fn name(&self) -> &str {
        match self {
            Self::Organato { .. } => "organato",
            Self::Canvas { .. } => "canvas",
            Self::Github { .. } => "github",
            Self::Gdrive { .. } => "gdrive",
            Self::Gmail { .. } => "gmail",
            Self::Gcal { .. } => "gcal",
            Self::Notion { .. } => "notion",
            Self::OutlookGraph { .. } | Self::OutlookExport { .. } => "outlook",
            Self::OnenoteGraph { .. } | Self::OnenoteExport { .. } => "onenote",
            Self::CanvaExport { .. } => "canva",
            Self::Claude { .. } => "claude",
            Self::Breezer { .. } => "breezer",
            Self::ProviderExport { provider, .. } => provider,
            Self::LocalFs { .. } => "local_fs",
        }
    }

    pub fn oauth(&self) -> Option<(OAuthProvider, &Credential)> {
        match self {
            Self::Notion { credential } => Some((OAuthProvider::Notion, credential)),
            Self::Gdrive { credential, .. } => {
                Some((OAuthProvider::Google(GoogleService::Drive), credential))
            }
            Self::Gmail { credential } => {
                Some((OAuthProvider::Google(GoogleService::Gmail), credential))
            }
            Self::Gcal { credential } => {
                Some((OAuthProvider::Google(GoogleService::Calendar), credential))
            }
            Self::OutlookGraph { credential } => {
                Some((OAuthProvider::Graph(GraphService::Outlook), credential))
            }
            Self::OnenoteGraph { credential } => {
                Some((OAuthProvider::Graph(GraphService::OneNote), credential))
            }
            _ => None,
        }
    }

    pub async fn connector(
        &self,
        scope: Scope,
        secrets: &Secrets,
        state_dir: &Path,
    ) -> Result<Box<dyn ConnectorSync>> {
        if let Some((provider, credential)) = self.oauth() {
            let token = provider.access_token(credential, secrets).await?;
            return match provider {
                OAuthProvider::Google(service) => {
                    let folders = match self {
                        Self::Gdrive { folder_domains, .. } => folder_domains.clone(),
                        _ => BTreeMap::new(),
                    };
                    Ok(Box::new(Google::new(service, token, scope, folders)?))
                }
                OAuthProvider::Graph(service) => {
                    Ok(Box::new(MicrosoftGraph::new(service, token, scope)?))
                }
                OAuthProvider::Notion => Ok(Box::new(Notion::new(token, scope)?)),
            };
        }
        let connector: Box<dyn ConnectorSync> = match self {
            Self::Organato { base, token_file } => {
                Box::new(Organato::new(base, secrets.read(token_file)?, scope)?)
            }
            Self::Canvas { base, token_file } => {
                Box::new(Canvas::new(base, secrets.read(token_file)?, scope)?)
            }
            Self::Github {
                token_file,
                repositories,
            } => {
                let token = token_file
                    .as_ref()
                    .map(|path| secrets.read(path))
                    .transpose()?;
                let github = match repositories {
                    Some(repositories) => GitHub::for_repositories(repositories, token, scope)?,
                    None => {
                        GitHub::new(token.ok_or("GitHub discovery requires token_file")?, scope)?
                    }
                };
                Box::new(github)
            }
            Self::LocalFs {
                root,
                root_id,
                max_file_bytes,
            } => Box::new(LocalFiles::new(
                root.clone(),
                root_id.clone(),
                scope,
                *max_file_bytes,
            )?),
            Self::OutlookExport { path, import_id } => Box::new(export(
                ImportFormat::Outlook,
                path,
                import_id.clone(),
                scope,
            )),
            Self::OnenoteExport { path, import_id } => Box::new(export(
                ImportFormat::OneNote,
                path,
                import_id.clone(),
                scope,
            )),
            Self::CanvaExport { path, import_id } => {
                Box::new(export(ImportFormat::Canva, path, import_id.clone(), scope))
            }
            Self::Claude { path, import_id } => {
                Box::new(export(ImportFormat::Claude, path, import_id.clone(), scope))
            }
            Self::Breezer { path } => Box::new(export(ImportFormat::Breezer, path, None, scope)),
            Self::ProviderExport { provider, path } => {
                Box::new(ProviderExport::new(provider, state_dir.join(path), scope)?)
            }
            _ => return Err("Unsupported connector configuration".into()),
        };
        Ok(connector)
    }
}

fn export(
    format: ImportFormat,
    path: &Path,
    import_id: Option<String>,
    scope: Scope,
) -> ExportImport {
    ExportImport {
        format,
        path: path.to_owned(),
        import_id,
        scope,
    }
}

fn file_limit() -> usize {
    MAX_FILE_BYTES
}
fn poll_interval() -> u64 {
    900
}

pub fn read_small(path: &Path) -> Result<String> {
    let mut content = String::new();
    File::open(path)?
        .take(64 * 1024 + 1)
        .read_to_string(&mut content)?;
    if content.len() > 64 * 1024 {
        return Err("Config, state, or credential file exceeds 64 KiB".into());
    }
    Ok(content)
}

pub struct State {
    path: PathBuf,
    _lock: File,
}

impl State {
    pub fn open(config: &Config) -> Result<Self> {
        fs::create_dir_all(&config.state_dir)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(config.state_dir.join("worker.lock"))?;
        lock.try_lock()
            .map_err(|_| "Another worker is using this state directory")?;
        let path = config.state_dir.join("cursor");
        Ok(Self { path, _lock: lock })
    }

    pub fn cursor(&self, key: &str) -> Result<Option<String>> {
        if !self.path.try_exists()? {
            return Ok(None);
        }
        let raw = read_small(&self.path)?;
        let (saved_key, cursor) = raw.split_once('\n').ok_or("Invalid worker state")?;
        Ok((saved_key == key).then(|| cursor.to_owned()))
    }

    pub fn save(&self, key: &str, cursor: &str) -> Result<()> {
        write_private(&self.path, format!("{key}\n{cursor}").as_bytes())
    }
}
