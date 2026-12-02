#!/bin/sh
# Enable per-domain ingestion and profile synthesis after the hub is installed.
set -eu
if [ "$(id -u)" -ne 0 ] || [ "$#" -ne 1 ]; then
  echo 'Usage: sudo ./enable-codex-worker.sh school,projects,personal' >&2
  exit 1
fi
unit=recallos-hub.service
conf=/etc/systemd/system/recallos-hub.service.d/50-codex-worker.conf
install -d -m 0755 /etc/systemd/system/recallos-hub.service.d
exec 9>/run/lock/recallos-codex-worker.lock
flock 9
if [ -s "$conf" ]; then
  echo "The worker is already configured. Manage its domain grants in AI & Access."
  exit 0
fi
worker_id=$(sudo -u recallos /usr/local/lib/recallos/recallos-hub \
  --database /var/lib/recallos/hub.sqlite client create --name 'Pi Codex worker' \
  --domains "$1" --write-policy auto_with_undo |
  python3 -c 'import json,sys,uuid; print(uuid.UUID(json.load(sys.stdin)["client"]["id"]))')
tmp=$(mktemp "${conf}.XXXXXX")
trap 'rm -f "$tmp"' EXIT
printf '[Service]\nEnvironment=RECALLOS_CODEX_WORKER_CLIENT_ID=%s\n' "$worker_id" > "$tmp"
chmod 0644 "$tmp"
mv "$tmp" "$conf"
systemctl daemon-reload
systemctl restart "$unit"
echo "Codex worker enabled. Sign in as the recallos service account to process graph changes."
