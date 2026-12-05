use axum::http::HeaderValue;
use clap::{Parser, Subcommand, ValueEnum};
use recallos_codex::{CancellationToken, CodexRunner};
use recallos_core::{Store, WritePolicy};
use recallos_hub::Hub;
use std::{
    fs::OpenOptions,
    net::SocketAddr,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Parser)]
#[command(version, about = "RecallOS private graph hub")]
struct Arguments {
    #[arg(
        long,
        global = true,
        env = "RECALLOS_DATABASE",
        default_value = "recallos.sqlite"
    )]
    database: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Serve the API over HTTP. Bind to loopback when using a TLS reverse proxy.
    Serve {
        #[arg(long, env = "RECALLOS_BIND", default_value = "127.0.0.1:8765")]
        bind: SocketAddr,
        /// Exact extra origin allowed to use the HTTP API from a browser.
        #[arg(long, env = "RECALLOS_CORS_ORIGINS", value_delimiter = ',')]
        cors_origin: Vec<HeaderValue>,
        /// Run the scoped Codex worker as this existing auto-writer client.
        #[arg(
            long,
            env = "RECALLOS_CODEX_WORKER_CLIENT_ID",
            conflicts_with = "without_codex"
        )]
        codex_worker_client_id: Option<String>,
        #[arg(long, env = "RECALLOS_CODEX_WORKER_INTERVAL", default_value_t = 120)]
        codex_worker_interval: u64,
        /// Create scoped links from graph evidence as this existing auto-writer client.
        #[arg(long, env = "RECALLOS_AUTO_LINK_CLIENT_ID")]
        auto_link_client_id: Option<String>,
        /// Disable hub-hosted Codex Chat and background processing.
        #[arg(long)]
        without_codex: bool,
    },
    /// Manage local bearer credentials.
    Client {
        #[command(subcommand)]
        command: ClientCommand,
    },
}

#[derive(Subcommand)]
enum ClientCommand {
    /// Issue a client and print its bearer token once as JSON.
    Create {
        #[arg(long)]
        name: String,
        /// A comma-separated list of allowed domains. Defaults to all current domains.
        #[arg(long, value_delimiter = ',')]
        domains: Option<Vec<String>>,
        #[arg(long, value_enum)]
        write_policy: Option<Policy>,
        #[arg(long)]
        admin: bool,
    },
    /// Revoke a local client by ID.
    Revoke {
        #[arg(long)]
        id: String,
    },
    /// Replace a local client's bearer token and print the replacement once as JSON.
    Rotate {
        #[arg(long)]
        id: String,
    },
}

#[derive(Clone, Copy, ValueEnum)]
#[value(rename_all = "snake_case")]
enum Policy {
    None,
    ProposeOnly,
    AutoWithUndo,
}

impl From<Policy> for WritePolicy {
    fn from(policy: Policy) -> Self {
        match policy {
            Policy::None => Self::None,
            Policy::ProposeOnly => Self::ProposeOnly,
            Policy::AutoWithUndo => Self::AutoWithUndo,
        }
    }
}

#[tokio::main]
async fn main() {
    if let Err(error) = run(Arguments::parse()).await {
        eprintln!("recallos-hub: {error}");
        std::process::exit(1);
    }
}

async fn run(args: Arguments) -> Result<(), Box<dyn std::error::Error>> {
    let mut db = open_database(&args.database)?;
    match args.command {
        Command::Client {
            command:
                ClientCommand::Create {
                    name,
                    domains,
                    write_policy,
                    admin,
                },
        } => {
            let policy = write_policy.map(WritePolicy::from).unwrap_or(if admin {
                WritePolicy::AutoWithUndo
            } else {
                WritePolicy::None
            });
            let issued = db.issue_local_client(name, domains, policy, admin)?;
            println!("{}", serde_json::to_string(&issued)?);
        }
        Command::Client {
            command: ClientCommand::Revoke { id },
        } => {
            db.revoke_local_client(&id)?;
        }
        Command::Client {
            command: ClientCommand::Rotate { id },
        } => {
            let issued = db.rotate_local_client(&id)?;
            println!("{}", serde_json::to_string(&issued)?);
        }
        Command::Serve {
            bind,
            cors_origin,
            codex_worker_client_id,
            codex_worker_interval,
            auto_link_client_id,
            without_codex,
        } => {
            let codex = if without_codex {
                None
            } else {
                match CodexRunner::from_env() {
                    Ok(runner) => Some(runner),
                    Err(error) if codex_worker_client_id.is_none() => {
                        eprintln!("recallos-hub: Codex Chat unavailable: {error}");
                        None
                    }
                    Err(error) => return Err(error.into()),
                }
            };
            if let Some(id) = &codex_worker_client_id {
                db.client_by_id(id)?.require_auto_writer()?;
            }
            let auto_link_client_id = auto_link_client_id.filter(|id| {
                if let Err(error) = db
                    .client_by_id(id)
                    .and_then(|client| client.require_auto_writer())
                {
                    eprintln!("recallos-hub: automatic linking disabled: {error}");
                    return false;
                }
                true
            });
            let listener = tokio::net::TcpListener::bind(bind).await?;
            let hub = Hub::new(db, codex).with_background_worker(codex_worker_client_id.is_some());
            #[cfg(unix)]
            let hub = if let Some(root) = std::env::var_os("RECALLOS_MANAGED_CONNECTORS_DIR") {
                let address = listener.local_addr()?;
                let ip = if address.ip().is_unspecified() {
                    if address.is_ipv4() {
                        std::net::Ipv4Addr::LOCALHOST.into()
                    } else {
                        std::net::Ipv6Addr::LOCALHOST.into()
                    }
                } else {
                    address.ip()
                };
                let origin = std::net::SocketAddr::new(ip, address.port());
                hub.with_managed_connectors(root.into(), format!("http://{origin}"))?
            } else {
                hub
            };
            let cancellation = CancellationToken::new();
            let mut origins = vec![
                HeaderValue::from_static("tauri://localhost"),
                HeaderValue::from_static("http://tauri.localhost"),
                HeaderValue::from_static("https://tauri.localhost"),
                HeaderValue::from_static("http://localhost:1420"),
                HeaderValue::from_static("http://127.0.0.1:1420"),
            ];
            origins.extend(cors_origin);
            let worker = codex_worker_client_id.map(|id| {
                let hub = hub.clone();
                let cancellation = cancellation.clone();
                tokio::spawn(async move {
                    hub.run_codex_worker(
                        id,
                        Duration::from_secs(codex_worker_interval),
                        cancellation,
                    )
                    .await;
                })
            });
            let auto_links = auto_link_client_id.map(|id| {
                let hub = hub.clone();
                let cancellation = cancellation.clone();
                tokio::spawn(async move { hub.run_auto_link_worker(id, cancellation).await })
            });
            eprintln!("recallos-hub: listening on {}", listener.local_addr()?);
            let shutdown = cancellation.clone();
            let result = axum::serve(listener, hub.router(origins))
                .with_graceful_shutdown(async move {
                    shutdown_signal().await;
                    shutdown.cancel();
                })
                .await;
            cancellation.cancel();
            if let Some(worker) = worker {
                worker.await?;
            }
            if let Some(auto_links) = auto_links {
                auto_links.await?;
            }
            result?;
        }
    }
    Ok(())
}

fn open_database(path: &Path) -> Result<Store, Box<dyn std::error::Error>> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    Ok(Store::open(path)?)
}

async fn shutdown_signal() {
    #[cfg(unix)]
    if let Ok(mut terminate) =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = terminate.recv() => {},
        }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}
