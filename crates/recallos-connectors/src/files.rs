use std::{
    fs::{self, File},
    path::{Path, PathBuf},
};

use async_trait::async_trait;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;
use url::Url;
use walkdir::WalkDir;

use crate::{
    ConnectorSync, Error, IngestedRecord, MAX_FILE_BYTES, Result, Scope, SyncResult, document,
};

pub struct LocalFiles {
    root: PathBuf,
    root_id: String,
    scope: Scope,
    max_bytes: usize,
}

impl LocalFiles {
    pub fn new(root: PathBuf, root_id: String, scope: Scope, max_bytes: usize) -> Result<Self> {
        if root_id.is_empty() || max_bytes == 0 || max_bytes > MAX_FILE_BYTES {
            return Err(Error::Configuration);
        }
        let root = fs::canonicalize(root).map_err(|_| Error::Io)?;
        if !root.is_dir() {
            return Err(Error::Configuration);
        }
        Ok(Self {
            root,
            root_id,
            scope,
            max_bytes,
        })
    }

    pub fn watch(&self, changed: mpsc::Sender<()>) -> Result<RecommendedWatcher> {
        // One pending notification is enough. The consumer rescans to reconcile all changes.
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                if event.is_err() || event.is_ok_and(|event| !event.kind.is_access()) {
                    let _ = changed.try_send(());
                }
            })
            .map_err(|_| Error::Watch)?;
        watcher
            .watch(&self.root, RecursiveMode::Recursive)
            .map_err(|_| Error::Watch)?;
        Ok(watcher)
    }

    fn scan(&self) -> Result<SyncResult> {
        let mut result = SyncResult::default();
        let entries = WalkDir::new(&self.root)
            .follow_links(false)
            .sort_by_file_name()
            .into_iter()
            .filter_entry(|entry| {
                entry.depth() == 0 || !ignored(entry.file_name().to_str().unwrap_or_default())
            });
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    result.warnings += 1;
                    continue;
                }
            };
            if !entry.file_type().is_file() || !document::supported(entry.path()) {
                continue;
            }
            match self.record(entry.path()) {
                Ok(record) => result.push(record)?,
                Err(Error::Format | Error::Io | Error::Limit) => result.warnings += 1,
                Err(error) => return Err(error),
            }
        }
        Ok(result)
    }

    fn record(&self, path: &Path) -> Result<IngestedRecord> {
        // Recheck containment after discovery. A stale entry must not index another root.
        let resolved = fs::canonicalize(path).map_err(|_| Error::Io)?;
        if resolved != path || !resolved.starts_with(&self.root) {
            return Err(Error::Io);
        }
        let relative = path.strip_prefix(&self.root).map_err(|_| Error::Io)?;
        let parts: Vec<&str> = relative
            .components()
            .map(|part| part.as_os_str().to_str().ok_or(Error::Format))
            .collect::<Result<_>>()?;
        let title = parts.last().ok_or(Error::Format)?;
        let identity = format!("{}:{}", self.root_id, parts.join("/"));
        let bytes =
            document::read_bounded(File::open(path).map_err(|_| Error::Io)?, self.max_bytes)?;
        let mut record = IngestedRecord::new("local_fs", identity, &self.scope, "file", title);
        record.raw_text = document::extract(path, "", &bytes)?;
        let mut uri = Url::parse("device://file/").map_err(|_| Error::Configuration)?;
        uri.set_host(Some(&self.scope.device))
            .map_err(|_| Error::Configuration)?;
        let file_url = Url::from_file_path(path).map_err(|_| Error::Format)?;
        uri.set_path(file_url.path());
        record.raw_uri = Some(uri.into());
        record
            .metadata
            .insert("relative_path".into(), parts.join("/").into());
        Ok(record)
    }
}

#[async_trait]
impl ConnectorSync for LocalFiles {
    async fn sync(&self, _: Option<&str>) -> Result<SyncResult> {
        // File reads and document parsing run on the caller's blocking pool.
        let source = Self {
            root: self.root.clone(),
            root_id: self.root_id.clone(),
            scope: self.scope.clone(),
            max_bytes: self.max_bytes,
        };
        tokio::task::spawn_blocking(move || source.scan())
            .await
            .map_err(|_| Error::Io)?
    }
}

fn ignored(name: &str) -> bool {
    matches!(
        name,
        ".git" | "node_modules" | "target" | "build" | ".next" | ".DS_Store"
    )
}
