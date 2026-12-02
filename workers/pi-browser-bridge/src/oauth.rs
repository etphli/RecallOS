use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Router,
    extract::{Query, State},
    http::StatusCode,
    routing::get,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use recallos_connectors::{Error, google::GoogleService, microsoft::GraphService};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::{net::TcpListener, sync::oneshot};
use url::Url;

use crate::{
    Result,
    config::{Credential, secret, write_private},
};

#[derive(Clone, Copy)]
pub enum OAuthProvider {
    Google(GoogleService),
    Graph(GraphService),
}

impl OAuthProvider {
    fn endpoints(self, tenant: Option<&str>) -> Result<(Url, Url, String)> {
        let (authorize, token, scope) = match self {
            Self::Google(service) => (
                "https://accounts.google.com/o/oauth2/v2/auth".to_owned(),
                "https://oauth2.googleapis.com/token".to_owned(),
                service.scope().to_owned(),
            ),
            Self::Graph(service) => {
                let tenant = tenant
                    .filter(|tenant| {
                        tenant.len() <= 255
                            && !tenant.is_empty()
                            && !matches!(*tenant, "." | "..")
                            && tenant
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
                    })
                    .ok_or("Microsoft Graph requires the configured Entra tenant ID or domain")?;
                let base = format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0");
                (
                    format!("{base}/authorize"),
                    format!("{base}/token"),
                    format!("{} offline_access", service.scope()),
                )
            }
        };
        Ok((Url::parse(&authorize)?, Url::parse(&token)?, scope))
    }

    pub async fn access_token(self, credential: &Credential) -> Result<String> {
        let Credential::OAuth {
            client_id,
            client_secret_file,
            tenant,
            refresh_token_file,
        } = credential
        else {
            if let Credential::AccessToken { token_file } = credential {
                return secret(token_file);
            }
            return Err("Invalid OAuth configuration".into());
        };
        let (_, endpoint, scope) = self.endpoints(tenant.as_deref())?;
        let existing = secret(refresh_token_file).map_err(|_| Error::Reauth)?;
        let client_secret = client_secret_file.as_deref().map(secret).transpose()?;
        let form = [
            ("grant_type", "refresh_token"),
            ("refresh_token", &existing),
            ("client_id", client_id),
            ("scope", &scope),
        ];
        let tokens = exchange(endpoint, &form, client_secret.as_deref()).await?;
        if let Some(refresh) = tokens.refresh_token.filter(|refresh| *refresh != existing) {
            write_private(refresh_token_file, refresh.as_bytes())?;
        }
        Ok(tokens.access_token)
    }

    pub async fn authorize(self, credential: &Credential) -> Result<()> {
        let Credential::OAuth {
            client_id,
            client_secret_file,
            tenant,
            refresh_token_file,
        } = credential
        else {
            return Err("Browser consent requires an OAuth credential".into());
        };
        let (mut authorize, token, scope) = self.endpoints(tenant.as_deref())?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let host = if matches!(self, Self::Graph(_)) {
            "localhost"
        } else {
            "127.0.0.1"
        };
        let redirect = format!("http://{host}:{port}/");
        let state = nonce()?;
        let verifier = nonce()?;
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        authorize.query_pairs_mut().extend_pairs([
            ("client_id", client_id.as_str()),
            ("response_type", "code"),
            ("redirect_uri", &redirect),
            ("scope", &scope),
            ("state", &state),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ]);
        if matches!(self, Self::Google(_)) {
            authorize
                .query_pairs_mut()
                .extend_pairs([("access_type", "offline"), ("prompt", "consent")]);
        }

        let (send, receive) = oneshot::channel();
        let app = Router::new()
            .route("/", get(callback))
            .with_state(Arc::new(CallbackState {
                state,
                send: Mutex::new(Some(send)),
            }));
        println!("Open this consent URL in a browser on this machine:\n{authorize}");
        let (stop, stopping) = oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = stopping.await;
                })
                .await
        });
        let reply = tokio::time::timeout(Duration::from_secs(300), receive).await;
        let _ = stop.send(());
        let mut server = server;
        if tokio::time::timeout(Duration::from_secs(2), &mut server)
            .await
            .is_err()
        {
            server.abort();
        }
        let code = reply
            .map_err(|_| "OAuth consent timed out")?
            .map_err(|_| "OAuth consent stopped")?
            .ok_or(Error::Reauth)?;
        let form = [
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("client_id", client_id),
            ("redirect_uri", &redirect),
            ("code_verifier", &verifier),
        ];
        let secret_value = client_secret_file.as_deref().map(secret).transpose()?;
        let tokens = exchange(token, &form, secret_value.as_deref()).await?;
        let refresh = tokens.refresh_token.ok_or(Error::Reauth)?;
        write_private(refresh_token_file, refresh.as_bytes())
    }
}

struct CallbackState {
    state: String,
    send: Mutex<Option<oneshot::Sender<Option<String>>>>,
}

#[derive(Deserialize)]
struct Authorization {
    state: String,
    code: Option<String>,
}

async fn callback(
    State(shared): State<Arc<CallbackState>>,
    Query(reply): Query<Authorization>,
) -> (StatusCode, &'static str) {
    if reply.state != shared.state {
        return (
            StatusCode::BAD_REQUEST,
            "This reply belongs to a different authorization attempt.",
        );
    }
    let Ok(mut sender) = shared.send.lock() else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Authorization could not be processed.",
        );
    };
    let Some(sender) = sender.take() else {
        return (
            StatusCode::CONFLICT,
            "This authorization reply has already been processed.",
        );
    };
    let _ = sender.send(reply.code);
    (
        StatusCode::OK,
        "Return to RecallOS to see the result of authorization.",
    )
}

fn nonce() -> Result<String> {
    let mut entropy = [0u8; 32];
    getrandom::fill(&mut entropy).map_err(|_| "Secure randomness is unavailable")?;
    Ok(URL_SAFE_NO_PAD.encode(entropy))
}

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: Option<String>,
}

async fn exchange(url: Url, form: &[(&str, &str)], secret: Option<&str>) -> Result<Tokens> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| Error::Configuration)?;
    let mut form = form.to_vec();
    if let Some(secret) = secret {
        form.push(("client_secret", secret));
    }
    let mut response = client
        .post(url)
        .form(&form)
        .send()
        .await
        .map_err(|_| Error::Transport)?;
    let status = response.status();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
        if chunk.len() > 64 * 1024 - bytes.len() {
            return Err(Error::Limit.into());
        }
        bytes.extend_from_slice(&chunk);
    }
    if !status.is_success() {
        let error = serde_json::from_slice::<serde_json::Value>(&bytes).unwrap_or_default();
        return Err(
            if matches!(
                error["error"].as_str(),
                Some(
                    "invalid_grant" | "interaction_required" | "consent_required" | "access_denied"
                )
            ) {
                Error::Reauth.into()
            } else {
                Error::Http(status.as_u16()).into()
            },
        );
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::Format.into())
}
