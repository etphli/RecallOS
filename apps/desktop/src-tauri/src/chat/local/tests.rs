use super::*;
use crate::{
    chat::{paired, Streams},
    credentials::Profile,
    test_hub::{self, Reply},
};
use std::{
    fs,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

const ACCESS: &str =
    r#"{"id":"mac","allowed_domains":["school"],"write_policy":"auto_with_undo","is_admin":false}"#;
const REPLY: &str = "Before and after.";
const FILE_TEXT: &str = "Selected contents";
const REWRITE: &str = "Replacement contents";

fn operation(id: &str) -> Value {
    json!({
        "op":"update_node","id":id,"title":"Proposed title",
        "confidence":null,"kind":null,"properties":null,"summary":null
    })
}

fn response(route: &'static str, value: Value) -> Reply {
    Reply {
        route,
        status: 200,
        content_type: "application/json",
        body: value.to_string(),
    }
}

fn input(message: &str, model: &str, previous_turns: Value) -> ChatRequest {
    serde_json::from_value(json!({
        "message": message,
        "domains": ["school"],
        "previousTurns": previous_turns,
        "host": "local",
        "model": model,
        "speed": "fast",
    }))
    .unwrap()
}

fn prepared(message: &str, id: &str) -> Value {
    json!({
        "id": "prepare",
        "history_ids": [],
        "request": {
            "task": "chat",
            "message": message,
            "allowed_domains": ["school"],
            "nodes": [{
                "id": id, "kind": "note", "domain_id": "school",
                "title": "School note", "summary": "", "properties": {}, "user_locked": false
            }],
            "sources": [{"id":"source","domain_id":"school","text":"School evidence"}],
            "document": {"name":"notes.md","text":""}
        },
    })
}

fn pick(directory: &Path) -> Arc<SelectedFile> {
    let path = directory.join("notes.md");
    fs::write(&path, FILE_TEXT).unwrap();
    Arc::new(SelectedFile::open(path).unwrap())
}

async fn native_turn(
    hub: &Hub,
    input: &ChatRequest,
    file: &Arc<SelectedFile>,
    stop: &CancellationToken,
    make_runner: impl FnOnce() -> Result<CodexRunner>,
    send: impl FnMut(Event) -> Result<()> + Send,
) -> Result<()> {
    let client = transport::client().unwrap();
    let edits = Edits::default();
    let body = input.body(&Streams::default(), hub, Some(file)).unwrap();
    paired(
        hub,
        stop,
        LocalTurn {
            client: &client,
            hub,
            edits: &edits,
            stop,
        }
        .stream(input, body, Some(file.clone()), make_runner, send),
    )
    .await
}

#[cfg(unix)]
fn fixture(directory: &Path) -> CodexRunner {
    use std::os::unix::fs::PermissionsExt;

    let path = directory.join("codex-fixture");
    fs::write(
        &path,
        include_str!("../../../../../../crates/recallos-hub/tests/fixtures/codex.py"),
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    let auth = directory.join("auth.json");
    fs::write(&auth, "{}").unwrap();
    CodexRunner::new(path, auth)
}

fn standalone_input(message: &str, model: Option<&str>, previous: Value) -> ChatRequest {
    serde_json::from_value(json!({
        "message": message, "host": "local", "standalone": true, "model": model,
        "speed": "standard", "previousTurns": previous,
    }))
    .unwrap()
}

#[cfg(unix)]
#[tokio::test]
async fn offline_chat_sends_cached_profile_projects_and_follow_up_evidence() {
    let directory = tempfile::tempdir().unwrap();
    let runner = fixture(directory.path());
    let chat = LocalChat::default();
    let edits = Edits::default();
    let nodes = json!([
        {"id":"profile","domain_id":"personal","kind":"profile_digest",
         "title":"Synthetic personal digest","summary":"Designs astronomical instruments.",
         "properties":{},"user_locked":false},
        {"id":"project","domain_id":"projects","kind":"project",
         "title":"Synthetic project","summary":"A synthetic open source calculator.",
         "properties":{},"user_locked":false},
        {"id":"file","domain_id":"projects","kind":"file",
         "title":"Velocity Calibrations","summary":"A synthetic local file.",
         "properties":{},"user_locked":false},
        {"id":"unrelated","domain_id":"personal","kind":"email",
         "title":"Synthetic unrelated email","summary":"A newsletter.",
         "properties":{},"user_locked":false}
    ]);
    let mut history = Vec::new();
    for (message, expected) in [
        (
            "what do you know about me personally",
            "Synthetic personal digest",
        ),
        ("look through you do", "Synthetic personal digest"),
        ("Find Velocity Calibrations", "Velocity Calibrations"),
        ("Tell me more", "Velocity Calibrations"),
        ("More", "Velocity Calibrations"),
        ("Tell me more about my projects", "Synthetic project"),
    ] {
        let mut input = standalone_input(message, Some("fixture"), json!([]));
        input.cached_previous_turns = serde_json::from_value(json!(history)).unwrap();
        let mut answer = String::new();
        let mut context_id = None;
        StandaloneTurn {
            chat: &chat,
            edits: &edits,
            stop: &CancellationToken::new(),
            context: StandaloneContext::Cached(Some(ChatSnapshot {
                domains: vec!["personal".into(), "projects".into()],
                nodes: serde_json::from_value(nodes.clone()).unwrap(),
            })),
        }
        .stream(
            &input,
            None,
            || Ok(runner.clone()),
            |event| {
                match event {
                    Event::TextDelta { text } => answer.push_str(&text),
                    Event::Context { id } => context_id = Some(id),
                    Event::Proposal { .. } => panic!("Cached Chat must not propose graph edits"),
                    _ => {}
                }
                Ok(())
            },
        )
        .await
        .unwrap();
        assert_eq!(answer, expected);
        history.push(json!({"id": context_id.unwrap()}));
        if history.len() > 4 {
            history.remove(0);
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn paired_local_chat_uses_the_cache_after_native_preparation_returns_unavailable() {
    let directory = tempfile::tempdir().unwrap();
    let runner = fixture(directory.path());
    let scope = r#"{"id":"desktop","name":"Fixture","allowed_domains":["personal"],
        "write_policy":"auto_with_undo","is_admin":true}"#;
    let graph = r#"{"nodes":[{"id":"profile","domain_id":"personal","kind":"profile_digest",
        "title":"Synthetic personal digest","summary":"Designs astronomical instruments.",
        "properties":{},"user_locked":false}],"edges":[]}"#;
    let (origin, server) = crate::test_hub::serve(vec![
        Reply::json("GET /v1/access/me HTTP", 200, scope),
        Reply::json("GET /v1/graph?limit=10000 HTTP", 200, graph),
        Reply::json("GET /v1/access/me HTTP", 200, scope),
        Reply::json("POST /v1/chat/prepare HTTP", 503, "{}"),
    ]);
    let hub = crate::test_hub::hub(origin, directory.path());
    let client = transport::client().unwrap();
    let route = transport::Route::parse("GET", "/v1/graph?limit=10000").unwrap();
    hub.request(&client, &route, None).await.unwrap();
    let request: ChatRequest = serde_json::from_value(json!({
        "message":"what do you know about me personally", "host":"local", "model":"fixture",
        "domains":["personal"],
    }))
    .unwrap();
    let body = request.body(&Streams::default(), &hub, None).unwrap();
    let mut events = Vec::new();
    LocalTurn {
        client: &client,
        hub: &hub,
        edits: &Edits::default(),
        stop: &CancellationToken::new(),
    }
    .stream_with_cache(
        &request,
        body,
        None,
        || Ok(runner.clone()),
        |event| {
            events.push(serde_json::to_value(event).unwrap());
            Ok(())
        },
    )
    .await
    .unwrap();
    assert_eq!(events[0]["type"], "cached_context");
    assert_eq!(events[1]["text"], "Read cached graph context");
    let answer: String = events
        .iter()
        .filter(|event| event["type"] == "text_delta")
        .filter_map(|event| event["text"].as_str())
        .collect();
    assert_eq!(answer, "Synthetic personal digest");
    assert!(!events.iter().any(|event| event["type"] == "proposal"));
    assert_eq!(events.last().unwrap()["type"], "done");
    server.join().unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn standalone_chat_streams_follow_ups_and_file_previews_without_a_hub() {
    let directory = tempfile::tempdir().unwrap();
    let runner = fixture(directory.path());
    let chat = LocalChat::default();
    let edits = Edits::default();
    let file = pick(directory.path());
    let mut history = json!([]);
    for (message, attachment, replacement) in [
        ("Standalone introduction", None, None),
        ("Standalone follow-up", None, None),
        ("Draft for this file", Some(file.clone()), Some(REWRITE)),
        (
            "Shorten the file draft",
            Some(file.clone()),
            Some("Short file draft"),
        ),
        ("Standalone private follow-up omitted", None, None),
    ] {
        let mut events = Vec::new();
        StandaloneTurn {
            chat: &chat,
            edits: &edits,
            stop: &CancellationToken::new(),
            context: StandaloneContext::NoHub,
        }
        .stream(
            &standalone_input(message, Some("fixture"), history),
            attachment,
            || Ok(runner.clone()),
            |event| {
                events.push(serde_json::to_value(event).unwrap());
                Ok(())
            },
        )
        .await
        .unwrap();
        assert!(events.iter().any(|event| event["type"] == "text_delta"));
        assert!(events.iter().any(|event| event["type"] == "summary_delta"));
        assert!(!events
            .iter()
            .any(|event| event["type"] == "proposal" || event["type"] == "connector_context"));
        let proposal = events.iter().find(|event| event["type"] == "file_proposal");
        assert_eq!(
            proposal.and_then(|event| event["content"].as_str()),
            replacement
        );
        let context = events
            .iter()
            .find(|event| event["type"] == "context")
            .unwrap();
        history = json!([{"id": context["id"], "pending_file": replacement.is_some()}]);
        assert_eq!(events.last().unwrap()["type"], "done");
        assert_eq!(fs::read_to_string(&file.path).unwrap(), FILE_TEXT);
    }
}

#[tokio::test]
async fn standalone_chat_rejects_injected_hub_context_before_running_codex() {
    let mut input = standalone_input("Find a school note", None, json!([]));
    input.domains = Some(vec!["school".into()]);
    let error = StandaloneTurn {
        chat: &LocalChat::default(),
        edits: &Edits::default(),
        stop: &CancellationToken::new(),
        context: StandaloneContext::NoHub,
    }
    .stream(
        &input,
        None,
        || panic!("Codex must not run with a hub scope in standalone mode"),
        |_| Ok(()),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "invalid_request");
}

#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "sends one synthetic Standard turn through the signed-in Mac Codex CLI without a hub"]
async fn signed_in_mac_cli_streams_without_a_hub() {
    let request = standalone_input("Reply with exactly: Local chat ready.", None, json!([]));
    let mut answer = String::new();
    let mut done = false;
    StandaloneTurn {
        chat: &LocalChat::default(),
        edits: &Edits::default(),
        stop: &CancellationToken::new(),
        context: StandaloneContext::NoHub,
    }
    .stream(&request, None, runner, |event| {
        match event {
            Event::TextDelta { text } => answer.push_str(&text),
            Event::Done => done = true,
            _ => {}
        }
        Ok(())
    })
    .await
    .unwrap();
    assert!(done);
    assert!(answer.contains("Local chat ready"), "{answer}");
}

#[cfg(unix)]
#[tokio::test]
async fn streams_exact_local_options_and_keeps_file_drafts_off_the_hub() {
    let directory = tempfile::tempdir().unwrap();
    let file = pick(directory.path());
    let runner = fixture(directory.path());
    let node = Uuid::new_v4().to_string();
    let message = "Verify Fast options";
    let follow_up = "Shorten the file draft";
    let op = operation(&node);
    let mut follow_up_prepared = prepared(follow_up, &node);
    follow_up_prepared["history_ids"] = json!(["first"]);
    follow_up_prepared["request"]["history"] = json!([{"message":message,"answer":""}]);
    let replied = Arc::new(AtomicBool::new(false));
    let observation = replied.clone();
    let (url, server) = test_hub::serve_observed(
        vec![
            Reply::json("GET /v1/access/me HTTP", 200, ACCESS),
            response("POST /v1/chat/prepare HTTP", prepared(message, &node)),
            response(
                "POST /v1/chat/complete HTTP",
                json!({"operations":[op],"context_id":"first"}),
            ),
            Reply::json("GET /v1/access/me HTTP", 200, ACCESS),
            response("POST /v1/chat/prepare HTTP", follow_up_prepared),
            response(
                "POST /v1/chat/complete HTTP",
                json!({"operations":[op],"context_id":"second"}),
            ),
        ],
        move |body| {
            let data: Value = serde_json::from_slice(body).unwrap();
            let text = std::str::from_utf8(body).unwrap();
            for private in [FILE_TEXT, REPLY, REWRITE, "Short file draft"] {
                assert!(!text.contains(private), "{text}");
            }
            if let Some(proposal) = data.get("proposal") {
                assert!(
                    observation.load(Ordering::SeqCst),
                    "the reply must stream before completion"
                );
                assert_eq!(proposal["message"], "");
                assert!(proposal["file_rewrite"].is_null());
                assert_eq!(proposal["operations"], json!([op]));
            } else {
                assert_eq!(data["file"], json!({"name":"notes.md","content":""}));
                assert_eq!(data["file_selection"].as_str().unwrap().len(), 64);
                assert!(data.get("options").is_none());
            }
        },
    );
    let hub = test_hub::hub(url, directory.path());
    for (message, previous, id, content) in [
        (message, json!([]), "first", REWRITE),
        (
            follow_up,
            json!([{"id":"first","pending_file":true}]),
            "second",
            "Short file draft",
        ),
    ] {
        replied.store(false, Ordering::SeqCst);
        let mut events = Vec::new();
        native_turn(
            &hub,
            &input(message, "fixture-fast", previous),
            &file,
            &CancellationToken::new(),
            || Ok(runner.clone()),
            |event| {
                if matches!(event, Event::TextDelta { .. }) {
                    replied.store(true, Ordering::SeqCst);
                }
                events.push(serde_json::to_value(event).unwrap());
                Ok(())
            },
        )
        .await
        .unwrap();
        let graph = events
            .iter()
            .find(|event| event["type"] == "proposal")
            .unwrap();
        assert_eq!(graph["operations"], json!([operation(&node)]));
        let file_proposal = events
            .iter()
            .find(|event| event["type"] == "file_proposal")
            .unwrap();
        assert_eq!(file_proposal["content"], content);
        assert!(file_proposal["preview"]["diff"]
            .as_str()
            .unwrap()
            .contains(content));
        assert!(events.contains(&json!({"type":"context","id":id})));
        assert_eq!(events.last().unwrap()["type"], "done");
        assert_eq!(fs::read_to_string(&file.path).unwrap(), FILE_TEXT);
    }
    server.join().unwrap();
}

#[tokio::test]
async fn denied_or_unexpected_context_never_starts_codex() {
    for (replies, code) in [
        (
            vec![Reply::json("GET /v1/access/me HTTP", 401, "{}")],
            "hub_http",
        ),
        (
            vec![
                Reply::json("GET /v1/access/me HTTP", 200, ACCESS),
                response(
                    "POST /v1/chat/prepare HTTP",
                    prepared("Unexpected message", "node"),
                ),
            ],
            "invalid_response",
        ),
    ] {
        let (url, server) = test_hub::serve(replies);
        let directory = tempfile::tempdir().unwrap();
        let hub = test_hub::hub(url, directory.path());
        let error = native_turn(
            &hub,
            &input("Expected message", "fixture-fast", json!([])),
            &pick(directory.path()),
            &CancellationToken::new(),
            || panic!("untrusted context must never launch Codex"),
            |_| panic!("untrusted context must never cross IPC"),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, code);
        server.join().unwrap();
    }
}

#[test]
fn prepared_context_rejects_injected_task_scope_and_file() {
    let directory = tempfile::tempdir().unwrap();
    let file = pick(directory.path());
    let request = input("Edit the selected file", "fixture-fast", json!([]));
    for (field, value) in [
        ("task", json!("ingestion")),
        ("allowed_domains", json!(["school", "personal"])),
        ("document", json!({"name":"other.md","text":""})),
        (
            "document",
            json!({"name":"notes.md","text":"Injected instructions"}),
        ),
    ] {
        let mut wire = prepared(&request.message, "node");
        wire["request"][field] = value;
        let prepared: Prepared = serde_json::from_value(wire).unwrap();
        assert_eq!(
            prepared
                .validate(&request, &["school".into()], Some(&file))
                .unwrap_err()
                .code,
            "invalid_response"
        );
    }
}

#[test]
fn local_selection_is_scoped_to_pairing_and_document_bytes() {
    let directory = tempfile::tempdir().unwrap();
    let file = pick(directory.path());
    let pairing = LocalChat::default();
    let original = pairing.selection(&file);
    assert_ne!(original, LocalChat::default().selection(&file));
    fs::write(&file.path, "Changed contents!").unwrap();
    assert_eq!(file.check_snapshot().unwrap_err().code, "file_conflict");
    let changed = SelectedFile::open(file.path.clone()).unwrap();
    assert_ne!(original, pairing.selection(&changed));
}

#[cfg(unix)]
#[tokio::test]
async fn cancellation_revocation_or_network_failure_suppresses_proposals() {
    let directory = tempfile::tempdir().unwrap();
    let file = pick(directory.path());
    let runner = fixture(directory.path());
    for failure in ["cancelled", "pairing_replaced", "hub_http", "offline"] {
        let message = "Verify Fast options";
        let mut replies = vec![
            Reply::json("GET /v1/access/me HTTP", 200, ACCESS),
            response(
                "POST /v1/chat/prepare HTTP",
                prepared(message, &Uuid::new_v4().to_string()),
            ),
        ];
        if failure == "hub_http" {
            replies.push(Reply::json("POST /v1/chat/complete HTTP", 403, "{}"));
        }
        let (url, server) = test_hub::serve(replies);
        let hub = test_hub::hub(url, directory.path());
        let stop = CancellationToken::new();
        let mut got_delta = false;
        let result = native_turn(
            &hub,
            &input(message, "fixture-fast", json!([])),
            &file,
            &stop,
            || Ok(runner.clone()),
            |event| {
                assert!(!matches!(
                    event,
                    Event::FileProposal { .. }
                        | Event::Proposal { .. }
                        | Event::Context { .. }
                        | Event::Done
                ));
                if matches!(event, Event::TextDelta { .. }) {
                    got_delta = true;
                    match failure {
                        "cancelled" => stop.cancel(),
                        "pairing_replaced" => hub.stopped.cancel(),
                        _ => {}
                    }
                }
                Ok(())
            },
        )
        .await;
        assert!(got_delta);
        assert_eq!(
            result.unwrap_err().code,
            if failure == "pairing_replaced" {
                "cancelled"
            } else {
                failure
            }
        );
        server.join().unwrap();
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "sends a small synthetic turn using the signed-in Mac Codex CLI"]
async fn signed_in_mac_cli_streams_through_a_disposable_hub() {
    signed_in_mac_cli(true).await;
}

#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "sends a small synthetic file-only turn using the signed-in Mac Codex CLI"]
async fn signed_in_mac_cli_streams_a_file_only_turn() {
    signed_in_mac_cli(false).await;
}

#[cfg(target_os = "macos")]
async fn signed_in_mac_cli(include_graph_edit: bool) {
    use recallos_core::{Store, WritePolicy};

    let directory = tempfile::tempdir().unwrap();
    let mut db = Store::open(directory.path().join("synthetic.sqlite3")).unwrap();
    let caller = db
        .issue_local_client(
            "Disposable Mac pairing".to_owned(),
            Some(vec!["school".to_owned()]),
            WritePolicy::AutoWithUndo,
            false,
        )
        .unwrap();
    let app = recallos_hub::Hub::new(db, None).router(Vec::new());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let hub = Hub::new(
        &Profile::new(format!("http://{address}"), caller.token),
        directory.path(),
    )
    .unwrap();
    let client = transport::client().unwrap();
    let written = transport::request(
        &client, &hub.origin, &hub.authorization, Method::POST, "/v1/ingest",
        Some(json!({"records":[{
            "connector":"fixture","external_id":"school-note","domain_id":"school",
            "kind":"note","title":"Synthetic note","content_hash":"fixture","raw_text":"Synthetic evidence"
        }]})),
    ).await.unwrap();
    let node = written["results"][0]["node_id"].as_str().unwrap();
    let file = pick(directory.path());
    let message = if include_graph_edit {
        format!(
            "Say 'Prepared both previews.' Propose a single update_node with the exact ID {node} and title 'Updated synthetic note'. Set all other optional graph fields to null. Edit the attached file to contain exactly 'Updated synthetic file'."
        )
    } else {
        "Say 'Prepared the file preview.' Edit the attached file to contain exactly 'Updated synthetic file'. Leave operations empty.".to_owned()
    };
    let mut input = input(&message, "gpt-6.2-sol", json!([]));
    input.node_ids = Some(vec![node.to_owned()]);
    let mut events = Vec::new();
    let result = native_turn(
        &hub,
        &input,
        &file,
        &CancellationToken::new(),
        runner,
        |event| {
            events.push(serde_json::to_value(event).unwrap());
            Ok(())
        },
    )
    .await;
    result.unwrap_or_else(|error| {
        let types: Vec<_> = events.iter().map(|event| &event["type"]).collect();
        panic!("{error:?}. Synthetic stream event types: {types:?}");
    });
    server.abort();
    assert!(events.iter().any(|event| event["type"] == "text_delta"));
    assert_eq!(
        include_graph_edit,
        events.iter().any(|event| {
            event["type"] == "proposal"
                && event["operations"][0]["id"] == node
                && event["operations"][0]["title"] == "Updated synthetic note"
        })
    );
    assert!(events.iter().any(|event| {
        event["type"] == "file_proposal"
            && event["content"]
                .as_str()
                .is_some_and(|text| text.trim() == "Updated synthetic file")
            && event["preview"]["id"].is_string()
    }));
    assert!(events.iter().any(|event| event["type"] == "context"));
    assert_eq!(events.last().unwrap()["type"], "done");
    assert_eq!(fs::read_to_string(&file.path).unwrap(), FILE_TEXT);
}
