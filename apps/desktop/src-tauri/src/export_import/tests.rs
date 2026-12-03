use super::*;
use crate::credentials::Profile;
use axum::{extract::Request, http::StatusCode, middleware, response::IntoResponse};
use recallos_connectors::provider_exports::ExportFormat;
use recallos_core::{IssuedClient, Store, WritePolicy};
use serde_json::Value;
use std::sync::atomic::{AtomicUsize, Ordering};

const TASKS: &str = include_str!("fixtures/tasks.csv");

struct TestHub {
    client: Client,
    origin: String,
    server: tokio::task::JoinHandle<()>,
    data: tempfile::TempDir,
}

impl TestHub {
    async fn start(db: Store, faults: Faults) -> Self {
        let app = recallos_hub::Hub::new(db, None).router(vec![]);
        let calls = Arc::new(AtomicUsize::new(0));
        let app = app.layer(middleware::from_fn(
            move |request: Request, next: middleware::Next| {
                let ingest = request.uri().path() == "/v1/ingest";
                let attempt = ingest.then(|| calls.fetch_add(1, Ordering::SeqCst));
                async move {
                    match (faults, attempt) {
                        (Faults::LoseFirstAcknowledgement, Some(0)) => {
                            let response = next.run(request).await;
                            assert_eq!(response.status(), StatusCode::OK);
                            StatusCode::BAD_GATEWAY.into_response()
                        }
                        (Faults::StopAfterFirstBatch, Some(1..=2)) => {
                            StatusCode::SERVICE_UNAVAILABLE.into_response()
                        }
                        _ => next.run(request).await,
                    }
                }
            },
        ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            client: transport::client().unwrap(),
            origin,
            server,
            data: tempfile::tempdir().unwrap(),
        }
    }

    fn pair(&self, issued: &IssuedClient, dir: &str, domain: &str) -> (Hub, ImportRequest) {
        let data = self.data.path().join(dir);
        std::fs::create_dir(&data).unwrap();
        let profile = Profile::new(self.origin.clone(), issued.token.clone());
        let hub = Hub::new(&profile, &data).unwrap();
        let request = ImportRequest {
            provider: "jira".into(),
            domain_id: domain.into(),
            client_id: issued.client.id.clone(),
            hub_url: self.origin.clone(),
        };
        (hub, request)
    }

    async fn nodes(&self, hub: &Hub) -> Vec<Value> {
        let route = Route::parse("GET", "/v1/graph").unwrap();
        hub.request(&self.client, &route, None).await.unwrap().data["nodes"]
            .as_array()
            .unwrap()
            .clone()
    }
}

impl Drop for TestHub {
    fn drop(&mut self) {
        self.server.abort();
    }
}

#[derive(Clone, Copy)]
enum Faults {
    None,
    LoseFirstAcknowledgement,
    StopAfterFirstBatch,
}

fn writer(db: &mut Store, domains: &[&str], name: &str) -> IssuedClient {
    db.issue_local_client(
        name.into(),
        Some(domains.iter().map(|domain| (*domain).to_owned()).collect()),
        WritePolicy::AutoWithUndo,
        false,
    )
    .unwrap()
}

fn prepare(request: &ImportRequest, path: &Path) -> PreparedImport {
    PreparedImport::read(
        ExportPreset::find(&request.provider).unwrap(),
        path,
        &request.import_scope(Uuid::nil()),
    )
    .unwrap()
}

async fn import(
    server: &TestHub,
    hub: &Hub,
    request: &ImportRequest,
    path: &Path,
) -> Result<ImportSummary> {
    prepare(request, path)
        .confirm(&server.client, hub, request, async |_| true)
        .await?
        .unwrap()
        .upload()
        .await
}

#[test]
fn every_preset_reads_its_single_file_format() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/export_import/fixtures");
    let roster: Vec<Value> = serde_json::from_str(include_str!(
        "../../../src/views/connectors/import-presets.json"
    ))
    .unwrap();
    assert_eq!(roster.len(), 50);
    let scope = Scope {
        domain: "school".into(),
        device: "desktop-fixture".into(),
    };

    for entry in roster {
        let id = entry["id"].as_str().unwrap();
        let preset = ProviderPreset::find(id).unwrap();
        let file = match preset.format {
            ExportFormat::Csv => "tasks.csv",
            ExportFormat::Markdown => "notes.md",
            ExportFormat::Bookmarks => "bookmarks.html",
            ExportFormat::Ics => "calendar.ics",
            ExportFormat::Opml => "feeds.opml",
        };
        let path = fixture.join(file);
        let prepared = PreparedImport::read(ExportPreset::Catalog(preset), &path, &scope)
            .unwrap_or_else(|error| panic!("{id}: {error:?}"));
        let expected = if matches!(preset.format, ExportFormat::Csv | ExportFormat::Bookmarks) {
            2
        } else {
            1
        };
        assert_eq!(prepared.records.len(), expected, "{id}");

        for record in prepared.records {
            assert_eq!(record.connector, id);
            assert_eq!(record.domain_id, "school");
            if preset.format == ExportFormat::Markdown {
                assert_eq!(record.title, "notes");
            }
            assert!(!serde_json::to_string(&record)
                .unwrap()
                .contains(&*fixture.to_string_lossy()));
        }
    }
}

#[test]
fn rejects_oversized_files_and_directories() {
    let dir = tempfile::tempdir().unwrap();
    let scope = Scope {
        domain: "school".into(),
        device: "desktop-fixture".into(),
    };
    let preset = ProviderPreset::find("obsidian").unwrap();
    let path = dir.path().join("folder.md");
    std::fs::create_dir(&path).unwrap();
    let error = PreparedImport::read(ExportPreset::Catalog(preset), &path, &scope)
        .err()
        .unwrap();
    assert_eq!(error.code, "export_file");

    let path = dir.path().join("too-big.md");
    std::fs::File::create(&path)
        .unwrap()
        .set_len((MAX_EXPORT_BYTES + 1) as u64)
        .unwrap();
    let error = PreparedImport::read(ExportPreset::Catalog(preset), &path, &scope)
        .err()
        .unwrap();
    assert_eq!(error.code, "export_limit");
}

#[test]
fn plans_batches_by_serialized_size_and_checks_every_record_upfront() {
    let scope = Scope {
        domain: "school".into(),
        device: "desktop-fixture".into(),
    };
    let mut record = IngestedRecord::new("jira", "test", &scope, "task", "Test");
    record.raw_text = "\\".repeat(128 * 1024);
    let mut records = vec![record.clone(); 20];
    let batches = plan_batches(&records).unwrap();
    assert_eq!(batches.first().unwrap().start, 0);
    assert_eq!(batches.last().unwrap().end, records.len());
    assert!(batches.len() > 1);
    assert!(batches.iter().all(|batch| {
        serde_json::to_vec(&json!({ "records": &records[batch.clone()] }))
            .unwrap()
            .len()
            <= BATCH_BYTES
    }));

    record
        .metadata
        .insert("oversized".into(), "x".repeat(BATCH_BYTES).into());
    records.push(record);
    assert_eq!(plan_batches(&records).unwrap_err().code, "export_limit");
}

#[tokio::test]
async fn confirms_and_imports_only_to_the_selected_identity_and_domain() {
    let mut db = Store::in_memory().unwrap();
    let first = writer(&mut db, &["school", "personal"], "first desktop");
    let second = writer(&mut db, &["school"], "second desktop");
    let admin = db
        .issue_local_client("admin".into(), None, WritePolicy::AutoWithUndo, true)
        .unwrap();
    let server = TestHub::start(db, Faults::None).await;
    let (hub, mut request) = server.pair(&first, "first", "school");
    let path = server.data.path().join("export.csv");
    std::fs::write(&path, TASKS).unwrap();

    let cancelled = prepare(&request, &path)
        .confirm(&server.client, &hub, &request, async |message| {
            assert!(message.contains("2 records"));
            assert!(message.contains("export.csv"));
            assert!(message.contains("Jira"));
            assert!(message.contains("School"));
            assert!(message.contains(&server.origin));
            assert!(!message.contains("private detail"));
            assert!(!message.contains(&*server.data.path().to_string_lossy()));
            false
        })
        .await
        .unwrap();
    assert!(cancelled.is_none());
    assert!(server.nodes(&hub).await.is_empty());

    let (different_hub, mut different_request) = server.pair(&second, "second", "school");
    assert_eq!(
        request
            .check_access(&server.client, &different_hub)
            .await
            .unwrap_err()
            .code,
        "connection_changed"
    );
    different_request.domain_id = "personal".into();
    assert_eq!(
        different_request
            .check_access(&server.client, &different_hub)
            .await
            .unwrap_err()
            .code,
        "forbidden"
    );
    different_request.domain_id = "school".into();

    let before_switch = prepare(&request, &path)
        .confirm(&server.client, &hub, &request, async |_| true)
        .await
        .unwrap()
        .unwrap();
    hub.stopped.cancel();
    assert_eq!(
        before_switch.upload().await.unwrap_err().code,
        "connection_changed"
    );

    // Re-pairing the same client preserves identity. Another credential gets its own records.
    let (hub, _) = server.pair(&first, "first-repaired", "school");
    assert!(server.nodes(&hub).await.is_empty());
    assert_eq!(
        import(&server, &hub, &request, &path)
            .await
            .unwrap()
            .confirmed,
        2
    );
    let original = server.nodes(&hub).await;
    assert_eq!(original.len(), 2);
    assert_eq!(
        import(&server, &hub, &request, &path)
            .await
            .unwrap()
            .confirmed,
        2
    );
    assert_eq!(server.nodes(&hub).await, original);

    std::fs::write(
        &path,
        TASKS.replace("Review import plan", "Review final plan"),
    )
    .unwrap();
    import(&server, &hub, &request, &path).await.unwrap();
    let updated = server.nodes(&hub).await;
    assert_eq!(updated.len(), 2);
    let old_id = &original
        .iter()
        .find(|node| node["title"] == "Review import plan")
        .unwrap()["id"];
    assert!(updated
        .iter()
        .any(|node| node["id"] == *old_id && node["title"] == "Review final plan"));

    let another_file = server.data.path().join("another.csv");
    std::fs::write(&another_file, TASKS).unwrap();
    import(&server, &hub, &request, &another_file)
        .await
        .unwrap();
    assert_eq!(server.nodes(&hub).await.len(), 4);

    request.domain_id = "personal".into();
    import(&server, &hub, &request, &path).await.unwrap();
    let all = server.nodes(&hub).await;
    assert_eq!(
        all.iter()
            .filter(|node| node["domain_id"] == "school")
            .count(),
        4
    );
    assert_eq!(
        all.iter()
            .filter(|node| node["domain_id"] == "personal")
            .count(),
        2
    );

    import(&server, &different_hub, &different_request, &path)
        .await
        .unwrap();
    assert_eq!(server.nodes(&different_hub).await.len(), 6);

    let before_grant_change = prepare(&request, &path)
        .confirm(&server.client, &hub, &request, async |_| true)
        .await
        .unwrap()
        .unwrap();
    let (admin_hub, _) = server.pair(&admin, "admin", "personal");
    let path = format!("/v1/access/clients/{}", first.client.id);
    let route = Route::parse("PUT", &path).unwrap();
    admin_hub.request(&server.client, &route, Some(json!({
        "name": first.client.name, "allowed_domains": ["school"], "write_policy": "auto_with_undo"
    }))).await.unwrap();
    let error = before_grant_change.upload().await.unwrap_err();
    assert_eq!(error.code, "forbidden");
    assert!(error.message.contains("confirmed 0 of 2"));
    assert_eq!(server.nodes(&admin_hub).await.len(), 8);
}

#[tokio::test]
async fn real_hub_batches_resume_after_lost_acknowledgement_and_report_partial_progress() {
    for faults in [
        Faults::LoseFirstAcknowledgement,
        Faults::StopAfterFirstBatch,
    ] {
        let mut db = Store::in_memory().unwrap();
        let issued = writer(&mut db, &["school"], "desktop");
        let server = TestHub::start(db, faults).await;
        let (hub, request) = server.pair(&issued, "desktop", "school");
        let path = server.data.path().join("large.csv");
        let mut csv = std::io::Cursor::new(b"ID,Task Name\n".to_vec());
        csv.set_position(csv.get_ref().len() as u64);
        use std::io::Write;
        for index in 0..=BATCH_RECORDS {
            writeln!(csv, "{index},Task {index}").unwrap();
        }
        std::fs::write(&path, csv.into_inner()).unwrap();

        let result = import(&server, &hub, &request, &path).await;
        let expected = match faults {
            Faults::LoseFirstAcknowledgement => {
                assert_eq!(result.unwrap().confirmed, BATCH_RECORDS + 1);
                BATCH_RECORDS + 1
            }
            Faults::StopAfterFirstBatch => {
                let error = result.unwrap_err();
                assert_eq!(error.code, "offline");
                assert!(error.message.contains(&format!(
                    "confirmed {BATCH_RECORDS} of {}",
                    BATCH_RECORDS + 1
                )));
                assert!(error.message.contains("choose the same file and domain"));
                BATCH_RECORDS
            }
            Faults::None => unreachable!(),
        };
        assert_eq!(server.nodes(&hub).await.len(), expected);
        if matches!(faults, Faults::StopAfterFirstBatch) {
            let resumed = import(&server, &hub, &request, &path).await.unwrap();
            assert_eq!(resumed.confirmed, BATCH_RECORDS + 1);
            assert_eq!(server.nodes(&hub).await.len(), BATCH_RECORDS + 1);
        }
    }
}

#[test]
fn built_in_exports_use_the_desktop_file_parser() {
    let directory = tempfile::tempdir().unwrap();
    let scope = Scope {
        domain: "school".into(),
        device: "test-desktop".into(),
    };
    let fixtures = [
        ("breezer", "links.html", "<!DOCTYPE NETSCAPE-Bookmark-file-1><DL><p><DT><A HREF=\"https://example.com/guide\">Breezer guide</A></DL><p>", "Breezer guide"),
        ("claude", "conversations.json", r#"[{"uuid":"one","name":"Claude notes","chat_messages":[{"sender":"human","text":"A sample question"}]}]"#, "Claude notes"),
        ("outlook", "message.eml", "Subject: Sample mail\r\nFrom: Someone <sender@example.com>\r\n\r\nSample text.\r\n", "Sample mail"),
        ("onenote", "school.txt", "A OneNote export in plain text.", "school"),
    ];
    for (provider, name, bytes, title) in fixtures {
        let path = directory.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        let prepared = PreparedImport::read(ExportPreset::find(provider).unwrap(), &path, &scope)
            .unwrap_or_else(|error| panic!("{provider}: {error:?}"));
        assert!(prepared
            .records
            .iter()
            .any(|record| record.connector == provider && record.title == title));
    }
}
