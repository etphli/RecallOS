use reqwest::{header, Client, Method, Url};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{net::IpAddr, time::Duration};

const MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
const MAX_REQUEST_BYTES: usize = 16 * 1024 * 1024;

pub(crate) type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Serialize)]
pub(crate) struct Error {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
}

impl Error {
    pub fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            status: None,
        }
    }

    pub fn offline() -> Self {
        Self::new("offline", "The hub is unreachable.")
    }

    pub fn changed() -> Self {
        Self::new("connection_changed", "The hub connection changed.")
    }

    pub fn is_offline(&self) -> bool {
        self.code == "offline" && (self.status.is_none() || matches!(self.status, Some(502..=504)))
    }

    pub fn is_auth_denial(&self) -> bool {
        matches!(self.status, Some(401 | 403))
    }

    pub(crate) fn from_network(error: reqwest::Error) -> Self {
        if error.is_connect() || error.is_timeout() || error.is_body() {
            Self::offline()
        } else {
            Self::new(
                "hub_transport",
                "The hub returned an invalid HTTP response.",
            )
        }
    }
}

pub(crate) fn client() -> reqwest::Result<Client> {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .resolve_to_addrs(
            "localhost",
            &["127.0.0.1:0".parse().unwrap(), "[::1]:0".parse().unwrap()],
        )
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(8))
        .build()
}

pub(crate) fn hub_origin(input: &str) -> Result<Url> {
    let invalid_url = || {
        Error::new(
            "invalid_url",
            "Enter a hub origin, such as https://recallos.example.ts.net.",
        )
    };
    let url = Url::parse(input.trim()).map_err(|_| invalid_url())?;
    let host = url.host_str().ok_or_else(invalid_url)?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid_url());
    }

    let loopback = host == "localhost"
        || host
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    match url.scheme() {
        "https" => Ok(url),
        "http" if loopback => Ok(url),
        "http" => Err(Error::new("insecure_url", "A remote hub requires HTTPS.")),
        _ => Err(invalid_url()),
    }
}

pub(crate) fn bearer(token: &str) -> Result<header::HeaderValue> {
    if token.is_empty() || token.len() > 2048 || !token.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err(Error::new("invalid_token", "Enter a valid hub token."));
    }
    // A sensitive header is redacted even if a client request is debug-logged.
    let mut value = header::HeaderValue::from_str(&format!("Bearer {token}"))
        .map_err(|_| Error::new("invalid_token", "Enter a valid hub token."))?;
    value.set_sensitive(true);
    Ok(value)
}

pub(crate) struct Route<'a> {
    method: Method,
    path: &'a str,
    pub cacheable: bool,
}

impl<'a> Route<'a> {
    pub fn parse(method: &str, path: &'a str) -> Result<Self> {
        let invalid = || {
            Error::new(
                "invalid_route",
                "Use a supported RecallOS hub route and method.",
            )
        };
        if path.len() > 8192
            || path
                .bytes()
                .any(|byte| byte.is_ascii_control() || matches!(byte, b'#' | b'\\'))
        {
            return Err(invalid());
        }
        let route = path.split_once('?').map_or(path, |(route, _)| route);
        let parts: Vec<_> = route
            .strip_prefix("/v1/")
            .ok_or_else(invalid)?
            .split('/')
            .collect();
        if parts.iter().any(|part| {
            part.is_empty()
                || !part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        }) {
            return Err(invalid());
        }

        let method =
            Method::from_bytes(method.to_ascii_uppercase().as_bytes()).map_err(|_| invalid())?;
        let cacheable = match (&method, parts.as_slice()) {
            (
                &Method::GET,
                ["domains" | "graph" | "search" | "profile" | "timeline"]
                | ["nodes", _]
                | ["access", "me"],
            ) => true,
            (
                &Method::GET,
                ["clarifications" | "connectors" | "proposals"]
                | ["access", "clients" | "audit"]
                | ["ai", "status"],
            )
            | (
                &Method::POST,
                ["search" | "batches" | "domains"]
                | ["batches", "preview"]
                | ["batches", _, "revert"]
                | ["clarifications", _, "defer" | "resolve"]
                | ["connectors", _, "sync"]
                | ["proposals", _, "apply" | "reject"]
                | ["access", "clients"]
                | ["access", "clients", _, "rotate"],
            )
            | (
                &Method::PUT,
                ["connectors", _]
                | ["connectors", _, "settings" | "connection"]
                | ["access", "clients", _],
            )
            | (&Method::DELETE, ["access", "clients", _]) => false,
            _ => return Err(invalid()),
        };
        Ok(Self {
            method,
            path,
            cacheable,
        })
    }

    pub fn is_probe(&self) -> bool {
        self.method == Method::GET && self.path == "/v1/access/me"
    }

    pub fn cache_key(&self) -> &str {
        self.path
    }

    pub fn changes_graph_or_grants(&self) -> bool {
        let path = self.path.split('?').next().unwrap_or(self.path);
        self.method != Method::GET
            && self.path != "/v1/search"
            && self.path != "/v1/batches/preview"
            && !(path.starts_with("/v1/clarifications/") && path.ends_with("/defer"))
            && !(self.method == Method::POST
                && path.starts_with("/v1/access/clients/")
                && path.ends_with("/rotate"))
    }
}

pub(crate) async fn request(
    client: &Client,
    origin: &Url,
    authorization: &header::HeaderValue,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> Result<Value> {
    // Set the path and query on the configured origin without resolving a URL from IPC input.
    let mut url = origin.clone();
    let (path, query) = path
        .split_once('?')
        .map_or((path, None), |(path, query)| (path, Some(query)));
    url.set_path(path);
    url.set_query(query);
    let mut builder = client
        .request(method.clone(), url)
        .header(header::AUTHORIZATION, authorization.clone())
        .header(header::ACCEPT, "application/json");
    // A full graph can take longer to transfer than small API responses over a tunnel.
    if method == Method::GET && path == "/v1/graph" {
        builder = builder.timeout(Duration::from_secs(30));
    }
    if let Some(body) = body {
        if method == Method::GET {
            return Err(Error::new(
                "invalid_request",
                "GET requests do not accept a body.",
            ));
        }
        let bytes = serde_json::to_vec(&body)
            .map_err(|_| Error::new("invalid_request", "The request is not valid JSON."))?;
        if bytes.len() > MAX_REQUEST_BYTES {
            return Err(Error::new("body_too_large", "The request is too large."));
        }
        builder = builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(bytes);
    }

    let mut response = builder.send().await.map_err(Error::from_network)?;
    let status = response.status();
    if status == reqwest::StatusCode::NO_CONTENT {
        return Ok(Value::Null);
    }
    if !status.is_success() {
        return Err(http_error(response).await);
    }
    let body = response_bytes(&mut response, MAX_RESPONSE_BYTES).await?;
    serde_json::from_slice(&body)
        .map_err(|_| Error::new("invalid_response", "The hub returned invalid JSON."))
}

pub(crate) async fn http_error(mut response: reqwest::Response) -> Error {
    let status = response.status().as_u16();
    if matches!(status, 502..=504) {
        let mut error = Error::offline();
        error.status = Some(status);
        return error;
    }
    let error = response_bytes(&mut response, 64 * 1024)
        .await
        .ok()
        .and_then(|bytes| serde_json::from_slice::<HubError>(&bytes).ok())
        .map(|error| error.error);
    let (code, message) = error.map_or_else(
        || {
            (
                "hub_http".into(),
                format!("The hub returned HTTP {status}."),
            )
        },
        |details| (details.code, details.message),
    );
    Error {
        code,
        message,
        status: Some(status),
    }
}

async fn response_bytes(response: &mut reqwest::Response, max: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(Error::from_network)? {
        if bytes.len() + chunk.len() > max {
            return Err(Error::new(
                "response_too_large",
                "The hub response is too large.",
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[derive(Deserialize)]
struct HubError {
    error: HubErrorDetails,
}

#[derive(Deserialize)]
struct HubErrorDetails {
    code: String,
    message: String,
}

pub(crate) async fn hub_request(
    client: &Client,
    origin: &Url,
    authorization: &header::HeaderValue,
    route: &Route<'_>,
    body: Option<Value>,
) -> Result<Value> {
    request(
        client,
        origin,
        authorization,
        route.method.clone(),
        route.path,
        body,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn graph_download_can_outlast_the_default_request_timeout() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            thread,
        };

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = hub_origin(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() != 0 && line != "\r\n" {
                line.clear();
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n")
                .unwrap();
            thread::sleep(Duration::from_millis(350));
            stream.write_all(b"{}").unwrap();
        });
        let client = Client::builder()
            .timeout(Duration::from_millis(100))
            .build()
            .unwrap();
        let graph = request(
            &client,
            &origin,
            &bearer("test-token").unwrap(),
            Method::GET,
            "/v1/graph?limit=10000",
            None,
        )
        .await;
        server.join().unwrap();
        assert_eq!(graph.unwrap(), serde_json::json!({}));
    }

    #[test]
    fn restricts_origin_and_credential_transport() {
        for url in [
            "http://127.0.0.1:7431",
            "http://[::1]:7431",
            "http://localhost:9999",
            "https://recall.example.ts.net",
        ] {
            assert!(hub_origin(url).is_ok(), "{url}");
        }
        for url in [
            "http://192.168.1.20",
            "http://localhost.example.org",
            "https://secret@recall.example.ts.net",
            "https://recall.example.ts.net/v1",
            "file:///tmp/token",
            "https://recall.example.ts.net/?x=1",
        ] {
            assert!(hub_origin(url).is_err(), "{url}");
        }
        assert!(bearer("token\r\nHost: other").is_err());
        assert!(bearer("test-token").unwrap().is_sensitive());
    }

    #[test]
    fn routes_are_exact_and_ingest_cannot_be_called_from_the_renderer() {
        assert!(
            Route::parse("GET", "/v1/graph?domains=school%2Cprojects")
                .unwrap()
                .cacheable
        );
        assert!(!Route::parse("GET", "/v1/access/clients").unwrap().cacheable);
        let rotation = "/v1/access/clients/test-client/rotate";
        let route = Route::parse("POST", rotation).unwrap();
        assert!(!route.cacheable);
        assert!(!route.changes_graph_or_grants());
        for method in ["GET", "PUT", "DELETE"] {
            assert!(Route::parse(method, rotation).is_err());
        }
        assert!(!Route::parse("GET", "/v1/clarifications").unwrap().cacheable);
        let resolve = Route::parse("POST", "/v1/clarifications/test-node/resolve").unwrap();
        assert!(!resolve.cacheable);
        assert!(resolve.changes_graph_or_grants());
        let defer = Route::parse("POST", "/v1/clarifications/test-node/defer").unwrap();
        assert!(!defer.cacheable);
        assert!(!defer.changes_graph_or_grants());
        assert!(
            !Route::parse("POST", "/v1/batches/0123/revert")
                .unwrap()
                .cacheable
        );
        for path in [
            "//other.example/v1/graph",
            "https://other.example/v1/graph",
            "/v1/nodes/%2e%2e",
            "/v1/nodes/..",
            "/v1/nodes/%2f",
            "/v1/graph#fragment",
            "/v1/\\graph",
        ] {
            assert!(Route::parse("GET", path).is_err(), "{path}");
        }
        assert!(Route::parse("POST", "/v1/ingest").is_err());
        assert!(Route::parse("POST", "/v1/connectors/onenote/worker").is_err());
        assert!(
            !Route::parse("POST", "/v1/connectors/onenote/sync")
                .unwrap()
                .cacheable
        );
        assert!(
            !Route::parse("PUT", "/v1/connectors/onenote/settings")
                .unwrap()
                .cacheable
        );
        assert!(Route::parse("POST", "/v1/chat/stream").is_err());
    }
}
