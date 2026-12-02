mod hub;
mod tools;

use std::{env, error::Error, net::SocketAddr};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::post,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use hub::{Hub, HubError};
use tools::Tool;

const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
const PROTOCOLS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26"];

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mode = env::args().nth(1).unwrap_or_else(|| "stdio".into());
    if matches!(mode.as_str(), "--help" | "-h") {
        println!(
            "recallos-mcp [stdio|http]\nReads RECALLOS_HUB_URL. Stdio uses RECALLOS_MCP_TOKEN. HTTP uses the request bearer and RECALLOS_MCP_BIND."
        );
        return Ok(());
    }

    let hub =
        Hub::new(&env::var("RECALLOS_HUB_URL").unwrap_or_else(|_| "http://127.0.0.1:8765".into()))?;
    match mode.as_str() {
        "stdio" => {
            let token = env::var("RECALLOS_MCP_TOKEN")
                .map_err(|_| "Set RECALLOS_MCP_TOKEN to a scoped hub token")?;
            let auth = HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|_| "Invalid MCP token")?;
            let auth = bearer(&auth).ok_or("Invalid MCP token")?;
            stdio(
                hub,
                auth,
                BufReader::new(tokio::io::stdin()),
                tokio::io::stdout(),
            )
            .await?;
        }
        "http" => {
            let bind: SocketAddr = env::var("RECALLOS_MCP_BIND")
                .unwrap_or_else(|_| "127.0.0.1:8766".into())
                .parse()?;
            if !bind.ip().is_loopback() {
                return Err("RECALLOS_MCP_BIND must be loopback. Use a TLS reverse proxy for remote clients.".into());
            }
            let listener = tokio::net::TcpListener::bind(bind).await?;
            eprintln!("RecallOS MCP listening on {}/mcp", listener.local_addr()?);
            axum::serve(listener, router(hub)).await?;
        }
        _ => return Err("Usage: recallos-mcp [stdio|http]".into()),
    }
    Ok(())
}

fn router(hub: Hub) -> Router {
    Router::new()
        .route("/mcp", post(http))
        .layer(DefaultBodyLimit::max(MAX_MESSAGE_BYTES))
        .layer(middleware::from_fn(check_origin))
        .with_state(hub)
}

async fn check_origin(request: Request, next: Next) -> Response {
    if request.headers().contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(request).await
}

fn bearer(value: &HeaderValue) -> Option<HeaderValue> {
    let (scheme, token) = value.to_str().ok()?.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer")
        || token.is_empty()
        || !token
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && byte != b',')
    {
        return None;
    }
    let mut canonical = HeaderValue::from_str(&format!("Bearer {token}")).ok()?;
    canonical.set_sensitive(true);
    Some(canonical)
}

async fn http(State(hub): State<Hub>, headers: HeaderMap, body: Bytes) -> Response {
    let mut credentials = headers.get_all(header::AUTHORIZATION).iter();
    let Some(auth) = credentials
        .next()
        .and_then(bearer)
        .filter(|_| credentials.next().is_none())
    else {
        return unauthorized();
    };
    let version = headers.get("mcp-protocol-version");
    if version.is_some_and(|value| {
        !value
            .to_str()
            .is_ok_and(|version| PROTOCOLS.contains(&version))
    }) {
        return (StatusCode::BAD_REQUEST, "Unsupported MCP-Protocol-Version").into_response();
    }
    if !headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(';')
                .next()
                .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
        })
    {
        return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
    }
    let mut accept = headers.get_all(header::ACCEPT).iter().peekable();
    let accepts_any = accept.peek().is_none();
    let accepted: Vec<_> = accept
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .collect();
    let accepts_json = accepts_any || accepts(&accepted, "application/json");
    let accepts_sse = accepts(&accepted, "text/event-stream");
    if !accepts_json && !accepts_sse {
        return StatusCode::NOT_ACCEPTABLE.into_response();
    }

    if let Err(error) = hub.authenticate(&auth).await {
        return auth_error(error);
    }
    let legacy_batch = version.is_none_or(|value| value == "2025-03-26");
    let result = process(&hub, &auth, &body, legacy_batch).await;
    let Some(result) = result else {
        return StatusCode::ACCEPTED.into_response();
    };
    let invalid_message = result["error"]["code"]
        .as_i64()
        .is_some_and(|code| matches!(code, -32700 | -32600));
    if invalid_message {
        return (StatusCode::BAD_REQUEST, Json(result)).into_response();
    }
    if accepts_json {
        return ([(header::CACHE_CONTROL, "no-store")], Json(result)).into_response();
    }
    (
        [
            (header::CONTENT_TYPE, "text/event-stream"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        format!("event: message\ndata: {result}\n\n"),
    )
        .into_response()
}

fn accepts(values: &[&str], requested: &str) -> bool {
    values.iter().any(|value| {
        let mut parts = value.split(';').map(str::trim);
        let Some(mime) = parts.next() else {
            return false;
        };
        let matches = mime.eq_ignore_ascii_case(requested)
            || mime == "*/*"
            || mime.strip_suffix("/*").is_some_and(|family| {
                requested
                    .split_once('/')
                    .is_some_and(|(kind, _)| family.eq_ignore_ascii_case(kind))
            });
        matches
            && parts.all(|param| {
                let Some((key, quality)) = param.split_once('=') else {
                    return true;
                };
                !key.trim().eq_ignore_ascii_case("q")
                    || quality
                        .trim()
                        .parse::<f32>()
                        .is_ok_and(|quality| quality > 0.0 && quality <= 1.0)
            })
    })
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Bearer realm=\"RecallOS\"")],
    )
        .into_response()
}

fn auth_error(error: HubError) -> Response {
    match error.0 {
        StatusCode::UNAUTHORIZED => unauthorized(),
        StatusCode::FORBIDDEN => StatusCode::FORBIDDEN.into_response(),
        _ => StatusCode::BAD_GATEWAY.into_response(),
    }
}

async fn stdio(
    hub: Hub,
    auth: HeaderValue,
    mut stdin: impl tokio::io::AsyncBufRead + Unpin,
    mut stdout: impl tokio::io::AsyncWrite + Unpin,
) -> Result<(), Box<dyn Error>> {
    hub.authenticate(&auth)
        .await
        .map_err(|error| error.message())?;
    let mut line = Vec::new();
    loop {
        line.clear();
        let count = (&mut stdin)
            .take(MAX_MESSAGE_BYTES as u64 + 1)
            .read_until(b'\n', &mut line)
            .await?;
        if count == 0 {
            break;
        }
        if count > MAX_MESSAGE_BYTES {
            return Err("MCP stdio message exceeded the input size limit".into());
        }
        if let Some(message) = process(&hub, &auth, &line, true).await {
            stdout.write_all(message.to_string().as_bytes()).await?;
            stdout.write_all(b"\n").await?;
            stdout.flush().await?;
        }
    }
    Ok(())
}

async fn process(hub: &Hub, auth: &HeaderValue, bytes: &[u8], legacy_batch: bool) -> Option<Value> {
    let Ok(message) = serde_json::from_slice(bytes) else {
        return Some(error(Value::Null, -32700, "Invalid JSON"));
    };
    if let Value::Array(batch) = message {
        if !legacy_batch || batch.is_empty() || batch.len() > 32 {
            return Some(error(Value::Null, -32600, "Invalid JSON-RPC batch"));
        }
        let mut replies = Vec::new();
        for message in batch {
            replies.extend(dispatch(hub, auth, message).await);
        }
        return (!replies.is_empty()).then_some(Value::Array(replies));
    }
    dispatch(hub, auth, message).await
}

async fn dispatch(hub: &Hub, auth: &HeaderValue, message: Value) -> Option<Value> {
    if message["jsonrpc"] != "2.0" {
        return Some(error(Value::Null, -32600, "Invalid JSON-RPC request"));
    }
    let id = message.get("id");
    let Some(method) = message["method"].as_str() else {
        if id.is_some_and(valid_id)
            && (message.get("result").is_some() ^ message.get("error").is_some())
        {
            return None;
        }
        return Some(error(Value::Null, -32600, "Invalid JSON-RPC request"));
    };
    let id = id?;
    if !valid_id(id) {
        return Some(error(
            Value::Null,
            -32600,
            "Request IDs must be strings or integers",
        ));
    }
    let id = id.clone();
    let params = message.get("params");
    if params.is_some_and(|params| !params.is_object()) {
        return Some(error(id, -32602, "Expected a parameters object"));
    }

    let result = match method {
        "initialize" => {
            let Some(version) = params.and_then(|params| params["protocolVersion"].as_str()) else {
                return Some(error(id, -32602, "A protocolVersion is required"));
            };
            json!({
                "protocolVersion": if PROTOCOLS.contains(&version) { version } else { PROTOCOLS[0] },
                "serverInfo": { "name": "recallos-mcp", "version": env!("CARGO_PKG_VERSION") },
                "capabilities": { "tools": { "listChanged": false } },
            })
        }
        "ping" => json!({}),
        "tools/list" => tools::list(),
        "tools/call" => {
            let Some(name) = params.and_then(|params| params["name"].as_str()) else {
                return Some(error(id, -32602, "A tool name is required"));
            };
            let args = params
                .and_then(|params| params.get("arguments"))
                .cloned()
                .unwrap_or_else(|| json!({}));
            let tool = match Tool::parse(name, args) {
                Ok(tool) => tool,
                Err("Unknown RecallOS tool.") => {
                    return Some(error(id, -32602, "Unknown RecallOS tool"));
                }
                Err(message) => return Some(success(id, tool_error(message))),
            };
            match hub.call(tool, auth).await {
                Ok(value) => json!({
                    "content": [{ "type": "text", "text": value.to_string() }],
                    "structuredContent": value,
                }),
                Err(failure) => tool_error(failure.message()),
            }
        }
        _ => return Some(error(id, -32601, "Method not found")),
    };
    Some(success(id, result))
}

fn valid_id(value: &Value) -> bool {
    value.is_string() || value.is_i64() || value.is_u64()
}

fn tool_error(message: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": message }], "isError": true })
}

fn success(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error(id: Value, code: i32, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

#[cfg(test)]
mod tests;
