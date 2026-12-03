use crate::{
    local_files::{self, DialogGate},
    transport::{Error, Result},
};
use cap_std::fs::{Dir, OpenOptions};
use serde::Serialize;
use similar::TextDiff;
use std::{
    collections::{HashMap, hash_map::Entry},
    ffi::OsString,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, State};
use uuid::Uuid;

const MAX_FILE_BYTES: usize = 64 * 1024;
const MAX_CONFIRMATION_BYTES: usize = 3_000;
const MAX_HANDLES: usize = 32;
const HANDLE_LIFETIME: Duration = Duration::from_secs(30 * 60);

#[derive(Default)]
pub(crate) struct Edits {
    files: Mutex<HashMap<Uuid, Arc<SelectedFile>>>,
    changes: Mutex<HashMap<Uuid, Change>>,
}

pub(crate) struct SelectedFile {
    selected: Instant,
    pub(crate) path: PathBuf,
    dir: Dir,
    dir_identity: same_file::Handle,
    basename: OsString,
    pub name: String,
    pub text: String,
}

struct Change {
    file: Arc<SelectedFile>,
    before: String,
    after: String,
    created: Instant,
    undo: bool,
    completed_chat: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Selection {
    file_id: Uuid,
    path: String,
    name: String,
    text: String,
}

#[derive(Serialize)]
pub(crate) struct Preview {
    id: Uuid,
    path: String,
    diff: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Applied {
    path: String,
    undo_id: Uuid,
}

#[tauri::command]
pub(crate) async fn pick_edit_file(
    app: AppHandle,
    gate: State<'_, DialogGate>,
    edits: State<'_, Edits>,
) -> Result<Option<Selection>> {
    let _dialog = gate.lock().await;
    let Some(path) = local_files::pick(&app, false, "Choose a text file for RecallOS").await else {
        return Ok(None);
    };
    let file = Arc::new(SelectedFile::open(path)?);
    let file_id = Uuid::new_v4();
    let selection = Selection {
        file_id,
        path: file.display_path(),
        name: file.name.clone(),
        text: file.text.clone(),
    };
    let mut files = edits.files.lock().expect("edit files lock poisoned");
    files.retain(|_, value| value.selected.elapsed() < HANDLE_LIFETIME);
    if files.len() >= MAX_HANDLES {
        return Err(too_many());
    }
    files.insert(file_id, file);
    Ok(Some(selection))
}

#[tauri::command]
pub(crate) async fn preview_file_edit(
    edits: State<'_, Edits>,
    file_id: Uuid,
    text: String,
) -> Result<Preview> {
    edits.preview(edits.file(file_id)?, text)
}

#[tauri::command]
pub(crate) async fn chat_auto_apply(
    app: AppHandle,
    gate: State<'_, DialogGate>,
    enable: Option<bool>,
) -> Result<bool> {
    let path = auto_apply_preference(&app)?;
    let _dialog = gate.lock().await;
    let active = path.is_file();
    match enable {
        Some(true) if !active => {
            if !local_files::confirm(&app, "Auto-apply Chat edits?",
                "RecallOS will apply completed Chat changes to your workspace and attached file automatically. You can undo each edit in Chat.".into(),
            ).await {
                return Ok(false);
            }
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|_| auto_apply_error())?;
            }
            let file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .map_err(|_| auto_apply_error())?;
            file.sync_all().map_err(|_| auto_apply_error())?;
            Ok(true)
        }
        Some(false) if active => {
            std::fs::remove_file(path).map_err(|_| auto_apply_error())?;
            Ok(false)
        }
        _ => Ok(active),
    }
}

fn auto_apply_preference(app: &AppHandle) -> Result<PathBuf> {
    app.path()
        .app_local_data_dir()
        .map(|dir| dir.join("chat-auto-apply"))
        .map_err(|_| auto_apply_error())
}

fn auto_apply_error() -> Error {
    Error::new(
        "chat_auto_apply",
        "RecallOS could not save the Auto-apply setting.",
    )
}

#[tauri::command]
pub(crate) async fn apply_file_edit(
    app: AppHandle,
    gate: State<'_, DialogGate>,
    edits: State<'_, Edits>,
    id: Uuid,
) -> Result<Option<Applied>> {
    let _dialog = gate.lock().await;
    let change = if edits.is_completed_chat(id) && auto_apply_preference(&app)?.is_file() {
        Some(edits.replace_confirmed(id, false)?)
    } else {
        edits.execute(&app, id, false).await?
    };
    let Some(change) = change else {
        return Ok(None);
    };
    let path = change.file.display_path();
    let undo_id = Uuid::new_v4();
    // An apply consumes one preview and creates a single inverse, even at the handle limit.
    edits
        .changes
        .lock()
        .expect("edit changes lock poisoned")
        .insert(
            undo_id,
            Change {
                file: change.file,
                before: change.after,
                after: change.before,
                created: Instant::now(),
                undo: true,
                completed_chat: false,
            },
        );
    Ok(Some(Applied { path, undo_id }))
}

#[tauri::command]
pub(crate) async fn undo_file_edit(
    app: AppHandle,
    gate: State<'_, DialogGate>,
    edits: State<'_, Edits>,
    id: Uuid,
) -> Result<Option<serde_json::Value>> {
    let _dialog = gate.lock().await;
    Ok(edits
        .execute(&app, id, true)
        .await?
        .map(|change| serde_json::json!({"path": change.file.display_path()})))
}

impl Edits {
    pub fn file(&self, id: Uuid) -> Result<Arc<SelectedFile>> {
        self.files
            .lock()
            .expect("edit files lock poisoned")
            .get(&id)
            .filter(|file| file.selected.elapsed() < HANDLE_LIFETIME)
            .cloned()
            .ok_or_else(expired)
    }

    pub fn preview(&self, file: Arc<SelectedFile>, text: String) -> Result<Preview> {
        self.create_preview(file, text, false)
    }

    pub fn completed_chat_preview(&self, file: Arc<SelectedFile>, text: String) -> Result<Preview> {
        self.create_preview(file, text, true)
    }

    fn is_completed_chat(&self, id: Uuid) -> bool {
        self.changes
            .lock()
            .expect("edit changes lock poisoned")
            .get(&id)
            .is_some_and(|change| change.completed_chat && !change.undo)
    }

    fn create_preview(
        &self,
        file: Arc<SelectedFile>,
        text: String,
        completed_chat: bool,
    ) -> Result<Preview> {
        validate_text(&text)?;
        let diff = diff(&file.text, &text)?;
        let mut changes = self.changes.lock().expect("edit changes lock poisoned");
        changes.retain(|_, value| value.created.elapsed() < HANDLE_LIFETIME);
        if changes.len() >= MAX_HANDLES {
            return Err(too_many());
        }
        let id = Uuid::new_v4();
        let path = file.display_path();
        changes.insert(
            id,
            Change {
                before: file.text.clone(),
                after: text,
                file,
                created: Instant::now(),
                undo: false,
                completed_chat,
            },
        );
        Ok(Preview { id, path, diff })
    }

    async fn execute(&self, app: &AppHandle, id: Uuid, undo: bool) -> Result<Option<Change>> {
        let (title, message) = {
            let changes = self.changes.lock().expect("edit changes lock poisoned");
            let change = changes
                .get(&id)
                .filter(|change| change.undo == undo && change.created.elapsed() < HANDLE_LIFETIME)
                .ok_or_else(expired)?;
            let title = if undo {
                "Undo RecallOS file edit"
            } else {
                "Apply RecallOS file edit"
            };
            let patch = diff(&change.before, &change.after)?;
            (
                title,
                format!("{}\n\n{patch}", change.file.display_path().escape_debug()),
            )
        };
        if !local_files::confirm(app, title, message).await {
            return Ok(None);
        }
        self.replace_confirmed(id, undo).map(Some)
    }

    fn replace_confirmed(&self, id: Uuid, undo: bool) -> Result<Change> {
        let mut changes = self.changes.lock().expect("edit changes lock poisoned");
        let Entry::Occupied(entry) = changes.entry(id) else {
            return Err(expired());
        };
        let change = entry.get();
        if change.undo != undo || change.created.elapsed() >= HANDLE_LIFETIME {
            return Err(expired());
        }
        if let Err(error) = change
            .file
            .replace(change.before.as_bytes(), change.after.as_bytes())
        {
            if !undo {
                entry.remove();
            } else if error.code == "file_conflict" {
                return Err(Error::new(
                    "file_conflict",
                    "Undo needs the file at its original location with the contents RecallOS wrote. Restore that version and try Undo again.",
                ));
            }
            return Err(error);
        }
        Ok(entry.remove())
    }
}

impl SelectedFile {
    pub(crate) fn open(path: PathBuf) -> Result<Self> {
        let parent = path
            .parent()
            .ok_or_else(file_error)?
            .canonicalize()
            .map_err(|_| file_error())?;
        let basename = path.file_name().ok_or_else(file_error)?.to_os_string();
        let name = basename.to_str().ok_or_else(file_error)?.to_string();
        let dir = local_files::directory(&parent).map_err(|_| file_error())?;
        let file =
            local_files::regular_file(&dir, Path::new(&basename)).map_err(|_| file_error())?;
        let bytes = local_files::bounded_read(&file, MAX_FILE_BYTES).map_err(|_| file_error())?;
        let text = String::from_utf8(bytes).map_err(|_| file_error())?;
        validate_text(&text)?;
        let path = parent.join(&basename);
        let dir_identity = directory_identity(&dir).map_err(|_| file_error())?;
        Ok(Self {
            selected: Instant::now(),
            path,
            dir,
            dir_identity,
            basename,
            name,
            text,
        })
    }

    fn display_path(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }

    pub(crate) fn check_snapshot(&self) -> Result<()> {
        self.checked_snapshot(self.text.as_bytes()).map(|_| ())
    }

    fn checked_snapshot(&self, expected: &[u8]) -> Result<cap_std::fs::File> {
        let parent = self.path.parent().ok_or_else(conflict)?;
        let visible_dir = local_files::directory(parent).map_err(|_| conflict())?;
        if directory_identity(&visible_dir).map_err(|_| conflict())? != self.dir_identity {
            return Err(conflict());
        }
        let latest = local_files::regular_file(&self.dir, Path::new(&self.basename))
            .map_err(|_| conflict())?;
        let observed =
            local_files::bounded_read(&latest, MAX_FILE_BYTES).map_err(|_| conflict())?;
        if observed != expected {
            return Err(conflict());
        }
        Ok(latest)
    }

    fn replace(&self, expected: &[u8], replacement: &[u8]) -> Result<()> {
        let target = Path::new(&self.basename);
        let temporary = format!(".recallos-{}.tmp", Uuid::new_v4());
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut staged = self
            .dir
            .open_with(&temporary, &options)
            .map_err(|_| write_error())?;
        let result = (|| {
            staged.write_all(replacement).map_err(|_| write_error())?;
            let current = local_files::regular_file(&self.dir, target).map_err(|_| conflict())?;
            let permissions = current.metadata().map_err(|_| write_error())?.permissions();
            if permissions.readonly() {
                return Err(write_error());
            }
            staged
                .set_permissions(permissions)
                .map_err(|_| write_error())?;
            staged.sync_all().map_err(|_| write_error())?;
            drop(staged);

            let latest = self.checked_snapshot(expected)?;
            let expected_identity =
                same_file::Handle::from_file(latest.into_std()).map_err(|_| conflict())?;
            let visible = local_files::regular_file(&self.dir, target).map_err(|_| conflict())?;
            if same_file::Handle::from_file(visible.into_std()).map_err(|_| conflict())?
                != expected_identity
            {
                return Err(conflict());
            }
            drop(expected_identity);
            drop(current);
            self.dir
                .rename(&temporary, &self.dir, target)
                .map_err(|_| write_error())
        })();
        if result.is_err() {
            let _ = self.dir.remove_file(&temporary);
        }
        result
    }
}

fn directory_identity(dir: &Dir) -> std::io::Result<same_file::Handle> {
    same_file::Handle::from_file(dir.try_clone()?.into_std_file())
}

fn validate_text(text: &str) -> Result<()> {
    if text.len() <= MAX_FILE_BYTES && !text.contains('\0') {
        return Ok(());
    }
    Err(Error::new(
        "invalid_file",
        "Choose a UTF-8 text document no larger than 64 KiB.",
    ))
}

fn diff(before: &str, after: &str) -> Result<String> {
    if before == after {
        return Err(Error::new(
            "no_changes",
            "The file proposal contains no changes.",
        ));
    }
    // Preserve lines for the diff while making control characters and invisible formatting visible.
    let escaped = |text: &str| {
        let mut visible = String::new();
        for ch in text.chars() {
            if ch == '\n' {
                visible.push(ch);
            } else {
                visible.extend(ch.escape_debug());
            }
        }
        visible
    };
    let diff = TextDiff::from_lines(&escaped(before), &escaped(after))
        .unified_diff()
        .context_radius(2)
        .to_string();
    if diff.len() > MAX_CONFIRMATION_BYTES {
        return Err(Error::new(
            "diff_too_large",
            "The edit is too large to review in one native dialog.",
        ));
    }
    Ok(diff)
}

fn file_error() -> Error {
    Error::new(
        "invalid_file",
        "Select a regular UTF-8 text file no larger than 64 KiB.",
    )
}
fn write_error() -> Error {
    Error::new(
        "file_write",
        "RecallOS could not replace the selected file.",
    )
}
fn conflict() -> Error {
    Error::new(
        "file_conflict",
        "The selected file changed. Open it again before editing.",
    )
}
fn expired() -> Error {
    Error::new(
        "expired_file_handle",
        "The local file selection or edit expired. Select the file again.",
    )
}
fn too_many() -> Error {
    Error::new(
        "file_limit",
        "Too many active file selections or edits. Try again after the older selections expire.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn only_completed_chat_proposals_qualify_for_auto_apply() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("notes.md");
        fs::write(&path, "original").unwrap();
        let file = Arc::new(SelectedFile::open(path).unwrap());
        let edits = Edits::default();
        let manual = edits
            .preview(file.clone(), "manual rewrite".into())
            .unwrap();
        let chat = edits
            .completed_chat_preview(file, "chat rewrite".into())
            .unwrap();
        assert!(!edits.is_completed_chat(manual.id));
        assert!(edits.is_completed_chat(chat.id));
        edits.replace_confirmed(chat.id, false).unwrap();
        assert!(!edits.is_completed_chat(chat.id));
    }

    #[test]
    fn native_preview_preserves_leading_diff_markers_in_file_content() {
        assert_eq!(
            diff("--- pending\n", "+++ surveyed\n").unwrap(),
            "@@ -1 +1 @@\n---- pending\n++++ surveyed\n"
        );
    }

    #[test]
    fn failed_undo_keeps_the_same_handle_until_a_successful_retry() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("notes.md");
        fs::write(&path, "original").unwrap();
        let edits = Edits::default();
        let preview = edits
            .preview(
                Arc::new(SelectedFile::open(path.clone()).unwrap()),
                "edited".into(),
            )
            .unwrap();
        let applied = edits.replace_confirmed(preview.id, false).unwrap();
        let undo_id = Uuid::new_v4();
        edits.changes.lock().unwrap().insert(
            undo_id,
            Change {
                file: applied.file,
                before: applied.after,
                after: applied.before,
                created: Instant::now(),
                undo: true,
                completed_chat: false,
            },
        );

        fs::write(&path, "edited externally").unwrap();
        assert_eq!(
            edits.replace_confirmed(undo_id, true).err().unwrap().code,
            "file_conflict"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "edited externally");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
        assert_eq!(
            edits.replace_confirmed(undo_id, true).err().unwrap().code,
            "file_conflict"
        );

        fs::write(&path, "edited").unwrap();
        edits.replace_confirmed(undo_id, true).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "original");
        assert_eq!(
            edits.replace_confirmed(undo_id, true).err().unwrap().code,
            "expired_file_handle"
        );
    }

    #[test]
    fn replaces_and_undoes_only_when_expected_bytes_match() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("notes.md");
        fs::write(&path, "first\r\n").unwrap();
        let file = SelectedFile::open(path.clone()).unwrap();
        let preview = Edits::default()
            .preview(
                Arc::new(SelectedFile::open(path.clone()).unwrap()),
                "second\n".into(),
            )
            .unwrap();
        assert!(
            preview.diff.contains("-first\\r\n+second\n"),
            "{}",
            preview.diff
        );
        fs::write(&path, "another app changed this").unwrap();
        assert_eq!(
            file.replace(b"first\r\n", b"second\n").unwrap_err().code,
            "file_conflict"
        );
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "another app changed this"
        );
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
        fs::write(&path, "first\r\n").unwrap();
        file.replace(b"first\r\n", b"second\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "second\n");
        file.replace(b"second\n", b"first\r\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "first\r\n");
    }

    #[cfg(unix)]
    #[test]
    fn rejects_file_and_directory_replacements_after_selection() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("editable");
        fs::create_dir(&parent).unwrap();
        let path = parent.join("notes.md");
        fs::write(&path, "original").unwrap();
        let file = SelectedFile::open(path.clone()).unwrap();
        let outside = root.path().join("outside.md");
        fs::write(&outside, "original").unwrap();
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&outside, &path).unwrap();
        assert_eq!(
            file.replace(b"original", b"edited").unwrap_err().code,
            "file_conflict"
        );
        assert_eq!(fs::read_to_string(&outside).unwrap(), "original");
        assert!(SelectedFile::open(path.clone()).is_err());

        fs::remove_file(&path).unwrap();
        fs::write(&path, "original").unwrap();
        let moved = root.path().join("moved");
        fs::rename(&parent, &moved).unwrap();
        fs::create_dir(&parent).unwrap();
        fs::write(&path, "original").unwrap();
        assert_eq!(
            file.replace(b"original", b"edited").unwrap_err().code,
            "file_conflict"
        );
        assert_eq!(
            fs::read_to_string(moved.join("notes.md")).unwrap(),
            "original"
        );
    }
}
