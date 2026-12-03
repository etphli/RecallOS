use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::post,
};
use serde_json::{Value, json};

#[derive(Default)]
struct Observed {
    deny: bool,
    reject_once: bool,
    batches: Vec<Vec<Value>>,
    statuses: Vec<Value>,
    rotate_on_poll: Option<PathBuf>,
    rotated: bool,
    canvas_calls: usize,
}

type Shared = Arc<Mutex<Observed>>;

async fn worker(
    State(state): State<Shared>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let mut observed = state.lock().unwrap();
    let expected_token = if observed.rotated {
        "Bearer fixture-replaced-hub-token"
    } else {
        "Bearer fixture-hub-token"
    };
    if headers["authorization"] != expected_token {
        return (StatusCode::UNAUTHORIZED, Json(json!({})));
    }
    let result = match body["action"].as_str() {
        Some("poll") if observed.deny => return (StatusCode::FORBIDDEN, Json(json!({}))),
        Some("poll") => {
            if let Some(path) = observed.rotate_on_poll.take() {
                fs::write(path, "fixture-replaced-hub-token\n").unwrap();
                observed.rotated = true;
            }
            json!({"domain_id":"school","run_id":"run"})
        }
        Some("ingest") => {
            assert_eq!(body["run_id"], "run");
            let records = body["records"].as_array().unwrap();
            observed.batches.push(records.clone());
            if std::mem::take(&mut observed.reject_once) {
                return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({})));
            }
            let results = records.iter().map(|record| json!({
                "source_id": record["external_id"], "node_id": "fixture-node", "status": "created"
            })).collect::<Vec<_>>();
            json!({ "results": results })
        }
        Some("finish") => {
            assert_eq!(body["run_id"], "run");
            observed.statuses.push(body);
            json!({"acknowledged": true})
        }
        _ => panic!("unexpected worker request"),
    };
    (StatusCode::OK, Json(result))
}

#[tokio::test(flavor = "multi_thread")]
async fn posts_export_records_with_stable_keys_and_reports_hub_rejection() {
    let state = Arc::new(Mutex::new(Observed {
        reject_once: true,
        ..Default::default()
    }));
    let app = Router::new()
        .route("/v1/connectors/onenote/worker", post(worker))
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

    {
        let mut observed = state.lock().unwrap();
        observed.deny = false;
        observed.rotate_on_poll = Some(token_path);
    }
    let rotated = run();
    assert!(
        rotated.status.success(),
        "{}",
        String::from_utf8_lossy(&rotated.stderr)
    );
    assert_eq!(state.lock().unwrap().statuses[2]["status"], "connected");
}

#[tokio::test]
async fn keeps_provider_cooldown_after_hub_ingest_failure() {
    use axum::routing::get;
    use std::time::Duration;

    let observed = Arc::new(Mutex::new(Observed {
        reject_once: true,
        ..Default::default()
    }));
    let app = Router::new()
        .route("/v1/connectors/organato/worker", post(worker))
        .route(
            "/api/v1/subjects",
            get(|| async {
                Json(json!({"subjects":[{"id":"sample","displayName":"Fixture subject"}]}))
            }),
        )
        .route(
            "/api/v1/items",
            get(|| async { Json(json!({"items":[],"nextCursor":null})) }),
        )
        .route(
            "/api/v1/canvas/resources",
            get(|State(state): State<Shared>| async move {
                state.lock().unwrap().canvas_calls += 1;
                (StatusCode::TOO_MANY_REQUESTS, [("retry-after", "120")], "")
            }),
        )
        .with_state(observed.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let dir = tempfile::tempdir().unwrap();
    let hub_token = dir.path().join("hub-token");
    fs::write(&hub_token, "fixture-hub-token\n").unwrap();
    let provider_token = dir.path().join("provider-token");
    fs::write(&provider_token, "fixture-provider-token\n").unwrap();
    let config = serde_json::from_value(json!({
        "hub": format!("http://{address}"), "hub_token_file": hub_token,
        "domain":"school", "device":"fixture", "state_dir":dir.path().join("state"),
        "source":{"type":"organato","base":format!("http://{address}/api/v1"),"token_file":provider_token}
    })).unwrap();
    let task = tokio::spawn(async move { recallos_pi_browser_bridge::run(&config, false).await });
    let observation = tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            {
                let state = observed.lock().unwrap();
                if state.statuses.len() >= 2 {
                    break (
                        state.batches.len(),
                        state.canvas_calls,
                        state.statuses.clone(),
                    );
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    task.abort();
    let (batches, canvas_calls, statuses) = observation.expect("worker did not report both runs");
    assert_eq!(batches, 1);
    assert_eq!(canvas_calls, 1);
    assert!(
        statuses[0]["message"]
            .as_str()
            .unwrap()
            .contains("could not accept")
    );
    assert!(
        statuses[1]["message"]
            .as_str()
            .unwrap()
            .contains("rate limit")
    );
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn encrypted_hub_tokens_import_migrate_and_fail_closed() {
    use std::{
        io::Write,
        os::unix::fs::PermissionsExt,
        process::{Command, Stdio},
    };

    let observed = Shared::default();
    let app = Router::new()
        .route("/v1/connectors/onenote/worker", post(worker))
        .with_state(observed.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let dir = tempfile::tempdir().unwrap();
    let key = dir.path().join("host.key");
    let token = dir.path().join("token");
    let notes = dir.path().join("fixture.md");
    let config = dir.path().join("worker.json");
    fs::write(&notes, "# Sample note").unwrap();
    fs::write(
        &config,
        json!({
            "hub": format!("http://{address}"), "hub_token_file": token,
            "credential_key_file": key,
            "domain":"school", "device":"fixture", "state_dir":dir.path().join("state"),
            "source":{"type":"onenote_export","path":notes}
        })
        .to_string(),
    )
    .unwrap();

    let bridge = || Command::new(env!("CARGO_BIN_EXE_recallos-pi-browser-bridge"));
    let keygen = || {
        bridge()
            .arg("credential-keygen")
            .arg(&key)
            .output()
            .unwrap()
    };
    let migrate = || {
        bridge()
            .arg("credential-migrate")
            .arg(&config)
            .arg(&token)
            .output()
            .unwrap()
    };
    let run = || {
        bridge()
            .arg("run")
            .arg(&config)
            .arg("--once")
            .output()
            .unwrap()
    };
    let mode = |path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let assert_failed = |output: std::process::Output, reason| {
        assert!(!output.status.success());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains(reason), "{stderr}");
        assert!(!stderr.contains("fixture-hub-token"));
    };

    assert!(keygen().status.success());
    assert_eq!(mode(&key), 0o600);
    let key_bytes = fs::read(&key).unwrap();
    assert_eq!(key_bytes.len(), 32);
    assert!(!keygen().status.success());
    assert_eq!(fs::read(&key).unwrap(), key_bytes);

    let mut import = bridge()
        .arg("credential-import")
        .arg(&config)
        .arg(&token)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    import
        .stdin
        .take()
        .unwrap()
        .write_all(b"fixture-hub-token\n")
        .unwrap();
    let output = import.wait_with_output().unwrap();
    assert!(output.status.success());
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
    assert_eq!(mode(&token), 0o600);
    let original = fs::read(&token).unwrap();
    assert!(
        !original
            .windows(17)
            .any(|bytes| bytes == b"fixture-hub-token")
    );
    assert!(run().status.success());

    fs::write(&token, "fixture-hub-token\n").unwrap();
    assert_failed(run(), "invalid encrypted envelope");
    assert!(migrate().status.success());
    assert_eq!(mode(&token), 0o600);
    let migrated = fs::read(&token).unwrap();
    assert_ne!(migrated, original);
    assert!(migrate().status.success());
    assert_eq!(fs::read(&token).unwrap(), migrated);
    assert!(run().status.success());

    let mut tampered = migrated.clone();
    *tampered.last_mut().unwrap() ^= 1;
    fs::write(&token, &tampered).unwrap();
    assert_failed(run(), "Credential authentication failed");
    assert_failed(migrate(), "Credential authentication failed");
    assert_eq!(fs::read(&token).unwrap(), tampered);

    fs::write(&token, &migrated).unwrap();
    let mut wrong_key = key_bytes.clone();
    wrong_key[0] ^= 1;
    fs::write(&key, wrong_key).unwrap();
    assert_failed(run(), "Credential authentication failed");
    fs::write(&key, b"short").unwrap();
    assert_failed(run(), "32 raw bytes");
    fs::write(&key, &key_bytes).unwrap();
    fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).unwrap();
    assert_failed(run(), "mode 0600");
    fs::remove_file(&key).unwrap();
    assert_failed(run(), "missing or unreadable");
    assert_eq!(observed.lock().unwrap().batches.len(), 2);
}
