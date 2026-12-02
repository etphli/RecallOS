use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use recallos_core::{Store, WritePolicy};
use recallos_hub::Hub;
use serde::Deserialize;
use serde_json::{Value, json};

const CATALOG: &str =
    include_str!("../../../apps/desktop/src/views/connectors/import-presets.json");

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Preset {
    id: String,
    name: String,
    category: String,
    format: String,
    example_path: PathBuf,
}

struct Harness {
    directory: tempfile::TempDir,
    hub: String,
    token_path: PathBuf,
    token: String,
    peer_token: String,
    client: reqwest::Client,
}

impl Harness {
    async fn start() -> Self {
        let mut store = Store::in_memory().unwrap();
        let worker = store
            .issue_local_client(
                "Fixture worker".into(),
                Some(vec!["school".into()]),
                WritePolicy::AutoWithUndo,
                true,
            )
            .unwrap();
        let peer = store
            .issue_local_client(
                "Fixture peer".into(),
                Some(vec!["projects".into()]),
                WritePolicy::ProposeOnly,
                false,
            )
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hub = format!("http://{}", listener.local_addr().unwrap());
        let router = Hub::new(store, None).router(vec![]);
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let directory = tempfile::tempdir().unwrap();
        let token_path = directory.path().join("token");
        fs::write(&token_path, &worker.token).unwrap();
        Self {
            directory,
            hub,
            token_path,
            token: worker.token,
            peer_token: peer.token,
            client: reqwest::Client::new(),
        }
    }

    fn setup(&self, provider: &str, export_path: &Path) -> (PathBuf, PathBuf) {
        let config_path = self.directory.path().join(format!("{provider}.json"));
        let state = self.directory.path().join(provider);
        let input = state.join(export_path);
        fs::create_dir_all(input.parent().unwrap()).unwrap();
        fs::write(
            &config_path,
            json!({
                "hub": self.hub,
                "hub_token_file": self.token_path,
                "domain": "school",
                "device": "fixture",
                "state_dir": state,
                "source": {"type": "provider_export", "provider": provider, "path": export_path}
            })
            .to_string(),
        )
        .unwrap();
        (config_path, input)
    }

    fn command(&self, config: &Path) -> Command {
        // Deliberately run with a working directory outside the state directory.
        let mut command = Command::new(env!("CARGO_BIN_EXE_recallos-pi-browser-bridge"));
        command
            .current_dir(self.directory.path())
            .arg("run")
            .arg(config);
        command
    }

    fn run(&self, config: &Path) -> Output {
        self.command(config).arg("--once").output().unwrap()
    }

    fn sync(&self, config: &Path, provider: &str) {
        let result = self.run(config);
        assert!(
            result.status.success(),
            "{provider}: {}",
            String::from_utf8_lossy(&result.stderr),
        );
        let output = String::from_utf8(result.stdout).unwrap();
        assert!(output.contains(&format!("{provider} sync acknowledged")));
    }

    async fn get(&self, endpoint: &str, token: &str) -> Value {
        self.client
            .get(format!("{}/v1/{endpoint}", self.hub))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn graph(&self) -> Vec<Value> {
        self.get("graph?domains=school", &self.token).await["nodes"]
            .as_array()
            .unwrap()
            .clone()
    }

    async fn source(&self, node: &Value) -> Value {
        let id = node["id"].as_str().unwrap();
        let neighborhood = self.get(&format!("nodes/{id}"), &self.token).await;
        let sources = neighborhood["sources"].as_array().unwrap();
        assert_eq!(sources.len(), 1);
        sources[0].clone()
    }
}

fn fixture(preset: &Preset, input: &Path, title: &str) -> (&'static str, &'static str) {
    let evidence = "Synthetic astronomy evidence";
    let kind = match preset.format.as_str() {
        "csv" => {
            let (id, title_field, description) = match preset.id.as_str() {
                "todoist" => {
                    fs::write(input, format!("TYPE,CONTENT,DESCRIPTION\r\nmeta,view_style,list\r\ntask,{title},{evidence}\r\n")).unwrap();
                    return ("task", evidence);
                }
                "asana" | "clickup" | "meistertask" => ("Task ID", "Task Name", "Description"),
                "jira" => ("Issue key", "Summary", "Description"),
                "gitlab" => ("ID", "Title", "Description"),
                "linear" | "youtrack" => ("Issue ID", "Summary", "Description"),
                "trello" => ("Card ID", "Card Name", "Card Description"),
                _ => ("ID", "Name", "Description"),
            };
            fs::write(input, format!("\u{feff}{id},{title_field},{description}\r\n123,{title},\"{evidence}, line one\r\nline two\"\r\n")).unwrap();
            if preset.category == "Tasks" {
                "task"
            } else {
                "note"
            }
        }
        "markdown" => {
            fs::create_dir_all(input.join("Nested")).unwrap();
            let extension = if preset.id == "simplenote" {
                "txt"
            } else {
                "md"
            };
            fs::write(
                input.join(format!("Nested/{title}.{extension}")),
                format!("# {title}\n\n{evidence}"),
            )
            .unwrap();
            "note"
        }
        "bookmarks" => {
            fs::write(input, format!(
                "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<DL><DT><A HREF=\"https://example.test/bookmark#top\">{title}</A>\n<DT><A HREF=\"javascript:bad()\">Ignore</A></DL>"
            )).unwrap();
            return ("note", "https://example.test/bookmark#top");
        }
        "ics" => {
            fs::write(input, format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:fixture-event\r\nDTSTART:20261126T090000Z\r\nSUMMARY:{title}\r\nDESCRIPTION:{evidence}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n")).unwrap();
            "event"
        }
        "opml" => {
            fs::write(input, format!(
                "<?xml version=\"1.0\"?><opml version=\"2.0\"><body><outline text=\"Science\"><outline type=\"rss\" text=\"{title}\" xmlUrl=\"https://example.test/rss\" description=\"{evidence}\"/></outline></body></opml>"
            )).unwrap();
            "note"
        }
        other => panic!("Missing fixture for {other}"),
    };
    (kind, evidence)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_named_preset_ingests_an_export_into_the_real_hub() {
    let harness = Harness::start().await;
    let presets: Vec<Preset> = serde_json::from_str(CATALOG).unwrap();
    assert_eq!(presets.len(), 50);
    let cases: Vec<_> = presets
        .iter()
        .map(|preset| {
            let title = format!("{} fixture", preset.name);
            let (config, input) = harness.setup(&preset.id, &preset.example_path);
            let (kind, evidence) = fixture(preset, &input, &title);
            harness.sync(&config, &preset.id);
            (preset, title, kind, evidence)
        })
        .collect();

    let overview = harness.get("connectors", &harness.token).await;
    let workers = overview["workers"].as_array().unwrap();
    let nodes = harness.graph().await;
    assert_eq!(workers.len(), cases.len());
    assert_eq!(nodes.len(), cases.len());
    for (preset, title, kind, evidence) in cases {
        let worker = workers
            .iter()
            .find(|worker| worker["connector"] == preset.id)
            .unwrap_or_else(|| panic!("worker missing for {}", preset.id));
        assert_eq!(worker["domain_id"], "school");
        assert_eq!(worker["last_run"]["status"], "connected");
        let node = nodes
            .iter()
            .find(|node| node["title"] == title)
            .unwrap_or_else(|| panic!("node missing for {}", preset.id));
        assert_eq!(node["kind"], kind);
        let source = harness.source(node).await;
        assert_eq!(source["connector"], preset.id);
        assert_eq!(source["device_id"], "fixture");
        assert_eq!(source["domain_hint"], "school");
        if preset.format == "bookmarks" {
            assert_eq!(source["raw_uri"], evidence);
        } else {
            assert!(source["raw_text"].as_str().unwrap().contains(evidence));
        }
    }
    let peer = harness.get("graph", &harness.peer_token).await;
    assert_eq!(peer["nodes"], json!([]));
    let peer = harness.get("connectors", &harness.peer_token).await;
    assert_eq!(peer["workers"], json!([]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn imported_instants_appear_in_their_utc_timeline_window() {
    let harness = Harness::start().await;
    for (provider, file, content, day, title) in [
        (
            "apple_calendar",
            "events.ics",
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:local-window\r\nSUMMARY:Sydney appointment\r\nDTSTART;TZID=Australia/Sydney:20260103T020000\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
            "2026-01-02",
            "Sydney appointment",
        ),
        (
            "clickup",
            "tasks.csv",
            "Task ID,Task Name,Due Date\n1,Deadline,1704067200000\n",
            "2024-01-01",
            "Deadline",
        ),
    ] {
        let (config, input) = harness.setup(provider, file.as_ref());
        fs::write(input, content).unwrap();
        harness.sync(&config, provider);
        let timeline = harness
            .get(
                &format!("timeline?domain=school&from_iso={day}&to_iso={day}"),
                &harness.token,
            )
            .await;
        let nodes = timeline["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0]["title"], title);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reimports_update_one_source_and_preserve_other_evidence() {
    let harness = Harness::start().await;
    let (config, input) = harness.setup("jira", Path::new("inbox/issues.csv"));
    fs::write(&input, "Issue key,Summary,Description\nPROJ-1,Original title,Original text\nPROJ-2,Omitted later,Preserved text\n").unwrap();
    harness.sync(&config, "jira");
    let original_nodes = harness.graph().await;
    let original = original_nodes
        .iter()
        .find(|node| node["title"] == "Original title")
        .unwrap();
    let original_source = harness.source(original).await;

    // A malformed later row must not commit earlier valid rows in the same export.
    fs::write(
        &input,
        "Issue key,Summary,Description\nPROJ-1,Incomplete update,Replacement text\nbroken,row\n",
    )
    .unwrap();
    assert!(!harness.run(&config).status.success());
    assert_eq!(harness.source(original).await, original_source);

    fs::write(
        &input,
        "Issue key,Summary,Description\nPROJ-1,Updated title,Replacement text\n",
    )
    .unwrap();
    harness.sync(&config, "jira");
    harness.sync(&config, "jira");
    let nodes = harness.graph().await;
    assert_eq!(nodes.len(), 2);
    assert!(nodes.iter().any(|node| node["title"] == "Omitted later"));
    let updated = nodes
        .iter()
        .find(|node| node["id"] == original["id"])
        .unwrap();
    let new_source = harness.source(updated).await;
    assert_eq!(new_source["id"], original_source["id"]);
    assert_eq!(new_source["external_id"], original_source["external_id"]);
    assert_ne!(new_source["content_hash"], original_source["content_hash"]);
    assert!(
        new_source["raw_text"]
            .as_str()
            .unwrap()
            .contains("Replacement text")
    );

    let (separate_config, separate_input) = harness.setup("jira", Path::new("inbox/other.csv"));
    fs::write(
        &separate_input,
        "Issue key,Summary\nPROJ-1,Unrelated workspace\n",
    )
    .unwrap();
    harness.sync(&separate_config, "jira");
    let nodes = harness.graph().await;
    assert_eq!(nodes.len(), 3);
    assert_eq!(harness.source(updated).await, new_source);

    let (unknown, _) = harness.setup("unknown-provider", Path::new("data.csv"));
    assert!(!harness.run(&unknown).status.success());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn continuous_worker_handles_sync_now_for_the_provider_id() {
    use std::{
        process::{Child, Stdio},
        time::Duration,
    };

    struct Process(Child);
    impl Drop for Process {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let harness = Harness::start().await;
    let (config, input) = harness.setup("obsidian", Path::new("inbox/notes.md"));
    fs::write(&input, "# Notes\n\nBefore queued sync").unwrap();
    let _worker = Process(
        harness
            .command(&config)
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );

    let node = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let overview = harness.get("connectors", &harness.token).await;
            if overview["workers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|worker| {
                    worker["connector"] == "obsidian"
                        && worker["online"] == true
                        && worker["last_run"]["status"] == "connected"
                })
            {
                break harness.graph().await.pop().unwrap();
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("first Obsidian import did not finish");

    let initial = harness.source(&node).await;
    let replacement = input.with_extension("tmp");
    fs::write(&replacement, "# Notes\n\nAfter queued sync").unwrap();
    fs::rename(replacement, input).unwrap();

    let response = harness
        .client
        .post(format!("{}/v1/connectors/obsidian/sync", harness.hub))
        .bearer_auth(&harness.token)
        .json(&json!({"device": "fixture"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::ACCEPTED);

    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let source = harness.source(&node).await;
            if source["content_hash"] != initial["content_hash"] {
                assert_eq!(source["id"], initial["id"]);
                assert_eq!(source["raw_text"], "# Notes\n\nAfter queued sync");
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("queued Obsidian sync did not update the source");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ambiguous_excel_export_reports_recovery_and_accepts_corrected_file() {
    let harness = Harness::start().await;
    let (config, input) = harness.setup("excel", Path::new("prices.csv"));
    let rows = "ID;Name;Price, incl. GST\r\n42;Ada;3,50\r\n";
    fs::write(&input, rows).unwrap();
    let failed = harness.run(&config);
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("sep=;"));
    let overview = harness.get("connectors", &harness.token).await;
    let last_run = &overview["workers"][0]["last_run"];
    assert_eq!(last_run["status"], "error");
    assert!(last_run["message"].as_str().unwrap().contains("sep=;"));
    assert!(harness.graph().await.is_empty());

    fs::write(&input, format!("sep=;\r\n{rows}")).unwrap();
    harness.sync(&config, "excel");
    let nodes = harness.graph().await;
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0]["title"], "Ada");
}
