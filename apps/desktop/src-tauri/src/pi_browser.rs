use crate::{
    connection::Desktop,
    local_files::DialogGate,
    transport::{Error, Result},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    net::IpAddr,
    num::NonZeroU16,
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager, State};

const REMOTE_PORT: u16 = 16081;
const OPEN_WORKSPACE: &str = "~/.local/bin/recallos-pi-interactive open";

#[derive(Clone, Copy, Deserialize, Serialize, Ord, PartialOrd, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SchoolService {
    Outlook,
    OneNote,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BrowserSignInChange {
    pairing_id: uuid::Uuid,
    service: SchoolService,
    confirmed: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BrowserSignIns {
    pairing_id: uuid::Uuid,
    sign_ins: BTreeMap<SchoolService, u64>,
}

#[tauri::command]
pub(crate) async fn pi_browser_sign_ins(
    app: AppHandle,
    desktop: State<'_, Desktop>,
    gate: State<'_, DialogGate>,
    change: Option<BrowserSignInChange>,
) -> Result<BrowserSignIns> {
    let _guard = gate.lock().await;
    let hub = desktop.hub().await?;
    let dir = app
        .path()
        .app_local_data_dir()
        .map_err(|_| browser_status_error())?;
    let path = dir.join(format!("pi-browser-{}.json", hub.pairing_id));
    let mut sign_ins: BTreeMap<SchoolService, u64> = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| browser_status_error())?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
        Err(_) => return Err(browser_status_error()),
    };
    if let Some(change) = change {
        if change.pairing_id != hub.pairing_id || hub.stopped.is_cancelled() {
            return Err(Error::changed());
        }
        if change.confirmed {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| browser_status_error())?;
            sign_ins.insert(change.service, now.as_secs());
        } else {
            sign_ins.remove(&change.service);
        }
        let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|_| browser_status_error())?;
        serde_json::to_writer(&mut file, &sign_ins).map_err(|_| browser_status_error())?;
        file.as_file()
            .sync_all()
            .map_err(|_| browser_status_error())?;
        file.persist(&path).map_err(|_| browser_status_error())?;
    }
    Ok(BrowserSignIns {
        pairing_id: hub.pairing_id,
        sign_ins,
    })
}

fn browser_status_error() -> Error {
    Error::new(
        "pi_browser_status",
        "Could not save or read the Pi browser sign-in status.",
    )
}

fn ssh_destination(host: &str, user: Option<&str>) -> Result<String> {
    let valid_host = host.parse::<IpAddr>().is_ok()
        || (host.len() <= 253
            && host
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            && host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-')));
    let valid_user = user.is_none_or(|value| {
        value.len() <= 64
            && value
                .as_bytes()
                .first()
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
            && value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    });
    if !valid_host || !valid_user {
        return Err(Error::new(
            "pi_address",
            "Enter a valid Pi host and SSH username.",
        ));
    }
    Ok(user.map_or_else(|| host.to_owned(), |user| format!("{user}@{host}")))
}

#[tauri::command]
pub(crate) async fn start_pi_browser(
    host: String,
    user: Option<String>,
    port: NonZeroU16,
) -> Result<()> {
    let destination = ssh_destination(&host, user.as_deref())?;
    let forward = format!("127.0.0.1:{port}:127.0.0.1:{REMOTE_PORT}");
    tauri::async_runtime::spawn_blocking(move || launch_terminal(&forward, &destination))
        .await
        .map_err(|_| terminal_error())?
        .map_err(|_| terminal_error())
}

fn terminal_error() -> Error {
    Error::new("pi_terminal", "Could not open the Pi session in Terminal. Copy the SSH command and run it in your terminal.")
}

#[cfg(target_os = "macos")]
fn launch_terminal(forward: &str, destination: &str) -> std::io::Result<()> {
    use std::{io::Write, os::unix::fs::PermissionsExt};
    let mut script = tempfile::Builder::new()
        .prefix("RecallOS-Pi-")
        .suffix(".command")
        .tempfile()?;
    script
        .as_file()
        .set_permissions(std::fs::Permissions::from_mode(0o700))?;
    writeln!(script,
        "#!/bin/sh\nrm -f -- \"$0\"\nprintf '%s\\n\\n' 'Create or unlock your Pi browser vault below.' 'RecallOS opens the viewer when it is ready. Use the code printed here.'\nexec /usr/bin/ssh -t -o ExitOnForwardFailure=yes -o ServerAliveInterval=15 -o ServerAliveCountMax=3 -L '{forward}' -- '{destination}' '{OPEN_WORKSPACE}'"
    )?;
    let (file, path) = script.keep().map_err(|err| err.error)?;
    drop(file);
    let status = Command::new("/usr/bin/open")
        .args(["-a", "Terminal"])
        .arg(&path)
        .status();
    match status {
        Ok(status) if status.success() => Ok(()),
        _ => {
            let _ = std::fs::remove_file(path);
            Err(std::io::Error::other("Terminal launch failed"))
        }
    }
}

#[cfg(windows)]
fn launch_terminal(forward: &str, destination: &str) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    let root = std::env::var_os("SystemRoot")
        .ok_or_else(|| std::io::Error::other("Missing Windows system directory"))?;
    Command::new(std::path::PathBuf::from(root).join("System32/OpenSSH/ssh.exe"))
        .args([
            "-t",
            "-o",
            "ExitOnForwardFailure=yes",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=3",
            "-L",
            forward,
            "--",
            destination,
            OPEN_WORKSPACE,
        ])
        .creation_flags(0x00000010) // CREATE_NEW_CONSOLE
        .spawn()?;
    Ok(())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn launch_terminal(_: &str, _: &str) -> std::io::Result<()> {
    Err(std::io::Error::other(
        "No terminal launcher on this platform",
    ))
}

pub(crate) async fn viewer_ready(url: &str) -> bool {
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(2))
        .build()
    else {
        return false;
    };
    let Ok(mut response) = client.get(url).send().await else {
        return false;
    };
    if !response.status().is_success() {
        return false;
    }
    let mut html = Vec::new();
    while html.len() < 64 * 1024 {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                let remaining = (64 * 1024 - html.len()).min(chunk.len());
                html.extend_from_slice(&chunk[..remaining]);
                if html
                    .windows(b"<title>noVNC".len())
                    .any(|window| window == b"<title>noVNC")
                {
                    return true;
                }
            }
            _ => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pi_terminal_accepts_aliases_and_rejects_arguments_or_shell_input() {
        assert_eq!(ssh_destination("my-pi", None).unwrap(), "my-pi");
        assert_eq!(
            ssh_destination("fd7a:115c:a1e0::1", Some("pi")).unwrap(),
            "pi@fd7a:115c:a1e0::1"
        );
        for host in [
            "-oProxyCommand=foo",
            "pi'host",
            "pi host",
            "https://pi",
            "pi\ntrue",
        ] {
            assert!(ssh_destination(host, None).is_err());
        }
        assert!(ssh_destination("my-pi", Some("pi@other")).is_err());
    }
}
