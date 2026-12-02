use crate::{
    cache::Cache,
    credentials::{Profile, Vault},
    transport::{self, Error, Result, Route},
};
use reqwest::{header::HeaderValue, Client, Method, Url};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub(crate) struct Desktop {
    pub client: Client,
    vault: Vault,
    data_dir: PathBuf,
    active: Mutex<Option<Arc<Hub>>>,
    transition: Mutex<()>,
}

pub(crate) struct Hub {
    pub origin: Url,
    pub authorization: HeaderValue,
    pub stopped: CancellationToken,
    cache_path: PathBuf,
    state: Mutex<HubState>,
}

struct HubState {
    cache: Option<Cache>,
    retry_at: Option<Instant>,
}

#[derive(Serialize)]
pub(crate) struct ConnectionInfo {
    pub url: Option<String>,
    pub status: &'static str,
}

#[derive(Serialize)]
pub(crate) struct HubResponse {
    pub data: Value,
    pub offline: bool,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Scope {
    id: String,
    pub allowed_domains: Vec<String>,
    write_policy: String,
    is_admin: bool,
}

impl Scope {
    pub fn require_ingest(&self, domain: &str) -> Result<()> {
        if self.write_policy == "auto_with_undo"
            && self.allowed_domains.iter().any(|grant| grant == domain)
        {
            return Ok(());
        }
        Err(Error::new(
            "forbidden",
            "The hub credential cannot ingest into this domain.",
        ))
    }
}

impl Desktop {
    pub fn new(client: Client, service: String, data_dir: PathBuf) -> Self {
        let vault = Vault::new(service);
        let active = vault
            .load()
            .ok()
            .flatten()
            .and_then(|profile| Hub::new(&profile, &data_dir).ok())
            .map(Arc::new);
        Self {
            client,
            vault,
            data_dir,
            active: Mutex::new(active),
            transition: Mutex::new(()),
        }
    }

    pub async fn hub(&self) -> Result<Arc<Hub>> {
        self.active
            .lock()
            .await
            .clone()
            .ok_or_else(|| Error::new("not_connected", "Connect RecallOS to a hub first."))
    }

    pub async fn connect(&self, url: String, token: String) -> Result<ConnectionInfo> {
        let _transition = self.transition.lock().await;
        let origin = transport::hub_origin(&url)?;
        let token = zeroize::Zeroizing::new(token);
        let authorization = transport::bearer(&token)?;
        let scope = probe(&self.client, &origin, &authorization).await?;
        let profile = Profile::new(origin.to_string(), token.to_string());
        self.vault.save(&profile)?;
        let hub = Arc::new(Hub::new(&profile, &self.data_dir)?);
        hub.state.lock().await.align_scope(&hub.cache_path, &scope);
        let old = self.active.lock().await.replace(hub);
        if let Some(old) = old {
            old.forget().await;
        }
        Ok(info(Some(origin), "online"))
    }

    pub async fn disconnect(&self) -> Result<ConnectionInfo> {
        let _transition = self.transition.lock().await;
        self.vault.delete()?;
        let old = self.active.lock().await.take();
        if let Some(old) = old {
            old.forget().await;
        }
        Ok(info(None, "disconnected"))
    }

    pub async fn connection_info(&self) -> Result<ConnectionInfo> {
        let hub = match self.hub().await {
            Ok(hub) => hub,
            Err(_) => return Ok(info(None, "disconnected")),
        };
        let status = match hub.probe(&self.client).await {
            Ok(_) => "online",
            Err(error) if error.is_auth_denial() => "disconnected",
            Err(error) if error.is_offline() => "offline",
            Err(error) => return Err(error),
        };
        Ok(info(Some(hub.origin.clone()), status))
    }

    pub fn device_id(&self) -> Result<Uuid> {
        let path = self.data_dir.join("device-id");
        let result = (|| -> std::io::Result<Uuid> {
            match std::fs::read_to_string(&path) {
                Ok(value) => Uuid::parse_str(&value)
                    .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    let id = Uuid::new_v4();
                    std::fs::write(path, id.to_string())?;
                    Ok(id)
                }
                Err(error) => Err(error),
            }
        })();
        result.map_err(|_| Error::new("storage", "Could not load the RecallOS device ID."))
    }
}

fn info(url: Option<Url>, status: &'static str) -> ConnectionInfo {
    ConnectionInfo {
        url: url.map(|url| url.as_str().trim_end_matches('/').to_string()),
        status,
    }
}

impl Hub {
    pub(crate) fn new(profile: &Profile, data_dir: &Path) -> Result<Self> {
        let origin = transport::hub_origin(&profile.url)?;
        let authorization = transport::bearer(&profile.token)?;
        let cache_path = data_dir.join(format!("hub-cache-{}.sqlite3", profile.id));
        let cache = Cache::open(&cache_path, &profile.cache_key).ok();
        Ok(Self {
            origin,
            authorization,
            stopped: CancellationToken::new(),
            cache_path,
            state: Mutex::new(HubState {
                cache,
                retry_at: None,
            }),
        })
    }

    async fn forget(&self) {
        self.stopped.cancel();
        self.state.lock().await.cache = None;
        let _ = std::fs::remove_file(&self.cache_path);
    }

    pub async fn probe(&self, client: &Client) -> Result<Scope> {
        let mut state = self.state.lock().await;
        self.stopped
            .run_until_cancelled(self.checked_scope(client, &mut state))
            .await
            .unwrap_or_else(|| Err(Error::changed()))
    }

    async fn checked_scope(&self, client: &Client, state: &mut HubState) -> Result<Scope> {
        if state.in_backoff() {
            return Err(Error::offline());
        }
        match probe(client, &self.origin, &self.authorization).await {
            Ok(scope) => {
                state.retry_at = None;
                state.align_scope(&self.cache_path, &scope);
                Ok(scope)
            }
            Err(error) => {
                state.observe_failure(&self.cache_path, &error);
                Err(error)
            }
        }
    }

    pub async fn request(
        &self,
        client: &Client,
        route: &Route<'_>,
        body: Option<Value>,
    ) -> Result<HubResponse> {
        if route.cacheable && body.is_some() {
            return Err(Error::new(
                "invalid_request",
                "GET requests do not accept a body.",
            ));
        }
        let mut state = self.state.lock().await;
        self.stopped
            .run_until_cancelled(async {
                if route.cacheable && !route.is_probe() {
                    if let Err(error) = self.checked_scope(client, &mut state).await {
                        return state.fallback(route, error);
                    }
                } else if state.in_backoff() {
                    return state.fallback(route, Error::offline());
                }
                match transport::hub_request(client, &self.origin, &self.authorization, route, body)
                    .await
                {
                    Ok(data) => {
                        if route.is_probe() {
                            let scope = decode_scope(data.clone())?;
                            state.retry_at = None;
                            state.align_scope(&self.cache_path, &scope);
                        }
                        if route.cacheable {
                            state.update_cache(&self.cache_path, |cache| {
                                cache.write(route.cache_key(), &data)
                            });
                        } else if route.changes_graph_or_grants() {
                            state.update_cache(&self.cache_path, |cache| cache.clear());
                        }
                        Ok(HubResponse {
                            data,
                            offline: false,
                        })
                    }
                    Err(error) => {
                        state.observe_failure(&self.cache_path, &error);
                        state.fallback(route, error)
                    }
                }
            })
            .await
            .unwrap_or_else(|| Err(Error::changed()))
    }

    pub async fn observe_auth_denial(&self, error: &Error) {
        if error.is_auth_denial() {
            self.state
                .lock()
                .await
                .observe_failure(&self.cache_path, error);
        }
    }

    pub async fn ingest(
        &self,
        client: &Client,
        stop: &CancellationToken,
        domain: &str,
        record: Value,
    ) -> Result<()> {
        stop.run_until_cancelled(self.probe(client))
            .await
            .unwrap_or_else(|| Err(Error::changed()))?
            .require_ingest(domain)?;
        // An ingest can block on the network. Keep it outside the graph-read queue.
        let result = stop
            .run_until_cancelled(transport::request(
                client,
                &self.origin,
                &self.authorization,
                Method::POST,
                "/v1/ingest",
                Some(record),
            ))
            .await
            .unwrap_or_else(|| Err(Error::changed()));
        if let Err(error) = &result {
            self.observe_auth_denial(error).await;
        }
        result.map(|_| ())
    }
}

impl HubState {
    fn align_scope(&mut self, path: &Path, scope: &Scope) {
        self.update_cache(path, |cache| cache.align_scope(&serde_json::to_vec(scope)?));
    }

    fn update_cache(
        &mut self,
        path: &Path,
        update: impl FnOnce(&mut Cache) -> crate::cache::Result<()>,
    ) {
        if self
            .cache
            .as_mut()
            .is_some_and(|cache| update(cache).is_err())
        {
            self.cache = None;
            let _ = std::fs::remove_file(path);
        }
    }

    fn in_backoff(&self) -> bool {
        self.retry_at
            .is_some_and(|retry_at| Instant::now() < retry_at)
    }

    fn observe_failure(&mut self, path: &Path, error: &Error) {
        if error.is_offline() {
            self.retry_at = Some(Instant::now() + Duration::from_secs(3));
        } else if error.is_auth_denial() {
            self.update_cache(path, |cache| cache.clear());
        }
    }

    fn fallback(&self, route: &Route<'_>, error: Error) -> Result<HubResponse> {
        if route.cacheable && error.is_offline() {
            if let Some(data) = self
                .cache
                .as_ref()
                .and_then(|cache| cache.read(route.cache_key()).ok().flatten())
            {
                return Ok(HubResponse {
                    data,
                    offline: true,
                });
            }
        }
        Err(error)
    }
}

async fn probe(client: &Client, origin: &Url, authorization: &HeaderValue) -> Result<Scope> {
    let result = transport::request(
        client,
        origin,
        authorization,
        Method::GET,
        "/v1/access/me",
        None,
    )
    .await?;
    decode_scope(result)
}

fn decode_scope(result: Value) -> Result<Scope> {
    let mut scope: Scope = serde_json::from_value(result).map_err(|_| {
        Error::new(
            "invalid_response",
            "The hub returned invalid client access details.",
        )
    })?;
    scope.allowed_domains.sort_unstable();
    scope.allowed_domains.dedup();
    Ok(scope)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_hub::{self, Reply};

    const SCOPE: &str = r#"{"id":"desktop","allowed_domains":["school"],"write_policy":"auto_with_undo","is_admin":false}"#;
    const SMALLER_SCOPE: &str =
        r#"{"id":"desktop","allowed_domains":[],"write_policy":"auto_with_undo","is_admin":false}"#;
    const GRAPH: &str = r#"{"nodes":[{"id":"math"}],"edges":[]}"#;

    #[tokio::test]
    async fn reads_live_data_then_falls_back_only_for_the_cached_query() {
        let directory = tempfile::tempdir().unwrap();
        let (url, server) = test_hub::serve(vec![
            Reply::json("GET /v1/access/me HTTP", 200, SCOPE),
            Reply::json("GET /v1/graph?domains=school HTTP", 200, GRAPH),
        ]);
        let hub = test_hub::hub(url, directory.path());
        let client = transport::client().unwrap();
        let route = Route::parse("GET", "/v1/graph?domains=school").unwrap();
        let live = hub.request(&client, &route, None).await.unwrap();
        assert!(!live.offline);
        assert_eq!(live.data["nodes"][0]["id"], "math");
        server.join().unwrap();
        let stale = hub.request(&client, &route, None).await.unwrap();
        assert!(stale.offline);
        assert_eq!(live.data, stale.data);
        let different = Route::parse("GET", "/v1/graph?domains=other").unwrap();
        assert!(hub
            .request(&client, &different, None)
            .await
            .err()
            .unwrap()
            .is_offline());
        let write = Route::parse("POST", "/v1/batches").unwrap();
        assert!(hub
            .request(&client, &write, None)
            .await
            .err()
            .unwrap()
            .is_offline());
    }

    #[tokio::test]
    async fn file_upload_requires_a_current_domain_grant() {
        let directory = tempfile::tempdir().unwrap();
        let (url, server) = test_hub::serve(vec![Reply::json(
            "GET /v1/access/me HTTP",
            200,
            SMALLER_SCOPE,
        )]);
        let hub = test_hub::hub(url, directory.path());
        let error = hub
            .ingest(
                &transport::client().unwrap(),
                &hub.stopped.child_token(),
                "school",
                serde_json::json!({"records": [{"raw_text": "Keep this on the desktop"}]}),
            )
            .await
            .unwrap_err();
        server.join().unwrap();
        assert_eq!(error.code, "forbidden");
    }

    #[tokio::test]
    async fn a_smaller_scope_or_auth_denial_removes_offline_data() {
        for last_probe in [
            Reply::json("GET /v1/access/me HTTP", 200, SMALLER_SCOPE),
            Reply::json("GET /v1/access/me HTTP", 401, "{}"),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let (url, server) = test_hub::serve(vec![
                Reply::json("GET /v1/access/me HTTP", 200, SCOPE),
                Reply::json("GET /v1/graph HTTP", 200, GRAPH),
                last_probe,
            ]);
            let hub = test_hub::hub(url, directory.path());
            let client = transport::client().unwrap();
            let route = Route::parse("GET", "/v1/graph").unwrap();
            assert!(!hub.request(&client, &route, None).await.unwrap().offline);
            let _ = hub.probe(&client).await;
            server.join().unwrap();
            assert!(hub
                .request(&client, &route, None)
                .await
                .err()
                .unwrap()
                .is_offline());
        }
    }
}
