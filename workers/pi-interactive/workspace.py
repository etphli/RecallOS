#!/usr/bin/env python3
"""Run the opt-in Pi browser session and import explicit downloads."""
import argparse
from contextlib import contextmanager
import fcntl
import http.client
import json
import os
from pathlib import Path
import secrets
import select
import shutil
import signal
import socket
import stat
import struct
import subprocess
import sys
import tempfile
import time

UNIT = "recallos-pi-interactive.service"
NAME = "recallos-pi-interactive"
HOST = "127.0.0.1"
VNC_PORT = 15901
WEB_PORT = 16081
MAX_EXPORT_BYTES = 20 * 1024 * 1024
FORMATS = {
    "outlook_export": {".eml", ".ics"},
    "onenote_export": {
        ".pdf", ".png", ".jpg", ".jpeg", ".docx", ".md", ".markdown", ".txt", ".htm", ".html",
    },
}


class WorkspaceError(Exception):
    pass


def private_directory(path):
    path.mkdir(mode=0o700, parents=True, exist_ok=True)
    details = path.lstat()
    if not stat.S_ISDIR(details.st_mode) or details.st_uid != os.getuid() or details.st_mode & 0o077:
        raise WorkspaceError(f"Expected a private directory owned by this user at {path}")


@contextmanager
def file_lock(path, mode):
    fd = os.open(path, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
    try:
        fcntl.flock(fd, mode)
        yield
    finally:
        os.close(fd)


def systemctl(*args, **kwargs):
    return subprocess.run(["systemctl", "--user", *args, UNIT], **kwargs)


class Workspace:
    def __init__(self, root, runtime):
        self.root = root
        self.vault = root / "vault"
        self.clear = root / "unlocked"
        self.home = self.clear / "browser"
        self.downloads = self.home / "Downloads"
        self.runtime = runtime

    def is_unlocked(self):
        result = subprocess.run(
            ["findmnt", "-rn", "--mountpoint", self.clear, "-o", "SOURCE,FSTYPE"],
            check=False, text=True, capture_output=True,
        )
        if result.returncode == 1:
            return False
        result.check_returncode()
        if result.stdout.split() != [NAME, "fuse.gocryptfs"]:
            raise WorkspaceError(f"Unexpected mount at {self.clear}")
        return True

    def open(self):
        if not sys.stdin.isatty():
            raise WorkspaceError("Open the workspace from a terminal using ssh -t")
        if self.is_unlocked():
            raise WorkspaceError("The vault is already mounted. Run lock to recover an abandoned session.")
        private_directory(self.vault)
        private_directory(self.clear)
        if any(self.clear.iterdir()):
            raise WorkspaceError(f"The unmounted workspace must be empty at {self.clear}")
        try:
            if not (self.vault / "gocryptfs.conf").is_file():
                subprocess.run(["gocryptfs", "-init", self.vault], check=True)
            subprocess.run(
                ["gocryptfs", "-nosyslog", "-fsname", NAME, self.vault, self.clear],
                check=True,
            )
            if not self.is_unlocked():
                raise WorkspaceError("Vault unlock did not produce the expected encrypted mount")
            systemctl("start", check=True)
            code = (self.runtime / "viewer-code").read_text().strip()
            print(f"Workspace ready. Open http://{HOST}:{WEB_PORT}/vnc.html")
            print(f"Viewer code for this session: {code}")
            print(f"Save approved exports to {self.downloads}")
            print("Press Ctrl+C to close and lock.", flush=True)
            while systemctl("is-active", "--quiet").returncode == 0:
                readable, _, _ = select.select([sys.stdin], [], [], 1)
                if readable and not sys.stdin.readline():
                    return
            if systemctl("is-failed", "--quiet").returncode == 0:
                raise WorkspaceError(f"The browser service stopped. Check journalctl --user -u {UNIT}")
        finally:
            # A second interrupt should not skip service shutdown or unmount.
            for signum in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
                signal.signal(signum, signal.SIG_IGN)
            self.lock()

    def lock(self):
        systemctl("stop", check=True)
        with file_lock(self.root / "import.lock", fcntl.LOCK_EX):
            if self.is_unlocked():
                unmount = shutil.which("fusermount3") or shutil.which("fusermount")
                if not unmount:
                    raise WorkspaceError("Install fuse3 to lock the vault")
                subprocess.run([unmount, "-u", self.clear], check=True)
                if self.is_unlocked():
                    raise WorkspaceError("The vault is still mounted")
        print("Workspace locked.", flush=True)

    def import_download(self, config_path, filename, worker):
        if filename in {"", ".", ".."} or Path(filename).name != filename:
            raise WorkspaceError("Specify one filename from the workspace Downloads folder")
        with file_lock(self.root / "import.lock", fcntl.LOCK_SH):
            if not self.is_unlocked():
                raise WorkspaceError("Unlock the workspace before importing")
            with config_path.open("rb") as original:
                raw = original.read(65537)
            if len(raw) > 65536:
                raise WorkspaceError("Worker config exceeds 64 KiB")
            config = json.loads(raw)
            source = config.get("source") if isinstance(config, dict) else None
            kind = source.get("type") if isinstance(source, dict) else None
            if not isinstance(kind, str) or kind not in FORMATS:
                raise WorkspaceError("Use an outlook_export or onenote_export worker config")
            if Path(filename).suffix.lower() not in FORMATS[kind]:
                raise WorkspaceError(f"Unsupported {kind} file type")

            with tempfile.TemporaryDirectory(prefix="import-", dir=self.clear) as staged:
                staged = Path(staged)
                export = staged / "export" / filename
                private_directory(export.parent)
                copy_download(self.downloads, filename, export)
                source["path"] = str(export)
                staged_config = staged / "connector.json"
                staged_config.write_text(json.dumps(config))
                subprocess.run([worker, "run", staged_config, "--once"], check=True)


def copy_download(downloads, filename, destination):
    dir_fd = os.open(downloads, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        fd = os.open(filename, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=dir_fd)
    finally:
        os.close(dir_fd)
    with os.fdopen(fd, "rb") as source:
        before = os.fstat(source.fileno())
        if not stat.S_ISREG(before.st_mode) or not 0 < before.st_size <= MAX_EXPORT_BYTES:
            raise WorkspaceError("Select a completed regular export up to 20 MiB")
        data = source.read(MAX_EXPORT_BYTES + 1)
        after = os.fstat(source.fileno())
        if len(data) != before.st_size or after.st_mtime_ns != before.st_mtime_ns:
            raise WorkspaceError("The export changed while reading. Wait for the download, then retry.")
    destination.write_bytes(data)


def browser_environment(workspace):
    for folder in (
        workspace.home, workspace.downloads, workspace.home / "profile" / "Default",
        workspace.home / "cache", workspace.home / "config", workspace.home / "data",
        workspace.home / "state", workspace.runtime / "tmp",
    ):
        private_directory(folder)
    prefs = workspace.home / "profile" / "Default" / "Preferences"
    if not prefs.exists():
        with prefs.open("x") as file:
            json.dump({
                "credentials_enable_service": False,
                "profile": {"password_manager_enabled": False},
                "download": {"default_directory": str(workspace.downloads)},
                "savefile": {"default_directory": str(workspace.downloads)},
            }, file)
    return {
        "PATH": "/usr/bin:/bin",
        "LANG": os.environ.get("LANG", "C.UTF-8"),
        "HOME": str(workspace.home),
        "XDG_CONFIG_HOME": str(workspace.home / "config"),
        "XDG_CACHE_HOME": str(workspace.home / "cache"),
        "XDG_DATA_HOME": str(workspace.home / "data"),
        "XDG_STATE_HOME": str(workspace.home / "state"),
        "XDG_RUNTIME_DIR": str(workspace.runtime),
        # Chromium puts its Unix singleton socket under TMPDIR. Keep that path short.
        "TMPDIR": str(workspace.runtime / "tmp"),
        "DBUS_SESSION_BUS_ADDRESS": "disabled:",
        "XAUTHORITY": str(workspace.runtime / "Xauthority"),
    }


def start_display(launch, env):
    # Xauthority family 65535 matches the display number selected by Xvfb.
    fields = (b"", b"", b"MIT-MAGIC-COOKIE-1", secrets.token_bytes(16))
    Path(env["XAUTHORITY"]).write_bytes(
        struct.pack(">H", 65535) +
        b"".join(struct.pack(">H", len(field)) + field for field in fields)
    )
    read_fd, write_fd = os.pipe()
    try:
        with os.fdopen(read_fd, "rb") as display:
            launch(
                "Xvfb", "-displayfd", str(write_fd), "-auth", env["XAUTHORITY"],
                "-screen", "0", "1440x900x24", "-nolisten", "tcp",
                pass_fds=(write_fd,),
            )
            if not select.select([display], [], [], 10)[0]:
                raise WorkspaceError("Xvfb did not allocate a display")
            number = os.read(display.fileno(), 16).strip()
    finally:
        os.close(write_fd)
    if not number.isdigit():
        raise WorkspaceError("Xvfb returned an invalid display number")
    env["DISPLAY"] = f":{number.decode('ascii')}"


def verify_viewer():
    with socket.create_connection((HOST, VNC_PORT), timeout=0.5) as vnc:
        if not vnc.recv(12).startswith(b"RFB "):
            return False
    viewer = http.client.HTTPConnection(HOST, WEB_PORT, timeout=0.5)
    try:
        viewer.request("GET", "/vnc.html")
        response = viewer.getresponse()
        return response.status == 200 and b"noVNC" in response.read(65536)
    finally:
        viewer.close()


def chromium_is_visible(env):
    result = subprocess.run(
        ["xprop", "-root", "_NET_CLIENT_LIST"], env=env, capture_output=True, text=True,
        timeout=2,
    )
    return result.returncode == 0 and "0x" in result.stdout


def serve(workspace):
    if not workspace.is_unlocked():
        raise WorkspaceError("Unlock the vault using the SSH open command")
    private_directory(workspace.runtime)
    runtime_type = subprocess.check_output(
        ["findmnt", "-rn", "--target", workspace.runtime, "-o", "FSTYPE"], text=True,
    ).strip()
    if runtime_type != "tmpfs":
        raise WorkspaceError("The systemd user runtime directory must be on tmpfs")
    env = browser_environment(workspace)
    processes = []
    chromium = shutil.which("chromium", path=env["PATH"]) or shutil.which("chromium-browser", path=env["PATH"])
    if chromium is None:
        raise WorkspaceError("Install Chromium before opening the workspace")

    def launch(*command, **kwargs):
        process = subprocess.Popen(
            command, env=env, cwd=workspace.home, stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, **kwargs,
        )
        processes.append((command[0], process))
        return process

    def check_processes():
        for name, process in processes:
            result = process.poll()
            if result is not None:
                if name == chromium and result == 0:
                    raise KeyboardInterrupt
                raise WorkspaceError(f"{name} exited with status {result}")

    try:
        # Claim neither port if the Pi already uses one of them.
        for port in (VNC_PORT, WEB_PORT):
            with socket.socket() as probe:
                probe.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
                probe.bind((HOST, port))
        start_display(launch, env)
        launch("openbox", "--sm-disable")
        code_path = workspace.runtime / "viewer-code"
        code_path.write_text("".join(secrets.choice(
            "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"
        ) for _ in range(8)) + "\n")
        launch(
            "x11vnc", "-localhost", "-no6", "-rfbport", str(VNC_PORT), "-rfbportv6", "0",
            "-passwdfile", str(code_path), "-forever", "-noremote", "-novncconnect",
            "-noclipboard", "-nosel", "-noxdamage",
        )
        launch(
            chromium, f"--user-data-dir={workspace.home / 'profile'}",
            "--ozone-platform=x11", "--no-first-run", "--no-default-browser-check",
            "--disable-sync", "--disable-crash-reporter", "--start-maximized",
            Path(__file__).resolve().with_name("start.html").as_uri(),
        )
        launch("websockify", "--web", "/usr/share/novnc", f"{HOST}:{WEB_PORT}", f"{HOST}:{VNC_PORT}")

        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            check_processes()
            try:
                if chromium_is_visible(env) and verify_viewer():
                    break
            except (OSError, http.client.HTTPException):
                pass
            time.sleep(0.2)
        else:
            raise WorkspaceError("Chromium or the loopback viewer did not become ready")

        address = os.environ["NOTIFY_SOCKET"]
        with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as notify:
            notify.sendto(b"READY=1", "\0" + address[1:] if address.startswith("@") else address)
        while True:
            check_processes()
            time.sleep(0.5)
    finally:
        for signum in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            signal.signal(signum, signal.SIG_IGN)
        for _, process in reversed(processes):
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=4)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()


def interrupt(*_):
    raise KeyboardInterrupt


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    options = parser.add_subparsers(dest="command", required=True, metavar="{open,lock,import}")
    options.add_parser("open", help="unlock and open the workspace over SSH")
    options.add_parser("lock", help="lock the vault after an abandoned SSH session")
    importer = options.add_parser("import", help="import one approved file from Downloads")
    importer.add_argument("config", type=Path, help="path to the connector worker config")
    importer.add_argument("filename", help="completed download basename")
    options.add_parser("serve")
    args = parser.parse_args()

    if os.geteuid() == 0:
        raise WorkspaceError("Use the non-root Linux account that operates the workspace")
    runtime = Path(os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}")) / NAME
    workspace = Workspace(Path.home() / ".local/share/recallos/pi-interactive", runtime)
    private_directory(workspace.root)
    for signum in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(signum, interrupt)
    if args.command == "serve":
        serve(workspace)
    elif args.command == "import":
        worker = shutil.which("recallos-pi-browser-bridge") or "/usr/local/lib/recallos/recallos-pi-browser-bridge"
        workspace.import_download(args.config, args.filename, worker)
    else:
        try:
            with file_lock(workspace.root / "session.lock", fcntl.LOCK_EX | fcntl.LOCK_NB):
                workspace.open() if args.command == "open" else workspace.lock()
        except BlockingIOError as error:
            raise WorkspaceError("The workspace is already open in another SSH session") from error


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        pass
    except (WorkspaceError, OSError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(f"RecallOS workspace: {error}")
