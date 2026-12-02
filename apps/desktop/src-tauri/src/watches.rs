use crate::{
    connection::{Desktop, Hub},
    local_files::{self, DialogGate},
    transport::{Error, Result},
};
use cap_std::fs::Dir;
use notify::{Event, EventKind, RecursiveMode, Watcher};
use reqwest::{Client, Url};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{AppHandle, State};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const DEFAULT_BYTES: usize = 2 * 1024 * 1024;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_TEXT_BYTES: usize = 512 * 1024;

#[derive(Default)]
pub(crate) struct Watches(Mutex<Vec<Watch>>);

struct Watch {
    details: Arc<Details>,
    stop: CancellationToken,
}

struct Details {
    id: Uuid,
    path: PathBuf,
    domain_id: String,
    max_bytes: usize,
    last_error: Mutex<Option<String>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WatchInfo {
    id: Uuid,
    path: String,
    domain_id: String,
    max_bytes: usize,
    last_error: Option<String>,
}

#[tauri::command]
pub(crate) async fn start_file_watch(
    app: AppHandle,
    gate: State<'_, DialogGate>,
    desktop: State<'_, Desktop>,
    watches: State<'_, Watches>,
    domain_id: String,
    max_bytes: Option<usize>,
) -> Result<Option<WatchInfo>> {
    let max_bytes = max_bytes.unwrap_or(DEFAULT_BYTES);
    if !(1..=MAX_BYTES).contains(&max_bytes) {
        return Err(Error::new(
            "invalid_watch",
            "Choose a file size limit between 1 byte and 4 MiB.",
        ));
    }
    let _dialog = gate.lock().await;
    let hub = desktop.hub().await?;
    hub.probe(&desktop.client)
        .await?
        .require_ingest(&domain_id)?;
    let Some(path) = local_files::pick(&app, true, "Choose a folder to watch").await else {
        return Ok(None);
    };
    let path = path.canonicalize().map_err(|_| cannot_watch())?;
    let root = local_files::directory(&path).map_err(|_| cannot_watch())?;
    let message = format!(
        "New and changed Markdown, text, CSV, JSON, PDF and DOCX files in this folder and its subfolders will be sent to {} in the {} domain.\n\n{}\n\nThe limit is {max_bytes} bytes per file. Watching continues until you stop it, disconnect, or quit RecallOS.",
        hub.origin, domain_id.escape_debug(), path.to_string_lossy().escape_debug(),
    );
    if !local_files::confirm(&app, "Start syncing this folder?", message).await {
        return Ok(None);
    }
    if hub.stopped.is_cancelled() {
        return Err(Error::changed());
    }
    let device = desktop.device_id()?;
    watches
        .start(
            desktop.client.clone(),
            hub,
            device,
            root,
            path,
            domain_id,
            max_bytes,
        )
        .map(Some)
}

#[tauri::command]
pub(crate) fn list_file_watches(watches: State<'_, Watches>) -> Vec<WatchInfo> {
    let mut entries = watches.0.lock().expect("watch list lock poisoned");
    entries.retain(|watch| !watch.stop.is_cancelled());
    entries.iter().map(|watch| watch.details.info()).collect()
}

#[tauri::command]
pub(crate) fn stop_file_watch(watches: State<'_, Watches>, id: Uuid) {
    watches
        .0
        .lock()
        .expect("watch list lock poisoned")
        .retain(|watch| {
            if watch.details.id == id {
                watch.stop.cancel();
            }
            !watch.stop.is_cancelled()
        });
}

impl Watches {
    #[allow(clippy::too_many_arguments)]
    fn start(
        &self,
        client: Client,
        hub: Arc<Hub>,
        device: Uuid,
        root: Dir,
        path: PathBuf,
        domain_id: String,
        max_bytes: usize,
    ) -> Result<WatchInfo> {
        let mut entries = self.0.lock().expect("watch list lock poisoned");
        entries.retain(|watch| !watch.stop.is_cancelled());
        if entries.iter().any(|watch| {
            watch.details.path.starts_with(&path) || path.starts_with(&watch.details.path)
        }) {
            return Err(Error::new(
                "overlapping_watch",
                "Stop the overlapping folder watch before starting this one.",
            ));
        }
        if entries.len() >= 16 {
            return Err(Error::new(
                "watch_limit",
                "RecallOS can watch up to 16 folders.",
            ));
        }
        let details = Arc::new(Details {
            id: Uuid::new_v4(),
            path,
            domain_id,
            max_bytes,
            last_error: Mutex::new(None),
        });
        let (events, receiver) = mpsc::channel(256);
        let mut watcher = notify::recommended_watcher({
            let details = Arc::clone(&details);
            move |event: notify::Result<Event>| match event {
                Ok(event)
                    if event.kind.is_create()
                        || event.kind.is_modify()
                        || event.kind == EventKind::Any =>
                {
                    for path in event.paths {
                        if accepts_path(&details.path, &path) && events.try_send(path).is_err() {
                            details
                                .report(Some("The watch queue filled. Some changes were skipped."));
                        }
                    }
                }
                Err(_) => details.report(Some(
                    "The operating system could not watch part of this folder.",
                )),
                _ => {}
            }
        })
        .map_err(|_| cannot_watch())?;
        watcher
            .watch(&details.path, RecursiveMode::Recursive)
            .map_err(|_| cannot_watch())?;
        let stop = hub.stopped.child_token();
        let info = details.info();
        entries.push(Watch {
            details: Arc::clone(&details),
            stop: stop.clone(),
        });
        tauri::async_runtime::spawn(async move {
            let _watcher = watcher;
            let run = watch_files(
                client,
                hub,
                device,
                Arc::new(root),
                details,
                receiver,
                stop.clone(),
            );
            stop.run_until_cancelled(run).await;
        });
        Ok(info)
    }
}

impl Details {
    fn info(&self) -> WatchInfo {
        WatchInfo {
            id: self.id,
            path: self.path.to_string_lossy().into_owned(),
            domain_id: self.domain_id.clone(),
            max_bytes: self.max_bytes,
            last_error: self
                .last_error
                .lock()
                .expect("watch status lock poisoned")
                .clone(),
        }
    }

    fn report(&self, error: Option<&str>) {
        *self.last_error.lock().expect("watch status lock poisoned") = error.map(str::to_owned);
    }
}

async fn watch_files(
    client: Client,
    hub: Arc<Hub>,
    device: Uuid,
    root: Arc<Dir>,
    details: Arc<Details>,
    mut paths: mpsc::Receiver<PathBuf>,
    stop: CancellationToken,
) {
    while let Some(path) = paths.recv().await {
        // Editors commonly deliver several create/write/rename notifications for one save.
        tokio::time::sleep(Duration::from_millis(150)).await;
        let record = tauri::async_runtime::spawn_blocking({
            let details = Arc::clone(&details);
            let root = Arc::clone(&root);
            move || extract_record(&root, &details, &path, device)
        })
        .await;
        let body = match record {
            Ok(Some(body)) => body,
            Ok(None) => continue,
            Err(_) => {
                details.report(Some("A watched file could not be decoded."));
                continue;
            }
        };
        let mut delay = Duration::from_secs(3);
        loop {
            match hub
                .ingest(&client, &stop, &details.domain_id, body.clone())
                .await
            {
                Ok(()) => {
                    details.report(None);
                    break;
                }
                Err(error) if error.is_offline() => {
                    details.report(Some(
                        "The hub is unreachable. RecallOS will retry this file.",
                    ));
                    tokio::time::sleep(delay).await;
                    delay = (delay * 2).min(Duration::from_secs(30));
                }
                Err(error) => {
                    details.report(Some(&error.message));
                    break;
                }
            }
        }
    }
}

fn accepts_path(root: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    relative.components().all(|part| {
        let name = part.as_os_str().to_string_lossy().to_ascii_lowercase();
        !name.starts_with('.')
            && !matches!(name.as_str(), "node_modules" | "target" | "build" | "dist")
    }) && extension(relative)
        .is_some_and(|ext| matches!(ext.as_str(), "md" | "txt" | "csv" | "json" | "pdf" | "docx"))
}

fn extension(path: &Path) -> Option<String> {
    Some(path.extension()?.to_str()?.to_ascii_lowercase())
}

fn extract_record(root: &Dir, details: &Details, path: &Path, device: Uuid) -> Option<Value> {
    if !accepts_path(&details.path, path) {
        return None;
    }
    let relative = path.strip_prefix(&details.path).ok()?;
    let file = local_files::regular_file(root, relative).ok()?;
    let bytes = local_files::bounded_read(&file, details.max_bytes).ok()?;
    let text = match extension(path)?.as_str() {
        "pdf" => pdf_extract::extract_text_from_mem(&bytes).ok()?,
        "docx" => docx_text(&bytes)?,
        _ => std::str::from_utf8(&bytes).ok()?.to_owned(),
    };
    if text.trim().is_empty() || text.contains('\0') || text.len() > MAX_TEXT_BYTES {
        return None;
    }
    let mut uri = Url::parse(&format!("device://{device}")).ok()?;
    let path_string = path.to_str()?;
    uri.set_path(&path_string.replace('\\', "/"));
    let title = path.file_name()?.to_str()?;
    Some(json!({ "records": [{
        "connector": "local_fs", "external_id": format!("{:x}", Sha256::digest(path_string.as_bytes())),
        "device_id": device, "domain_id": details.domain_id, "content_hash": format!("{:x}", Sha256::digest(&bytes)),
        "raw_uri": uri.as_str(), "raw_text": text, "kind": "file", "title": title,
    }] }))
}

fn docx_text(bytes: &[u8]) -> Option<String> {
    use quick_xml::events::Event;
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).ok()?;
    let mut xml = Vec::new();
    archive
        .by_name("word/document.xml")
        .ok()?
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut xml)
        .ok()?;
    if xml.len() > MAX_BYTES {
        return None;
    }
    let mut reader = quick_xml::Reader::from_reader(xml.as_slice());
    let mut in_text = false;
    let mut text = String::new();
    loop {
        match reader.read_event().ok()? {
            Event::Start(start) if start.local_name().as_ref() == "t" => in_text = true,
            Event::End(end) if end.local_name().as_ref() == "t" => in_text = false,
            Event::End(end) if end.local_name().as_ref() == "p" => text.push('\n'),
            Event::Text(chunk) if in_text => text.push_str(&chunk.xml10_content()),
            Event::GeneralRef(reference) if in_text => {
                if let Some(ch) = reference.resolve_char_ref().ok()? {
                    text.push(ch);
                } else {
                    text.push_str(quick_xml::escape::resolve_xml_entity(
                        &reference.xml10_content(),
                    )?);
                }
            }
            Event::DocType(_) => return None,
            Event::Eof => return Some(text),
            _ => {}
        }
        if text.len() > MAX_TEXT_BYTES {
            return None;
        }
    }
}

fn cannot_watch() -> Error {
    Error::new(
        "watch_error",
        "RecallOS could not watch the selected folder.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write};

    #[test]
    fn watch_extracts_requested_file_and_ignores_build_artifacts() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().canonicalize().unwrap();
        let details = Details {
            id: Uuid::nil(),
            path: path.clone(),
            domain_id: "school".into(),
            max_bytes: DEFAULT_BYTES,
            last_error: Mutex::new(None),
        };
        let root = local_files::directory(&path).unwrap();
        assert!(!accepts_path(&path, &path.join(".git/config.json")));
        assert!(!accepts_path(
            &path,
            &path.join("notes/node_modules/config.json")
        ));
        assert!(!accepts_path(&path, &path.join("media.mov")));
        let file = path.join("summary.md");
        fs::write(&file, "Class notes").unwrap();
        let record = extract_record(&root, &details, &file, Uuid::nil()).unwrap();
        assert_eq!(record["records"][0]["domain_id"], "school");
        assert_eq!(record["records"][0]["raw_text"], "Class notes");
        let repeated = extract_record(&root, &details, &file, Uuid::nil()).unwrap();
        assert_eq!(record, repeated);
        #[cfg(unix)]
        {
            let other = tempfile::tempdir().unwrap();
            fs::write(other.path().join("secret.md"), "secret").unwrap();
            std::os::unix::fs::symlink(other.path(), path.join("linked")).unwrap();
            assert!(
                extract_record(&root, &details, &path.join("linked/secret.md"), Uuid::nil())
                    .is_none()
            );
        }
    }

    #[test]
    fn notify_delivers_an_ingest_for_an_approved_directory() {
        use crate::test_hub::{self, Reply};
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().canonicalize().unwrap();
        let (url, server) = test_hub::serve_observed(
            vec![
                Reply::json(
                    "GET /v1/access/me HTTP",
                    200,
                    r#"{"id":"desktop","allowed_domains":["school"],"write_policy":"auto_with_undo","is_admin":false}"#,
                ),
                Reply::json("POST /v1/ingest HTTP", 200, "{\"results\":[]}"),
            ],
            |body| {
                let data: Value = serde_json::from_slice(body).unwrap();
                assert_eq!(data["records"][0]["domain_id"], "school");
                assert_eq!(
                    data["records"][0]["raw_text"],
                    "A watched file received by the hub"
                );
            },
        );
        let app_data = tempfile::tempdir().unwrap();
        let hub = Arc::new(test_hub::hub(url, app_data.path()));
        let watches = Watches::default();
        watches
            .start(
                crate::transport::client().unwrap(),
                Arc::clone(&hub),
                Uuid::nil(),
                local_files::directory(&path).unwrap(),
                path.clone(),
                "school".into(),
                DEFAULT_BYTES,
            )
            .unwrap();
        fs::write(path.join("notes.md"), "A watched file received by the hub").unwrap();
        server.join().unwrap();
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
}
