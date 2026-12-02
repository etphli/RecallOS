use axum::{
    body::{to_bytes, Body},
    http::{Method, Request, StatusCode},
    Router,
};
use recallos_codex::CodexRunner;
use recallos_core::{Store, WritePolicy};
use recallos_hub::Hub;
use serde_json::{json, Value};
use tower::ServiceExt;

fn setup(codex: Option<CodexRunner>) -> (Router, String) {
    let mut db = Store::in_memory().unwrap();
    let admin = db
        .issue_local_client("owner".to_owned(), None, WritePolicy::AutoWithUndo, true)
        .unwrap();
    (Hub::new(db, codex).router(Vec::new()), admin.token)
}

#[tokio::test]
async fn startup_clarifications_persist_and_reconcile_across_clients() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("hub.sqlite");
    let mut db = Store::open(&path).unwrap();
    let owner = db
        .issue_local_client("desktop".into(), None, WritePolicy::AutoWithUndo, true)
        .unwrap();
    let peer = db
        .issue_local_client(
            "second desktop".into(),
            Some(vec!["school".into(), "projects".into()]),
            WritePolicy::AutoWithUndo,
            false,
        )
        .unwrap();
    let reader = db
        .issue_local_client("reader".into(), None, WritePolicy::ProposeOnly, false)
        .unwrap();
    let app = Hub::new(db, None).router(Vec::new());
    let list = "/v1/clarifications";
    let get = |token| request(&app, Method::GET, list, token, None, StatusCode::OK);
    assert_eq!(get(Some(&owner.token)).await["clarifications"], json!([]));
    request(
        &app,
        Method::GET,
        list,
        None,
        None,
        StatusCode::UNAUTHORIZED,
    )
    .await;
    request(
        &app,
        Method::GET,
        list,
        Some(&reader.token),
        None,
        StatusCode::FORBIDDEN,
    )
    .await;

    let mut records = json!([
        {"connector":"fixture","external_id":"ambiguous","domain_id":"school",
         "kind":"note","title":"Lab prototype","confidence":0.55,"content_hash":"a",
         "raw_text":"Private evidence from the export"},
        {"connector":"fixture","external_id":"ambiguous-private","domain_id":"personal",
         "kind":"note","title":"Personal fixture","confidence":0.65,"content_hash":"b"},
        {"connector":"fixture","external_id":"confident","domain_id":"school",
         "kind":"note","title":"At the threshold","confidence":0.70,"content_hash":"c"},
        {"connector":"fixture","external_id":"defer","domain_id":"school",
         "kind":"note","title":"Waiting on placement","confidence":0.60,"content_hash":"d"}
    ]);
    let ingest = request(
        &app,
        Method::POST,
        "/v1/ingest",
        Some(&owner.token),
        Some(json!({"records":records})),
        StatusCode::OK,
    )
    .await;
    let id = |index: usize| ingest["results"][index]["node_id"].as_str().unwrap();
    let scoped = get(Some(&peer.token)).await;
    let questions = scoped["clarifications"].as_array().unwrap();
    assert_eq!(questions.len(), 2);
    assert!(questions.iter().all(|q| q["domain_id"] == "school"));
    assert!(scoped["domains"]
        .as_array()
        .unwrap()
        .iter()
        .all(|d| d["id"] != "personal"));
    assert!(!scoped.to_string().contains("Private evidence"));
    let revision = |id: &str| {
        questions.iter().find(|q| q["node_id"] == id).unwrap()["revision"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let resolve = format!("{list}/{}/resolve", id(0));
    let skip_private = format!("{list}/{}/defer", id(1));
    let snooze = format!("{list}/{}/defer", id(3));
    request(
        &app,
        Method::GET,
        &format!("{list}?domains=personal"),
        Some(&peer.token),
        None,
        StatusCode::FORBIDDEN,
    )
    .await;
    request(
        &app,
        Method::POST,
        &skip_private,
        Some(&peer.token),
        Some(json!({"revision":"ignored","action":"skip"})),
        StatusCode::NOT_FOUND,
    )
    .await;
    request(
        &app,
        Method::POST,
        &resolve,
        Some(&peer.token),
        Some(json!({"revision":revision(id(0)),"domain_id":"personal"})),
        StatusCode::FORBIDDEN,
    )
    .await;

    records[0]["content_hash"] = json!("new-revision");
    request(
        &app,
        Method::POST,
        "/v1/ingest",
        Some(&owner.token),
        Some(json!({"records":[records[0]]})),
        StatusCode::OK,
    )
    .await;
    request(
        &app,
        Method::POST,
        &resolve,
        Some(&peer.token),
        Some(json!({"revision":revision(id(0)),"domain_id":"projects"})),
        StatusCode::CONFLICT,
    )
    .await;

    let updated = get(Some(&peer.token)).await;
    let updated_revision = updated["clarifications"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["node_id"] == id(0))
        .unwrap()["revision"]
        .as_str()
        .unwrap();
    let answer = json!({"revision":updated_revision,"domain_id":"projects"});
    let first = request(
        &app,
        Method::POST,
        &resolve,
        Some(&peer.token),
        Some(answer.clone()),
        StatusCode::OK,
    )
    .await;
    assert_eq!(first["changes"][0]["after"]["user_locked"], true);
    assert_eq!(first["changes"][0]["after"]["domain_id"], "projects");
    request(
        &app,
        Method::POST,
        &resolve,
        Some(&owner.token),
        Some(answer),
        StatusCode::CONFLICT,
    )
    .await;
    let snoozed = request(
        &app,
        Method::POST,
        &snooze,
        Some(&peer.token),
        Some(json!({"revision":revision(id(3)),"action":"snooze"})),
        StatusCode::OK,
    )
    .await;
    assert!(snoozed["snoozed_until"].is_string());
    let personal = get(Some(&owner.token)).await;
    let skip = request(
        &app,
        Method::POST,
        &skip_private,
        Some(&owner.token),
        Some(json!({"revision":personal["clarifications"][0]["revision"],"action":"skip"})),
        StatusCode::OK,
    )
    .await;
    assert_eq!(skip["snoozed_until"], Value::Null);
    assert_eq!(get(Some(&owner.token)).await["clarifications"], json!([]));
    drop(app);

    let app = Hub::new(Store::open(path).unwrap(), None).router(Vec::new());
    let after_restart = request(
        &app,
        Method::GET,
        list,
        Some(&owner.token),
        None,
        StatusCode::OK,
    )
    .await;
    assert_eq!(after_restart["clarifications"], json!([]));
    records[0]["content_hash"] = json!("after-answer");
    records[0]["title"] = json!("Changed title from the importer");
    records[1]["content_hash"] = json!("after-skip");
    request(
        &app,
        Method::POST,
        "/v1/ingest",
        Some(&owner.token),
        Some(json!({"records":[records[0],records[1]]})),
        StatusCode::OK,
    )
    .await;
    let node = request(
        &app,
        Method::GET,
        &format!("/v1/nodes/{}", id(0)),
        Some(&owner.token),
        None,
        StatusCode::OK,
    )
    .await;
    assert_eq!(node["node"]["title"], "Lab prototype");
    assert_eq!(node["node"]["domain_id"], "projects");
    assert_eq!(node["sources"][0]["domain_hint"], "school");
    let audit = request(
        &app,
        Method::GET,
        "/v1/access/audit",
        Some(&owner.token),
        None,
        StatusCode::OK,
    )
    .await;
    for (action, target) in [("resolve", id(0)), ("defer", id(3)), ("defer", id(1))] {
        assert!(audit["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(
                |event| event["tool_or_endpoint"] == format!("POST {list}/{{id}}/{action}")
                    && event["status"] == 200
                    && event["returned_node_ids"] == json!([target])
            ));
    }
    request(
        &app,
        Method::POST,
        &format!("/v1/batches/{}/revert", first["batch_id"].as_str().unwrap()),
        Some(&owner.token),
        None,
        StatusCode::OK,
    )
    .await;
    let reopened = request(
        &app,
        Method::GET,
        list,
        Some(&owner.token),
        None,
        StatusCode::OK,
    )
    .await;
    assert_eq!(reopened["clarifications"][0]["node_id"], id(0));
}

async fn request(
    app: &Router,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
    expected: StatusCode,
) -> Value {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    let body = match body {
        Some(body) => {
            request = request.header("content-type", "application/json");
            Body::from(body.to_string())
        }
        None => Body::empty(),
    };
    let response = app
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    assert_eq!(
        status,
        expected,
        "{}: {}",
        path,
        String::from_utf8_lossy(&bytes)
    );
    if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    }
}

#[tokio::test]
async fn restricts_reads_writes_and_access_audit() {
    let (app, admin) = setup(None);
    let created = request(
        &app,
        Method::POST,
        "/v1/access/clients",
        Some(&admin),
        Some(json!({
            "name":"school agent","allowed_domains":["school"],"write_policy":"none"
        })),
        StatusCode::CREATED,
    )
    .await;
    let reader = created["token"].as_str().unwrap();
    let client_id = created["client"]["id"].as_str().unwrap();
    let ingested = request(
        &app,
        Method::POST,
        "/v1/ingest",
        Some(&admin),
        Some(json!({
            "records":[
                {"connector":"fixture","external_id":"lesson","domain_id":"school",
                 "content_hash":"hash1","kind":"note","title":"Snow leopard"},
                {"connector":"fixture","external_id":"journal","domain_id":"personal",
                 "content_hash":"hash2","kind":"note","title":"Personal snow journal"}
            ]
        })),
        StatusCode::OK,
    )
    .await;
    let school = ingested["results"][0]["node_id"].as_str().unwrap();
    let personal = ingested["results"][1]["node_id"].as_str().unwrap();
    request(
        &app,
        Method::GET,
        "/v1/graph",
        None,
        None,
        StatusCode::UNAUTHORIZED,
    )
    .await;
    request(
        &app,
        Method::GET,
        &format!("/v1/nodes/{personal}?depth=3"),
        Some(reader),
        None,
        StatusCode::NOT_FOUND,
    )
    .await;
    request(
        &app,
        Method::GET,
        "/v1/search?q=snow&domains=personal",
        Some(reader),
        None,
        StatusCode::FORBIDDEN,
    )
    .await;
    let result = request(
        &app,
        Method::GET,
        "/v1/search?q=snow+leopard&limit=1&kinds=note",
        Some(reader),
        None,
        StatusCode::OK,
    )
    .await;
    assert_eq!(result["results"].as_array().unwrap().len(), 1);
    assert_eq!(result["results"][0]["node"]["id"], school);

    request(
        &app,
        Method::POST,
        "/v1/batches",
        Some(reader),
        Some(json!({
            "operations":[{"op":"update_node","id":school,"title":"No permission"}]
        })),
        StatusCode::FORBIDDEN,
    )
    .await;
    let events = request(
        &app,
        Method::GET,
        "/v1/access/audit?limit=50",
        Some(&admin),
        None,
        StatusCode::OK,
    )
    .await;
    let events = events["events"].as_array().unwrap();
    assert!(events.iter().any(|event| event["client_id"] == client_id
        && event["tool_or_endpoint"] == "GET /v1/search"
        && event["domains_accessed"] == json!(["school"])
        && event["returned_node_ids"] == json!([school])
        && event["status"] == 200));
    assert!(events
        .iter()
        .any(|event| event["client_id"] == client_id && event["status"] == 404));
    let text = serde_json::to_string(events).unwrap();
    assert!(!text.contains("snow leopard"));
    assert!(!text.contains(reader));

    request(
        &app,
        Method::DELETE,
        &format!("/v1/access/clients/{client_id}"),
        Some(&admin),
        None,
        StatusCode::NO_CONTENT,
    )
    .await;
    request(
        &app,
        Method::GET,
        "/v1/access/me",
        Some(reader),
        None,
        StatusCode::UNAUTHORIZED,
    )
    .await;
}

#[tokio::test]
async fn preview_apply_undo_and_connector_states_match_the_wire_contract() {
    let (app, admin) = setup(None);
    let mut edit = json!({"operations":[{"op":"create_node","domain_id":"school","kind":"note","title":"Command"}]});
    let preview = request(
        &app,
        Method::POST,
        "/v1/batches/preview",
        Some(&admin),
        Some(edit.clone()),
        StatusCode::OK,
    )
    .await;
    assert_eq!(preview["status"], "preview");
    let id = preview["changes"][0]["id"].as_str().unwrap();
    let path = format!("/v1/nodes/{id}");
    request(
        &app,
        Method::GET,
        &path,
        Some(&admin),
        None,
        StatusCode::NOT_FOUND,
    )
    .await;
    edit["preview_token"] = preview["preview_token"].clone();
    let applied = request(
        &app,
        Method::POST,
        "/v1/batches",
        Some(&admin),
        Some(edit.clone()),
        StatusCode::OK,
    )
    .await;
    assert_eq!(applied["changes"], preview["changes"]);
    request(
        &app,
        Method::POST,
        "/v1/batches",
        Some(&admin),
        Some(edit),
        StatusCode::CONFLICT,
    )
    .await;
    let status = request(
        &app,
        Method::PUT,
        "/v1/connectors/outlook",
        Some(&admin),
        Some(json!({
            "domain_id":"school","status":"needs_reauth","message":"Sign in again"
        })),
        StatusCode::OK,
    )
    .await;
    assert_eq!(status["status"], "needs_reauth");
    let result = request(
        &app,
        Method::GET,
        "/v1/connectors",
        Some(&admin),
        None,
        StatusCode::OK,
    )
    .await;
    assert_eq!(status, result["connectors"][0]);
    request(
        &app,
        Method::POST,
        &format!(
            "/v1/batches/{}/revert",
            applied["batch_id"].as_str().unwrap()
        ),
        Some(&admin),
        None,
        StatusCode::OK,
    )
    .await;
    request(
        &app,
        Method::GET,
        &path,
        Some(&admin),
        None,
        StatusCode::NOT_FOUND,
    )
    .await;
}

#[tokio::test]
async fn chat_rejects_invalid_filenames_and_scope_before_inference() {
    let (app, admin) = setup(Some(CodexRunner::new(
        "unused-test-binary",
        "unused-test-auth",
    )));
    let reader = request(
        &app,
        Method::POST,
        "/v1/access/clients",
        Some(&admin),
        Some(json!({
            "name":"school agent","allowed_domains":["school"],"write_policy":"none"
        })),
        StatusCode::CREATED,
    )
    .await;
    let reader = reader["token"].as_str().unwrap();
    request(
        &app,
        Method::POST,
        "/v1/chat/stream",
        Some(reader),
        Some(json!({
            "message":"Summarize","domains":["personal"]
        })),
        StatusCode::FORBIDDEN,
    )
    .await;
    request(
        &app,
        Method::POST,
        "/v1/chat/stream",
        Some(reader),
        Some(json!({
            "message":"Edit","file":{"name":"../notes.md","content":"example"}
        })),
        StatusCode::BAD_REQUEST,
    )
    .await;
    let (disabled, token) = setup(None);
    request(
        &disabled,
        Method::POST,
        "/v1/chat/stream",
        Some(&token),
        Some(json!({
            "message":"Hello"
        })),
        StatusCode::SERVICE_UNAVAILABLE,
    )
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn streams_scoped_chat_and_file_proposals_without_applying_them() {
    use std::{fs, os::unix::fs::PermissionsExt, time::Duration};

    let workspace = tempfile::tempdir().unwrap();
    let binary = workspace.path().join("codex");
    let auth = workspace.path().join("auth.json");
    fs::write(&binary, include_str!("fixtures/codex.py")).unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(&auth, "{}").unwrap();
    let (app, token) = setup(Some(
        CodexRunner::new(binary, auth).with_timeout(Duration::from_secs(10)),
    ));
    let records = request(&app, Method::POST, "/v1/ingest", Some(&token), Some(json!({
        "records":[
            {"connector":"fixture","external_id":"school","domain_id":"school","kind":"note",
             "title":"School note","content_hash":"one","raw_text":"School evidence"},
            {"connector":"fixture","external_id":"personal","domain_id":"personal","kind":"note",
             "title":"Personal note","content_hash":"two","raw_text":"Personal evidence",
             "links":[{"target":{"external_id":"school"},"relation":"RELATED_TO"}]}
        ]
    })), StatusCode::OK).await;
    let school_id = records["results"][0]["node_id"].as_str().unwrap();
    let chat = Request::post("/v1/chat/stream")
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(
            json!({
                "message":"Propose updates",
                "node_ids":[school_id],
                "domains":["school"],
                "file":{"name":"notes.md","content":"Selected contents"}
            })
            .to_string(),
        ))
        .unwrap();
    let response = app.clone().oneshot(chat).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    let bytes = tokio::time::timeout(
        Duration::from_secs(20),
        to_bytes(response.into_body(), 128 * 1024),
    )
    .await
    .unwrap()
    .unwrap();
    let stream = std::str::from_utf8(&bytes).unwrap();
    let events: Vec<Value> = stream
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .map(|data| serde_json::from_str(data).unwrap())
        .collect();
    assert!(!stream.contains("Private reasoning"));
    assert!(!stream.contains("Personal"));
    assert_eq!(events.last().unwrap()["type"], "done", "{stream}");
    assert!(events
        .iter()
        .any(|event| event["type"] == "summary_delta" && event["text"] == "Reviewing one note"));
    assert_eq!(
        events
            .iter()
            .filter(|event| event["type"] == "text_delta")
            .map(|event| event["text"].as_str().unwrap())
            .collect::<String>(),
        "Before and after."
    );
    assert!(events.iter().any(|event| event["type"] == "proposal"
        && event["operations"][0]["id"] == school_id
        && event["operations"][0]["title"] == "Proposed title"));
    assert!(events.iter().any(|event| event
        == &json!({
            "type":"file_proposal","name":"notes.md","content":"Replacement contents"
        })));
    let after = request(
        &app,
        Method::GET,
        &format!("/v1/nodes/{school_id}"),
        Some(&token),
        None,
        StatusCode::OK,
    )
    .await;
    assert_eq!(after["node"]["title"], "School note");
    assert!(!workspace.path().join("notes.md").exists());
}
