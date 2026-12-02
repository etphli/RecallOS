#!/bin/sh
# Run from the extracted RecallOS release archive.
set -eu
cd "$(dirname "$0")"
if [ "$(id -u)" -ne 0 ]; then
  echo 'Run this installer with sudo.' >&2
  exit 1
fi
test -x ./recallos-hub
./recallos-hub --help >/dev/null
getent passwd recallos >/dev/null || useradd --system --user-group --home-dir /var/lib/recallos --shell /usr/sbin/nologin recallos
install -d -m 0755 /usr/local/lib/recallos
for binary in ./recallos-*; do
  if [ -f "$binary" ] && [ -x "$binary" ]; then
    install -m 0755 "$binary" "/usr/local/lib/recallos/${binary##*/}.new"
    mv -f "/usr/local/lib/recallos/${binary##*/}.new" "/usr/local/lib/recallos/${binary##*/}"
  fi
done
install -m 0644 recallos-hub.service /etc/systemd/system/recallos-hub.service
if [ -f recallos-connector@.service ]; then
  sed 's|/usr/local/bin/recallos-pi-browser-bridge|/usr/local/lib/recallos/recallos-pi-browser-bridge|' \
    recallos-connector@.service > /etc/systemd/system/recallos-connector@.service
fi
systemctl daemon-reload
systemctl enable recallos-hub.service
systemctl restart recallos-hub.service
for attempt in 1 2 3 4 5; do
  if curl --fail --silent http://127.0.0.1:8765/health; then
    echo
    systemctl try-restart 'recallos-connector@*.service'
    exit 0
  fi
  sleep 1
done
journalctl -u recallos-hub.service --no-pager -n 12 >&2
exit 1
