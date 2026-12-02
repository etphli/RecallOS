#!/bin/sh
set -eu
umask 077

if [ "$(uname -s)" != Linux ] || [ "$(id -u)" = 0 ]; then
    echo 'Run this on the Pi as the non-root SSH account that will operate Chromium.' >&2
    exit 1
fi

cd "$(dirname "$0")"
for program in python3 gocryptfs findmnt fusermount3 Xvfb xprop openbox x11vnc websockify systemctl; do
    if ! command -v "$program" >/dev/null; then
        echo "Missing $program. Install the dependencies in docs/pi-interactive.md." >&2
        exit 1
    fi
done
if ! command -v chromium >/dev/null && ! command -v chromium-browser >/dev/null; then
    echo 'Install the Pi distribution’s Chromium package.' >&2
    exit 1
fi
test -r /usr/share/novnc/vnc.html
systemctl --user show-environment >/dev/null
if systemctl --user --quiet is-active recallos-pi-interactive.service; then
    echo 'Close and lock the workspace before reinstalling.' >&2
    exit 1
fi

mkdir -p "$HOME/.local/lib/recallos/pi-interactive" "$HOME/.local/bin" "$HOME/.config/systemd/user"
install -m 0755 workspace.py "$HOME/.local/lib/recallos/pi-interactive/workspace.py"
install -m 0644 start.html "$HOME/.local/lib/recallos/pi-interactive/start.html"
ln -sfn ../lib/recallos/pi-interactive/workspace.py "$HOME/.local/bin/recallos-pi-interactive"
install -m 0644 systemd/recallos-pi-interactive.service "$HOME/.config/systemd/user/recallos-pi-interactive.service"
systemctl --user daemon-reload
echo 'Workspace installed. Open it from your computer using the SSH command in docs/pi-interactive.md.'
