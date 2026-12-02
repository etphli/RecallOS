use std::{
    fs,
    sync::{Arc, Mutex},
};

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::{get, post, put},
};
use serde_json::{Value, json};

#[derive(Default)]
struct Observed {
    deny: bool,
    reject_once: bool,
    batches: Vec<Vec<Value>>,
    statuses: Vec<Value>,
}

type Shared = Arc<Mutex<Observed>>;

async fn probe(State(state): State<Shared>, headers: HeaderMap) -> Json<Value> {
    assert_eq!(headers["authorization"], "Bearer fixture-hub-token");
    let domain = if state.lock().unwrap().deny {
        "personal"
    } else {
        "school"
    };
    Json(json!({"allowed_domains":[domain],"write_policy":"auto_with_undo"}))
}

async fn ingest(
    State(state): State<Shared>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    assert_eq!(headers["authorization"], "Bearer fixture-hub-token");
    let records = body["records"].as_array().unwrap();
    let mut observed = state.lock().unwrap();
    observed.batches.push(records.clone());
    if std::mem::take(&mut observed.reject_once) {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error":{"message":"fixture failure"}})),
        );
    }
    let results = records
        .iter()
        .map(|record| {
            json!({
                "source_id": record["external_id"], "node_id": "fixture-node", "status": "created"
            })
        })
        .collect::<Vec<_>>();
    (StatusCode::OK, Json(json!({ "results": results })))
}

async fn status(State(state): State<Shared>, Json(body): Json<Value>) -> Json<Value> {
    state.lock().unwrap().statuses.push(body.clone());
    Json(body)
}

#[tokio::test(flavor = "multi_thread")]
async fn posts_export_records_with_stable_keys_and_reports_hub_rejection() {
    let state = Arc::new(Mutex::new(Observed {
        reject_once: true,
        ..Default::default()
    }));
    let app = Router::new()
        .route("/v1/access/me", get(probe))
        .route("/v1/ingest", post(ingest))
        .route("/v1/connectors/onenote", put(status))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let dir = tempfile::tempdir().unwrap();
    let token_path = dir.path().join("token");
    fs::write(&token_path, "fixture-hub-token\n").unwrap();
    let notes_path = dir.path().join("fixture.md");
    fs::write(&notes_path, "# Sample note").unwrap();
    let config_path = dir.path().join("worker.json");
    fs::write(
        &config_path,
        json!({
            "hub": format!("http://{address}"), "hub_token_file": token_path,
            "domain":"school", "device":"fixture", "state_dir":dir.path().join("state"),
            "source":{"type":"onenote_export","path":notes_path,"import_id":"sample"}
        })
        .to_string(),
    )
    .unwrap();

    let run = || {
        std::process::Command::new(env!("CARGO_BIN_EXE_recallos-pi-browser-bridge"))
            .args(["run", config_path.to_str().unwrap(), "--once"])
            .output()
            .unwrap()
    };
    let first = run();
    assert!(!first.status.success());
    let second = run();
    let stderr = String::from_utf8_lossy(&second.stderr);
    assert!(second.status.success(), "{stderr}");
    assert!(!stderr.contains("fixture-hub-token"));

    {
        let mut observed = state.lock().unwrap();
        assert_eq!(observed.statuses[0]["status"], "error");
        assert_eq!(observed.statuses[1]["status"], "connected");
        assert_eq!(observed.batches[0], observed.batches[1]);
        let record = &observed.batches[0][0];
        assert_eq!(record["external_id"], "export:sample");
        assert_eq!(record["raw_text"], "# Sample note");
        assert_eq!(record["domain_id"], "school");
        assert_eq!(record["content_hash"].as_str().unwrap().len(), 64);
        observed.deny = true;
    }

    assert!(!run().status.success());
    assert_eq!(state.lock().unwrap().batches.len(), 2);
}
