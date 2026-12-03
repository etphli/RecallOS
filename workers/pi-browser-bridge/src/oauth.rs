use std::{
    path::Path,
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

use crate::{Result, config::Credential, secrets::Secrets};

#[derive(Clone, Copy)]
pub enum OAuthProvider {
    Google(GoogleService),
    Graph(GraphService),
    Notion,
}

const NOTION_CALLBACK_PORT: u16 = 16427;

impl OAuthProvider {
    fn endpoints(self, tenant: Option<&str>) -> Result<(Url, Url, String)> {
        let (authorize, token, scope) = match self {
            Self::Google(service) => (
                "https://accounts.google.com/o/oauth2/v2/auth".to_owned(),
                "https://oauth2.googleapis.com/token".to_owned(),
                service.scope().to_owned(),
            ),
            Self::Notion => (
                "https://api.notion.com/v1/oauth/authorize".into(),
                "https://api.notion.com/v1/oauth/token".into(),
                String::new(),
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

    pub async fn access_token(self, credential: &Credential, secrets: &Secrets) -> Result<String> {
        match credential {
            Credential::AccessToken { token_file } => secrets.read(token_file),
            Credential::OAuth {
                client_id,
                client_secret_file,
                tenant,
                refresh_token_file,
            } => {
                let (_, endpoint, scope) = self.endpoints(tenant.as_deref())?;
                if matches!(self, Self::Notion) {
                    let secret = client_secret_file.as_deref().ok_or(Error::Configuration)?;
                    let secret = secrets.read(secret)?;
                    let previous = secrets.read(refresh_token_file)?;
                    let tokens = exchange_notion(
                        endpoint,
                        client_id,
                        &secret,
                        &serde_json::json!({
                            "grant_type": "refresh_token", "refresh_token": previous,
                        }),
                    )
                    .await?;
                    if let Some(refresh) = tokens.refresh_token.filter(|token| token != &previous) {
                        secrets.write(refresh_token_file, refresh.as_bytes())?;
                    }
                    return Ok(tokens.access_token);
                }
                refresh(
                    endpoint,
                    &scope,
                    client_id,
                    client_secret_file.as_deref(),
                    refresh_token_file,
                    secrets,
                )
                .await
            }
        }
    }

    pub async fn authorize(self, credential: &Credential, secrets: &Secrets) -> Result<()> {
        let Credential::OAuth {
            client_id,
            client_secret_file,
            tenant,
            refresh_token_file,
        } = credential
        else {
            return Err("Browser consent requires an OAuth credential".into());
        };
        let client_secret = client_secret_file
            .as_deref()
            .map(|path| secrets.read(path))
            .transpose()?;
        let refresh = self
            .consent(
                client_id,
                client_secret.as_deref(),
                tenant.as_deref(),
                |url| {
                    println!("Open this consent URL in a browser on this machine:\n{url}");
                    Ok(())
                },
            )
            .await?;
        secrets.write(refresh_token_file, refresh.as_bytes())
    }

    pub async fn consent(
        self,
        client_id: &str,
        client_secret: Option<&str>,
        tenant: Option<&str>,
        open: impl FnOnce(&Url) -> Result<()>,
    ) -> Result<String> {
        let (mut authorize, token, scope) = self.endpoints(tenant)?;
        let port = if matches!(self, Self::Notion) {
            NOTION_CALLBACK_PORT
        } else {
            0
        };
        let listener = TcpListener::bind(("127.0.0.1", port)).await?;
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
            ("client_id", client_id),
            ("response_type", "code"),
            ("redirect_uri", &redirect),
            ("state", &state),
        ]);
        if matches!(self, Self::Notion) {
            authorize.query_pairs_mut().append_pair("owner", "user");
        } else {
            authorize.query_pairs_mut().extend_pairs([
                ("scope", scope.as_str()),
                ("code_challenge", challenge.as_str()),
                ("code_challenge_method", "S256"),
            ]);
        }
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
        open(&authorize)?;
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
        let tokens = if matches!(self, Self::Notion) {
            let secret = client_secret.ok_or(Error::Configuration)?;
            exchange_notion(
                token,
                client_id,
                secret,
                &serde_json::json!({
                    "grant_type":"authorization_code", "code":code, "redirect_uri":redirect,
                }),
            )
            .await?
        } else {
            exchange(token, &form, client_secret).await?
        };
        Ok(tokens.refresh_token.ok_or(Error::Reauth)?)
    }
}

async fn refresh(
    endpoint: Url,
    scope: &str,
    client_id: &str,
    client_secret_file: Option<&Path>,
    refresh_token_file: &Path,
    secrets: &Secrets,
) -> Result<String> {
    let existing = secrets.read(refresh_token_file).map_err(|error| {
        if secrets.encrypted() {
            error
        } else {
            Error::Reauth.into()
        }
    })?;
    let client_secret = client_secret_file
        .map(|path| secrets.read(path))
        .transpose()?;
    let form = [
        ("grant_type", "refresh_token"),
        ("refresh_token", &existing),
        ("client_id", client_id),
        ("scope", scope),
    ];
    let tokens = exchange(endpoint, &form, client_secret.as_deref()).await?;
    if let Some(refresh) = tokens.refresh_token.filter(|refresh| *refresh != existing) {
        secrets.write(refresh_token_file, refresh.as_bytes())?;
    }
    Ok(tokens.access_token)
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

fn oauth_client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| Error::Configuration)?)
}

async fn exchange_notion(
    url: Url,
    id: &str,
    secret: &str,
    body: &serde_json::Value,
) -> Result<Tokens> {
    let response = oauth_client()?
        .post(url)
        .basic_auth(id, Some(secret))
        .header("Notion-Version", "2026-12-01")
        .json(body)
        .send()
        .await
        .map_err(|_| Error::Transport)?;
    exchanged_tokens(response).await
}

async fn exchange(url: Url, form: &[(&str, &str)], secret: Option<&str>) -> Result<Tokens> {
    let client = oauth_client()?;
    let mut form = form.to_vec();
    if let Some(secret) = secret {
        form.push(("client_secret", secret));
    }
    let response = client
        .post(url)
        .form(&form)
        .send()
        .await
        .map_err(|_| Error::Transport)?;
    exchanged_tokens(response).await
}

async fn exchanged_tokens(mut response: reqwest::Response) -> Result<Tokens> {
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

#[cfg(all(test, unix))]
mod tests {
    use std::{collections::HashMap, fs, io::Read, os::unix::fs::PermissionsExt};

    use axum::{Form, Json};
    use serde_json::json;

    use super::*;
    use crate::secrets::generate_key;

    #[tokio::test]
    async fn oauth_rotation_keeps_the_replacement_encrypted_and_private() {
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("host.key");
        generate_key(&key).unwrap();
        let secrets = Secrets::open(Some(&key)).unwrap();
        let token = dir.path().join("refresh");
        let client_secret = dir.path().join("client");
        secrets.write(&token, b"fixture-original-refresh").unwrap();
        secrets
            .write(&client_secret, b"fixture-client-secret")
            .unwrap();
        let mut old_file = fs::File::open(&token).unwrap();
        let before = fs::read(&token).unwrap();

        let app = Router::new().route(
            "/token",
            axum::routing::post(|Form(form): Form<HashMap<String, String>>| async move {
                assert_eq!(form["grant_type"], "refresh_token");
                assert_eq!(form["client_id"], "fixture-client");
                assert_eq!(form["client_secret"], "fixture-client-secret");
                assert_eq!(form["scope"], "fixture-scope");
                match form["refresh_token"].as_str() {
                    "fixture-original-refresh" => Json(json!({
                        "access_token": "fixture-access-one",
                        "refresh_token": "fixture-rotated-refresh"
                    })),
                    "fixture-rotated-refresh" => {
                        Json(json!({"access_token": "fixture-access-two"}))
                    }
                    _ => panic!("unexpected refresh credential"),
                }
            }),
        );
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let endpoint =
            Url::parse(&format!("http://{}/token", listener.local_addr().unwrap())).unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let refresh = || {
            refresh(
                endpoint.clone(),
                "fixture-scope",
                "fixture-client",
                Some(&client_secret),
                &token,
                &secrets,
            )
        };

        assert_eq!(refresh().await.unwrap(), "fixture-access-one");
        let after = fs::read(&token).unwrap();
        assert_ne!(before, after);
        let mut old_bytes = Vec::new();
        old_file.read_to_end(&mut old_bytes).unwrap();
        assert_eq!(old_bytes, before);
        let plaintext = b"fixture-rotated-refresh";
        assert!(
            !after
                .windows(plaintext.len())
                .any(|bytes| bytes == plaintext)
        );
        assert_eq!(
            fs::metadata(&token).unwrap().permissions().mode() & 0o777,
            0o600
        );

        assert_eq!(refresh().await.unwrap(), "fixture-access-two");
        assert_eq!(fs::read(&token).unwrap(), after);
    }
}
