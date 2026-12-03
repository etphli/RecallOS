use super::*;
use crate::test_hub::{self, Reply};
use std::{fs, io::Write, process::Command};

const ACCESS: &str = "GET /v1/access/me HTTP";
const INGEST: &str = "POST /v1/ingest HTTP";
const GRANTED: &str = r#"{"id":"desktop","allowed_domains":["school"],"write_policy":"auto_with_undo","is_admin":false}"#;
const REVOKED: &str =
    r#"{"id":"desktop","allowed_domains":[],"write_policy":"auto_with_undo","is_admin":false}"#;
const DIFFERENT: &str = r#"{"id":"different","allowed_domains":["school"],"write_policy":"auto_with_undo","is_admin":false}"#;

#[cfg(windows)]
#[test]
fn reveal_decodes_saved_drive_and_extended_paths() {
    for stored in [
        r"C:\Users\Study\report #2.md",
        r"\\?\C:\Users\Study\report #2.md",
        r"\\?\UNC\server\share\Study\report #2.md",
    ] {
        let mut uri = Url::parse("device://fixture").unwrap();
        uri.set_path(&stored.replace('\\', "/"));
        assert_eq!(watch_source_path(&uri).as_deref(), Some(Path::new(stored)));
    }
}

fn settings(path: &Path, hub: &Hub, persistent: bool) -> WatchSettings {
    let path = path.canonicalize().unwrap();
    let root = RootIdentity::read(&open_root(&path).unwrap()).unwrap();
    WatchSettings {
        id: Uuid::new_v4(),
        persistent,
        sort_options: None,
        schedule: SyncSchedule::default(),
        path,
        root,
        origin: hub.origin.to_string(),
        client_id: "desktop".into(),
        domain_id: "school".into(),
        max_bytes: DEFAULT_BYTES,
    }
}

fn accepted() -> Reply {
    Reply::json(INGEST, 200, r#"{"results":[]}"#)
}

fn grant() -> Reply {
    Reply::json(ACCESS, 200, GRANTED)
}

#[tokio::test]
async fn a_scheduled_scan_finishes_and_keeps_upload_receipts_after_rescheduling() {
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    fs::write(folder.path().join("note.md"), "Existing approved note").unwrap();
    let (url, server) = test_hub::serve(vec![grant(), grant(), accepted()]);
    let profile = Profile::new(url, "test-token".into());
    let hub = Arc::new(Hub::new(&profile, data.path()).unwrap());
    let watch = hub
        .watches
        .add(settings(folder.path(), &hub, true), &hub.stopped)
        .unwrap();
    let hourly = SyncSchedule {
        cadence: Cadence::Hourly,
        plugged_in_only: false,
    };
    hub.watches.update(watch.settings.id, hourly, None).unwrap();
    let preferences = watch.preferences.borrow().clone();
    tokio::time::timeout(
        Duration::from_secs(4),
        watch.run_connected(
            &crate::transport::client().unwrap(),
            &hub,
            Uuid::nil(),
            &preferences,
            &mut Duration::from_secs(3),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    server.join().unwrap();

    let daily = SyncSchedule {
        cadence: Cadence::Daily,
        plugged_in_only: true,
    };
    hub.watches.update(watch.settings.id, daily, None).unwrap();
    drop(hub);
    let reopened = Hub::new(&profile, data.path()).unwrap();
    let list = reopened.watches.list().unwrap();
    assert_eq!(list[0].id, watch.settings.id);
    assert!(list[0].schedule.plugged_in_only);
    assert!(matches!(list[0].schedule.cadence, Cadence::Daily));
    let path = watch.settings.path.join("note.md");
    let receipt = Receipt {
        path: Sha256::digest(path.to_str().unwrap().as_bytes()).into(),
        content: Sha256::digest(b"Existing approved note").into(),
    };
    assert!(reopened
        .watches
        .contains(watch.settings.id, &receipt)
        .unwrap());
}

fn observed_text(body: &[u8]) -> Vec<String> {
    let data: Value = serde_json::from_slice(body).unwrap();
    data["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| {
            assert_eq!(record["domain_id"], "school");
            assert_eq!(record["device_id"], Uuid::nil().to_string());
            record["raw_text"].as_str().unwrap().to_owned()
        })
        .collect()
}

async fn wait_until(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(8), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("watch did not reach the expected state");
}

async fn wait_for_receipt(hub: &Hub, watch: &Watch, relative: &str, contents: &str) {
    let path = watch.settings.path.join(relative);
    let receipt = Receipt {
        path: Sha256::digest(path.to_str().unwrap().as_bytes()).into(),
        content: Sha256::digest(contents.as_bytes()).into(),
    };
    wait_until(|| hub.watches.contains(watch.settings.id, &receipt).unwrap()).await;
}

#[test]
fn standard_folder_pair_is_atomic_and_reuses_saved_watches() {
    let data = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let desktop = files.path().join("Desktop");
    let downloads = files.path().join("Downloads");
    fs::create_dir(&desktop).unwrap();
    fs::create_dir(&downloads).unwrap();
    let profile = Profile::new("http://127.0.0.1:7431".into(), "fixture".into());
    let hub = Hub::new(&profile, data.path()).unwrap();
    let pair = || {
        [&downloads, &desktop]
            .into_iter()
            .map(|path| {
                let mut config = settings(path, &hub, true);
                config.domain_id = "personal".into();
                config.sort_options = Some(Default::default());
                config
            })
            .collect::<Vec<_>>()
    };
    let conflicting = hub
        .watches
        .add(settings(&desktop, &hub, true), &hub.stopped)
        .unwrap();
    assert!(hub.watches.add_group(pair(), &hub.stopped, true).is_err());
    assert_eq!(hub.watches.list().unwrap().len(), 1);
    hub.watches.stop(conflicting.settings.id).unwrap();
    let mut saved_downloads = pair().remove(0);
    saved_downloads.path = dunce::simplified(&saved_downloads.path).to_owned();
    let first = hub
        .watches
        .add_group(vec![saved_downloads], &hub.stopped, true)
        .unwrap();
    assert_eq!(first.len(), 1);
    let rest = hub.watches.add_group(pair(), &hub.stopped, true).unwrap();
    assert_eq!(rest.len(), 1);
    assert!(hub
        .watches
        .add_group(pair(), &hub.stopped, true)
        .unwrap()
        .is_empty());
    let restored = Hub::new(&profile, data.path())
        .unwrap()
        .watches
        .list()
        .unwrap();
    assert_eq!(restored.len(), 2);
    assert!(restored.iter().all(|w| w.persistent && w.ai_sorted));
    assert!(restored.iter().any(|w| w.id == first[0].settings.id));
}

#[cfg(unix)]
#[test]
fn redirected_desktop_watch_pins_the_resolved_folder() {
    let data = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let desktop = home.path().join("Desktop");
    let cloud_desktop = home.path().join("Cloud/Desktop");
    let other_desktop = home.path().join("Other");
    fs::create_dir_all(&cloud_desktop).unwrap();
    fs::create_dir(&other_desktop).unwrap();
    std::os::unix::fs::symlink(&cloud_desktop, &desktop).unwrap();

    let (path, root) = resolve_watch_root(&desktop).unwrap();
    assert_eq!(path, cloud_desktop.canonicalize().unwrap());
    let hub = test_hub::hub("http://127.0.0.1:7431".into(), data.path());
    let mut watch = settings(&path, &hub, true);
    watch.root = root;
    watch.path = path;

    fs::remove_file(&desktop).unwrap();
    std::os::unix::fs::symlink(&other_desktop, &desktop).unwrap();
    let opened = watch.open_checked_root().unwrap();
    assert_eq!(RootIdentity::read(&opened).unwrap(), watch.root);

    fs::rename(&cloud_desktop, home.path().join("Moved")).unwrap();
    std::os::unix::fs::symlink(&other_desktop, &cloud_desktop).unwrap();
    assert!(watch.open_checked_root().is_err());
}

#[test]
fn persistent_settings_are_encrypted_and_only_restored_for_the_same_pairing() {
    let data = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let session_files = tempfile::tempdir().unwrap();
    let profile = Profile::new("http://127.0.0.1:7431".into(), "test-token".into());
    let hub = Hub::new(&profile, data.path()).unwrap();
    let saved = hub
        .watches
        .add(settings(files.path(), &hub, true), &hub.stopped)
        .unwrap();
    let session = hub
        .watches
        .add(settings(session_files.path(), &hub, false), &hub.stopped)
        .unwrap();
    assert_eq!(hub.watches.list().unwrap().len(), 2);

    let stored_path = hub.watches.path.clone();
    let approved_path = saved.settings.path.to_str().unwrap().as_bytes();
    let stored = fs::read(&stored_path).unwrap();
    assert!(!stored
        .windows(approved_path.len())
        .any(|part| part == approved_path));
    assert!(
        WatchStore::open(&stored_path, Uuid::new_v4(), &profile.cache_key)
            .unwrap()
            .load()
            .is_err()
    );
    assert!(WatchStore::open(&stored_path, profile.id, &[42; 32])
        .unwrap()
        .load()
        .is_err());
    let replacement = Profile::new(profile.url.clone(), profile.token.clone());
    assert!(Hub::new(&replacement, data.path())
        .unwrap()
        .watches
        .list()
        .unwrap()
        .is_empty());
    drop(hub);

    let reopened = Hub::new(&profile, data.path()).unwrap();
    let list = reopened.watches.list().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, saved.settings.id);
    assert_ne!(list[0].id, session.settings.id);
    reopened.watches.stop(list[0].id).unwrap();
    assert!(
        WatchStore::open(&stored_path, profile.id, &profile.cache_key)
            .unwrap()
            .load()
            .unwrap()
            .is_empty()
    );
    let watch = reopened
        .watches
        .add(settings(files.path(), &reopened, true), &reopened.stopped)
        .unwrap();
    reopened.stopped.cancel();
    reopened.watches.forget();
    assert!(watch.stop.is_cancelled());
    assert!(!stored_path.exists());
}

#[test]
fn watch_scan_skips_old_files_for_a_session_and_does_not_follow_links() {
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let hub = test_hub::hub("http://127.0.0.1:7431".into(), data.path());

    let old = folder.path().join("old.md");
    let new = folder.path().join("new.md");
    let timestamp = SystemTime::now() + Duration::from_secs(3600);
    let write = |path: &Path, contents: &str| {
        let mut file = fs::File::create(path).unwrap();
        file.write_all(contents.as_bytes()).unwrap();
        file.set_modified(timestamp).unwrap();
    };
    write(&old, "Already here");
    let original_mtime = fs::metadata(&old).unwrap().modified().unwrap();
    fs::create_dir(folder.path().join("target")).unwrap();
    fs::write(folder.path().join("target/ignored.md"), "Ignored").unwrap();
    let watch = hub
        .watches
        .add(settings(folder.path(), &hub, false), &hub.stopped)
        .unwrap();
    let root = watch.settings.open_checked_root().unwrap();
    assert!(watch
        .extract(&hub, &root, Path::new("old.md"), Uuid::nil())
        .unwrap()
        .is_none());

    write(&new, "New notes");

    #[cfg(unix)]
    {
        let external = tempfile::tempdir().unwrap();
        fs::write(
            external.path().join("other.md"),
            "Outside the approved folder",
        )
        .unwrap();
        std::os::unix::fs::symlink(external.path(), folder.path().join("linked")).unwrap();
        assert!(watch
            .extract(&hub, &root, Path::new("linked/other.md"), Uuid::nil())
            .unwrap()
            .is_none());
    }
    let mut scan = Scan::new(&root).unwrap();
    let mut collected = scan.next(&watch.stop);
    collected.sort();
    assert_eq!(
        collected,
        [PathBuf::from("new.md"), PathBuf::from("old.md")]
    );
    let rescan = Rescan::default();
    let prepared = watch
        .prepare(&hub, &root, collected, Uuid::nil(), true, &rescan)
        .unwrap();
    assert_eq!(prepared.len(), 1);
    assert_eq!(prepared[0].record["raw_text"], "New notes");
    assert_eq!(prepared[0].record["domain_id"], "school");
    watch.acknowledge(&hub, &prepared).unwrap();

    // The edit keeps the same size and modification time, with no live event.
    write(&old, "Edited notes");
    assert_eq!(
        fs::metadata(&old).unwrap().modified().unwrap(),
        original_mtime
    );
    let mut scan = Scan::new(&root).unwrap();
    let edited = watch
        .prepare(
            &hub,
            &root,
            scan.next(&watch.stop),
            Uuid::nil(),
            true,
            &rescan,
        )
        .unwrap();
    assert_eq!(edited.len(), 1);
    assert_eq!(edited[0].record["raw_text"], "Edited notes");
    watch.acknowledge(&hub, &edited).unwrap();

    write(&old, "Already here");
    let reverted = watch
        .extract(&hub, &root, Path::new("old.md"), Uuid::nil())
        .unwrap()
        .unwrap();
    assert_eq!(reverted.record["raw_text"], "Already here");
    watch.stop.cancel();
    assert!(Scan::new(&root).unwrap().next(&watch.stop).is_empty());
}

#[test]
fn changed_or_symlinked_root_is_rejected() {
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let approved = folder.path().join("approved");
    let moved = folder.path().join("moved");
    fs::create_dir(&approved).unwrap();
    let hub = test_hub::hub("http://127.0.0.1:7431".into(), data.path());
    let settings = settings(&approved, &hub, true);

    fs::rename(&approved, &moved).unwrap();
    fs::create_dir(&approved).unwrap();
    assert!(settings.open_checked_root().is_err());
    fs::remove_dir(&approved).unwrap();
    #[cfg(unix)]
    {
        // The link resolves to the exact original folder. The path itself still changed.
        std::os::unix::fs::symlink(&moved, &approved).unwrap();
        assert!(settings.open_checked_root().is_err());
        fs::remove_file(&approved).unwrap();
    }
    fs::rename(&moved, &approved).unwrap();
    assert!(settings.open_checked_root().is_ok());
}

#[tokio::test]
async fn overflow_requests_a_scan_that_finds_the_dropped_path() {
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().canonicalize().unwrap();
    let hub = test_hub::hub("http://127.0.0.1:7431".into(), data.path());
    fs::write(path.join("old.md"), "Existing notes").unwrap();
    let watch = hub
        .watches
        .add(settings(&path, &hub, false), &hub.stopped)
        .unwrap();
    let (send, mut receive) = mpsc::channel(1);
    let rescan = Rescan::default();
    for name in ["first.md", "dropped.md"] {
        fs::write(path.join(name), name).unwrap();
        queue_event(
            &path,
            &send,
            &rescan,
            Ok(Event::new(EventKind::Any).add_path(path.join(name))),
        );
    }
    let first = receive.try_recv().unwrap();
    assert_eq!(first, PathBuf::from("first.md"));
    assert!(receive.try_recv().is_err());
    tokio::time::timeout(Duration::from_secs(1), rescan.wake.notified())
        .await
        .unwrap();
    assert!(rescan.pending.load(Ordering::Relaxed));
    let root = watch.settings.open_checked_root().unwrap();
    let live = watch
        .prepare(&hub, &root, vec![first], Uuid::nil(), false, &rescan)
        .unwrap();
    assert_eq!(live.len(), 1);
    watch.acknowledge(&hub, &live).unwrap();

    let candidates = Scan::new(&root).unwrap().next(&watch.stop);
    let recovered = watch
        .prepare(&hub, &root, candidates, Uuid::nil(), true, &rescan)
        .unwrap();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].record["raw_text"], "dropped.md");
}

#[tokio::test]
async fn requires_the_same_identity_and_a_live_domain_grant_before_ingest() {
    for scope in [REVOKED, DIFFERENT] {
        let data = tempfile::tempdir().unwrap();
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("private.md"), "Keep on this device").unwrap();
        // The first probe allows the scan. The second probe must protect the POST.
        let (url, server) = test_hub::serve(vec![grant(), Reply::json(ACCESS, 200, scope)]);
        let hub = Arc::new(test_hub::hub(url, data.path()));
        let settings = settings(folder.path(), &hub, true);
        assert_eq!(
            settings
                .require_origin(&Url::parse("http://127.0.0.1:9").unwrap())
                .unwrap_err()
                .code,
            "watch_identity",
        );
        let watch = hub.watches.add(settings, &hub.stopped).unwrap();
        let preferences = watch.preferences.borrow().clone();
        let error = watch
            .run_connected(
                &crate::transport::client().unwrap(),
                &hub,
                Uuid::nil(),
                &preferences,
                &mut Duration::from_secs(3),
            )
            .await
            .unwrap_err();
        server.join().unwrap();
        assert_eq!(
            error.code,
            if scope == REVOKED {
                "forbidden"
            } else {
                "watch_identity"
            }
        );
    }
}

#[tokio::test]
async fn failed_upload_is_retried_using_the_current_file_contents() {
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let notes = folder.path().join("notes.md");
    fs::write(&notes, "Original notes").unwrap();
    let (url, server) = test_hub::serve_observed(
        vec![
            grant(),
            grant(),
            Reply::json(INGEST, 503, "{}"),
            grant(),
            grant(),
            accepted(),
        ],
        move |body| {
            let text = observed_text(body);
            if text == ["Original notes"] {
                fs::write(&notes, "Edited while offline").unwrap();
            } else {
                assert_eq!(text, ["Edited while offline"]);
            }
        },
    );
    let hub = Arc::new(test_hub::hub(url, data.path()));
    let watch = hub
        .watches
        .add(settings(folder.path(), &hub, true), &hub.stopped)
        .unwrap();
    watch.launch(
        crate::transport::client().unwrap(),
        Arc::clone(&hub),
        Uuid::nil(),
    );
    wait_for_receipt(&hub, &watch, "notes.md", "Edited while offline").await;
    hub.stopped.cancel();
    server.join().unwrap();
}

#[test]
fn syncs_existing_and_offline_changes_across_process_restart() {
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    fs::create_dir(folder.path().join("subfolder")).unwrap();
    fs::write(folder.path().join("subfolder/initial.md"), "Existing notes").unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (url, server) = test_hub::serve_observed(
        vec![
            grant(),
            grant(),
            accepted(),
            grant(),
            grant(),
            accepted(),
            grant(),
            accepted(),
        ],
        {
            let seen = Arc::clone(&seen);
            move |body| seen.lock().unwrap().extend(observed_text(body))
        },
    );

    let child = |stage| {
        let result = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "watches::tests::restart_worker"])
            .env("RECALLOS_WATCH_FIXTURE_STAGE", stage)
            .env("RECALLOS_WATCH_FIXTURE_URL", &url)
            .env("RECALLOS_WATCH_FIXTURE_DATA", data.path())
            .env("RECALLOS_WATCH_FIXTURE_FOLDER", folder.path())
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stdout)
        );
    };
    child("start");
    fs::write(folder.path().join("closed.md"), "Written while closed").unwrap();
    child("restore");
    server.join().unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        ["Existing notes", "Written while closed", "Live edit"]
    );
}

#[tokio::test]
#[ignore = "run as a child process by the restart fixture"]
async fn restart_worker() {
    let Ok(stage) = std::env::var("RECALLOS_WATCH_FIXTURE_STAGE") else {
        return;
    };
    let profile = Profile {
        id: Uuid::nil(),
        url: std::env::var("RECALLOS_WATCH_FIXTURE_URL").unwrap(),
        token: "test-token".into(),
        cache_key: [42; 32],
    };
    let data = PathBuf::from(std::env::var_os("RECALLOS_WATCH_FIXTURE_DATA").unwrap());
    let folder = PathBuf::from(std::env::var_os("RECALLOS_WATCH_FIXTURE_FOLDER").unwrap());
    let hub = Arc::new(Hub::new(&profile, &data).unwrap());
    let client = crate::transport::client().unwrap();
    if stage == "start" {
        let watch = hub
            .watches
            .add(settings(&folder, &hub, true), &hub.stopped)
            .unwrap();
        watch.launch(client, Arc::clone(&hub), Uuid::nil());
        wait_for_receipt(&hub, &watch, "subfolder/initial.md", "Existing notes").await;
    } else {
        let watch = Arc::clone(&hub.watches.lock().entries[0]);
        hub.watches.resume(&client, &hub, Uuid::nil());
        wait_for_receipt(&hub, &watch, "closed.md", "Written while closed").await;
        fs::write(folder.join("closed.md"), "Live edit").unwrap();
        wait_for_receipt(&hub, &watch, "closed.md", "Live edit").await;
    }
    hub.stopped.cancel();
}

#[test]
fn extracts_docx_text_and_builtin_entities() {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file(
        "word/document.xml",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    zip.write_all(b"<document xmlns:w=\"urn:word\"><w:p><w:r><w:t>School &amp; research &#x2713;</w:t></w:r></w:p></document>").unwrap();
    let bytes = zip.finish().unwrap().into_inner();
    assert_eq!(docx_text(&bytes).as_deref(), Some("School & research ✓\n"));
}

#[tokio::test]
#[ignore = "uses the signed-in local Codex CLI with synthetic excerpts"]
async fn codex_sorts_school_personal_and_uncertain_files() {
    for (text, expected, confidence) in [
        ("Year 11 Physics assessment task. Submit your projectile motion lab report to your teacher by Friday. Marking rubric attached.", "school", 0.9),
        ("My weekend grocery list for home: milk, eggs and cat food.", "personal", 0.9),
        ("Tuesday. 4pm.", "personal", 0.4),
    ] {
        let mut record = json!({"title":"note.txt","raw_text":text});
        sort_file(&mut record, &Default::default(), &CancellationToken::new()).await.unwrap();
        assert_eq!(record["domain_id"], expected);
        assert_eq!(record["confidence"], confidence);
    }
}

#[tokio::test]
#[ignore = "requires a disposable paired hub and signed-in Codex; uses synthetic files"]
async fn sorted_watch_uploads_existing_files_to_both_domains() {
    let origin = std::env::var("RECALLOS_TEST_SORT_HUB").unwrap();
    let token = std::env::var("RECALLOS_TEST_SORT_TOKEN").unwrap();
    let profile = Profile::new(origin.clone(), token.clone());
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let hub = Arc::new(Hub::new(&profile, data.path()).unwrap());
    let client = crate::transport::client().unwrap();
    let who: Value = client
        .get(format!("{origin}/v1/access/me"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(who["name"], "synthetic-sorted-watch");
    let cases = [
        (
            "assessment.md",
            "Year 11 Physics assessment. Submit the lab report to your teacher for marking.",
            "school",
        ),
        (
            "groceries.txt",
            "My weekend shopping list for home: cat food, milk and eggs.",
            "personal",
        ),
    ];
    for (name, text, _) in cases {
        fs::write(folder.path().join(name), text).unwrap();
    }
    let mut options = settings(folder.path(), &hub, true);
    options.client_id = who["id"].as_str().unwrap().to_owned();
    options.sort_options = Some(Default::default());
    options.domain_id = "personal".into();
    let watch = hub.watches.add(options, &hub.stopped).unwrap();
    watch.launch(client.clone(), Arc::clone(&hub), Uuid::new_v4());
    tokio::time::timeout(Duration::from_secs(240), async {
        loop {
            let graph: Value = client
                .get(format!("{origin}/v1/graph"))
                .bearer_auth(&token)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            let nodes = graph["nodes"].as_array().unwrap();
            if cases.iter().all(|(name, _, domain)| {
                nodes
                    .iter()
                    .any(|n| n["title"] == *name && n["domain_id"] == *domain)
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(750)).await;
        }
    })
    .await
    .expect("synthetic files were not found in their expected domains");
    for (name, text, _) in cases {
        wait_for_receipt(&hub, &watch, name, text).await;
    }
    hub.stopped.cancel();
}
