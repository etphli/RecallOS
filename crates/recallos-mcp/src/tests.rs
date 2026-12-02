use axum::{
    extract::{Path, Query},
    routing::get,
};
use reqwest::Client;
use serde_json::json;
use tokio::net::TcpListener;

use super::*;

const SCHOOL: &str = "019a0000-0000-7000-8000-000000000001";
const PERSONAL: &str = "019a0000-0000-7000-8000-000000000002";

fn token(headers: &HeaderMap) -> &str {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
}

async fn mock_hub() -> String {
    let routes = Router::new()
        .route(
            "/v1/access/me",
            get(|headers: HeaderMap| async move {
                match token(&headers) {
                    "Bearer school-read" | "Bearer school-propose" | "Bearer school-write" => {
                        Json(json!({ "id": "school" })).into_response()
                    }
                    _ => StatusCode::UNAUTHORIZED.into_response(),
                }
            }),
        )
        .route(
            "/v1/profile",
            get(
                |headers: HeaderMap,
                 Query(query): Query<std::collections::HashMap<String, String>>| async move {
                    assert_eq!(token(&headers), "Bearer school-read");
                    if query.get("domain").is_some_and(|domain| domain != "school") {
                        return StatusCode::FORBIDDEN.into_response();
                    }
                    Json(json!({ "nodes": [{"id": SCHOOL, "domain_id": "school"}] }))
                        .into_response()
                },
            ),
        )
        .route(
            "/v1/search",
            post(|headers: HeaderMap, Json(args): Json<Value>| async move {
                assert_eq!(token(&headers), "Bearer school-read");
                assert_eq!(args["query"], "Schedule");
                Json(json!({ "results": [{
                "node": { "id": SCHOOL, "title": "Schedule", "domain_id": "school" },
                "sources": [{"id": "visible"}],
            }] }))
            }),
        )
        .route(
            "/v1/nodes/{id}",
            get(|headers: HeaderMap, Path(id): Path<String>| async move {
                assert_eq!(token(&headers), "Bearer school-read");
                if id != SCHOOL {
                    return StatusCode::NOT_FOUND.into_response();
                }
                Json(json!({ "node": {"id": SCHOOL}, "nodes": [{"id": SCHOOL}], "edges": [] }))
                    .into_response()
            }),
        )
        .route(
            "/v1/batches",
            post(|headers: HeaderMap, Json(batch): Json<Value>| async move {
                assert_eq!(
                    batch,
                    json!({ "operations": [{
                "op": "create_node", "title": "New fact", "domain_id": "school", "kind": "note",
                "properties": {"confirmed": true}, "summary": "",
            }] })
                );
                match token(&headers) {
                    "Bearer school-propose" => (
                        StatusCode::ACCEPTED,
                        Json(json!({ "status": "proposed", "proposal_id": "p1" })),
                    )
                        .into_response(),
                    "Bearer school-write" => {
                        Json(json!({ "status": "applied", "batch_id": "b1" })).into_response()
                    }
                    "Bearer school-read" => StatusCode::FORBIDDEN.into_response(),
                    _ => StatusCode::UNAUTHORIZED.into_response(),
                }
            }),
        );
    launch(routes).await
}

async fn launch(routes: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, routes).await.unwrap();
    });
    format!("http://{addr}")
}

fn tool(name: &str, arguments: Value) -> Value {
    json!({
        "jsonrpc": "2.0", "id": 42, "method": "tools/call",
        "params": { "name": name, "arguments": arguments },
    })
}

#[tokio::test]
async fn streamable_http_authenticates_each_request_and_forwards_scoped_reads_and_edits() {
    let hub = mock_hub().await;
    let mcp = launch(router(Hub::new(&hub).unwrap())).await;
    let url = format!("{mcp}/mcp");
    let client = Client::new();
    let call = |token: &str, request: Value| {
        client
            .post(&url)
            .bearer_auth(token)
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2025-11-25")
            .json(&request)
    };
    let init = json!({
        "jsonrpc": "2.0", "id": "init", "method": "initialize",
        "params": { "protocolVersion": "2025-11-25", "capabilities": {},
            "clientInfo": { "name": "test", "version": "1" } },
    });
    assert_eq!(
        call("revoked", init.clone()).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call("school-read", init.clone())
            .header("origin", "https://example.invalid")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let response = call("school-read", init)
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(response["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(response["id"], "init");

    let visible = call("school-read", tool("recall_profile", json!({})))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(
        visible["result"]["structuredContent"]["nodes"][0]["id"],
        SCHOOL
    );
    let hidden = call(
        "school-read",
        tool("recall_profile", json!({ "domain": "personal" })),
    )
    .send()
    .await
    .unwrap()
    .json::<Value>()
    .await
    .unwrap();
    assert_eq!(hidden["result"]["isError"], true);
    let search = call(
        "school-read",
        tool("recall_search", json!({ "query": "Schedule" })),
    )
    .send()
    .await
    .unwrap()
    .json::<Value>()
    .await
    .unwrap();
    assert_eq!(
        search["result"]["structuredContent"]["results"][0]["sources"][0]["id"],
        "visible"
    );
    let entity = call(
        "school-read",
        tool("recall_entity", json!({ "id_or_query": "Schedule" })),
    )
    .send()
    .await
    .unwrap()
    .json::<Value>()
    .await
    .unwrap();
    assert_eq!(entity["result"]["structuredContent"]["node"]["id"], SCHOOL);
    let hidden = call(
        "school-read",
        tool("recall_entity", json!({ "id_or_query": PERSONAL })),
    )
    .send()
    .await
    .unwrap()
    .json::<Value>()
    .await
    .unwrap();
    assert_eq!(hidden["result"]["isError"], true);

    let write = tool(
        "recall_write_fact",
        json!({ "title": "New fact", "domain": "school", "kind": "note", "properties": {"confirmed": true} }),
    );
    let denied = call("school-read", write.clone())
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(denied["result"]["isError"], true);
    let proposed = call("school-propose", write.clone())
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(proposed["result"]["structuredContent"]["proposal_id"], "p1");
    let applied = call("school-write", write)
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(applied["result"]["structuredContent"]["batch_id"], "b1");

    let note = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
    assert_eq!(
        call("school-read", note).send().await.unwrap().status(),
        StatusCode::ACCEPTED
    );
    let sse = client
        .post(&url)
        .bearer_auth("school-read")
        .header("accept", "text/event-stream")
        .json(&json!({"jsonrpc":"2.0","id":7,"method":"tools/list"}))
        .send()
        .await
        .unwrap();
    assert_eq!(sse.headers()["content-type"], "text/event-stream");
    let body = sse.text().await.unwrap();
    let value: Value =
        serde_json::from_str(body.lines().nth(1).unwrap().strip_prefix("data: ").unwrap()).unwrap();
    assert_eq!(value["result"]["tools"].as_array().unwrap().len(), 5);
    assert_eq!(
        client.get(&url).send().await.unwrap().status(),
        StatusCode::METHOD_NOT_ALLOWED
    );
}

#[tokio::test]
async fn stdio_uses_newline_frames_and_suppresses_notification_replies() {
    let hub = Hub::new(&mock_hub().await).unwrap();
    let auth = HeaderValue::from_static("Bearer school-read");
    let input = format!(
        "{}\n{}\n{}\n",
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        tool("recall_profile", json!({})),
    );
    let mut output = Vec::new();
    stdio(hub, auth, input.as_bytes(), &mut output)
        .await
        .unwrap();
    let messages: Vec<Value> = std::str::from_utf8(&output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(
        messages[1]["result"]["structuredContent"]["nodes"][0]["id"],
        SCHOOL
    );
}
