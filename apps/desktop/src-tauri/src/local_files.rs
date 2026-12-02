use cap_fs_ext::{DirExt, FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, File, OpenOptions},
};
use std::{
    io::{self, Read},
    path::{Component, Path, PathBuf},
};
use tauri::AppHandle;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
use tokio::sync::{oneshot, Mutex};

pub(crate) type DialogGate = Mutex<()>;

pub(crate) async fn pick(app: &AppHandle, folder: bool, title: &str) -> Option<PathBuf> {
    let (send, receive) = oneshot::channel();
    let picker = app.dialog().file().set_title(title);
    let done = move |result| {
        let _ = send.send(result);
    };
    if folder {
        picker.pick_folder(done);
    } else {
        picker.pick_file(done);
    }
    receive.await.ok().flatten()?.into_path().ok()
}

pub(crate) async fn confirm(app: &AppHandle, title: &str, message: String) -> bool {
    let (send, receive) = oneshot::channel();
    app.dialog()
        .message(message)
        .title(title)
        .buttons(MessageDialogButtons::OkCancel)
        .show(move |approved| {
            let _ = send.send(approved);
        });
    receive.await.unwrap_or(false)
}

pub(crate) fn directory(path: &Path) -> io::Result<Dir> {
    Dir::open_ambient_dir(path, ambient_authority())
}

pub(crate) fn regular_file(root: &Dir, relative: &Path) -> io::Result<File> {
    let mut components = relative.components().peekable();
    let mut dir = root.try_clone()?;
    while let Some(Component::Normal(name)) = components.next() {
        #[cfg(windows)]
        if name.to_string_lossy().contains(':') {
            break;
        }
        if components.peek().is_some() {
            dir = dir.open_dir_nofollow(name)?;
            continue;
        }
        if !dir.symlink_metadata(name)?.is_file() {
            break;
        }
        let mut options = OpenOptions::new();
        options.read(true).follow(FollowSymlinks::No);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NONBLOCK);
        }
        let file = dir.open_with(name, &options)?;
        let metadata = file.metadata()?;
        if metadata.is_file() && metadata.nlink() == 1 {
            return Ok(file);
        }
        break;
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "expected a regular file inside the selected directory",
    ))
}

pub(crate) fn bounded_read(file: &File, bytes: usize) -> io::Result<Vec<u8>> {
    let mut content = Vec::new();
    file.take((bytes + 1) as u64).read_to_end(&mut content)?;
    if content.len() > bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file exceeds size limit",
        ));
    }
    Ok(content)
}
