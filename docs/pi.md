# Run the private RecallOS hub on a Raspberry Pi

Use Raspberry Pi OS Bookworm or later with a 64-bit ARM or 32-bit ARMv7 userland. Check with `dpkg --print-architecture`. Pick the `aarch64` release archive for `arm64` or the `armv7` archive for `armhf`. The desktop and hub can use different architectures.

1. Download your archive and `SHA256SUMS` from the same GitHub release. In the download folder, run `sha256sum --check --ignore-missing SHA256SUMS` and confirm your archive is listed as OK.
2. Extract it into an empty directory and run `sudo ./install.sh` there. The installer uses a dedicated system account, installs the hub binaries under `/usr/local/lib/recallos`, starts the service, and checks its response at `http://127.0.0.1:8765/health`.
3. For tailnet access, choose an unused HTTPS port. For example, after inspecting `tailscale serve status`, run `sudo tailscale serve --bg --https=8765 http://127.0.0.1:8765`. Use the HTTPS address printed by Tailscale when pairing.
4. Create the desktop administrator on the Pi. Run the following in a private terminal. The JSON token is shown once.

```sh
sudo -u recallos /usr/local/lib/recallos/recallos-hub \
  --database /var/lib/recallos/hub.sqlite client create --name desktop --admin
```

Enter the address and token in the desktop app. Use AI & Access to issue a separate limited token for each external app. The Pi stores its database in `/var/lib/recallos`. The service starts at boot. To inspect its status, run `systemctl status recallos-hub`.

Text search uses a built-in SQLite word-vector index on the hub. Connector imports update it automatically. The index uses no model download, external service, or additional search credentials. The first start after upgrading to database schema 5 backfills the index from existing search rows. The backfill time and index size grow with the number of indexed passages.

### Connect over SSH

When Tailscale HTTPS Serve is unavailable, use SSH forwarding to reach the same loopback listener. In a terminal on the desktop, run:

```sh
ssh -NT -o ExitOnForwardFailure=yes -L 127.0.0.1:18765:127.0.0.1:8765 PI_USER@PI_TAILSCALE_HOST
```

Keep this terminal open and pair the desktop with `http://127.0.0.1:18765`. The public demo never needs the hub token.

## Use the Mac's Codex account for Chat

Pair the desktop with the Pi and open **Chat**. Click the model button beside **Attach a text file** and choose **This Mac** under **Run on**. Type to find a model, then use the arrow keys and Enter to select it. Choose **Standard** or, for models that offer priority service, **Fast**. The button shows your selection before you send, and the desktop remembers your choices for this hub.

The Mac uses its own Codex CLI and sign-in for messages you send. The Pi supplies graph context under the desktop's domain grants. The model names in this screenshot come from a test catalog. Your picker shows the models available on the selected host.

![RecallOS Chat model picker with search, host selection and speed controls](images/chat-model-picker.png)

Run `codex login status` on the Mac to check its account. If it is signed out, run `codex login` on the Mac and complete the sign-in. This setup works with the Pi's Codex account signed out. Inference uses the Codex provider, and graph edits still require review in RecallOS. Upgrade both the desktop and hub to v0.3.0 or later for this mode.

## Enable Codex on the Pi

Install Codex CLI on the Pi, or use a hub host that already has it. With npm, a dedicated installation prefix keeps the service independent of interactive shell settings.

```sh
sudo npm install --prefix /opt/recallos @openai/codex
sudo -u recallos -H env HOME=/var/lib/recallos /opt/recallos/node_modules/.bin/codex login --device-auth
```

Complete the sign-in for this service account. From the extracted release directory, enable background processing for the domains you want Codex to read:

```sh
sudo ./enable-codex-worker.sh school,projects,personal
```

The worker checks for new sources and changed profiles every two minutes. Its domain grants and write policy appear in AI & Access. See [Codex and MCP integration](ai.md) for the adapter settings. Connector sign-ins are separate. See [Connector setup](connectors.md).

## Link nodes in the background

Automatic linking uses the hub's existing graph and source excerpts. It works with Codex signed out or disabled. The hub visits active nodes in the configured domains, including old imports. It creates a **Mentions** link when a summary or source excerpt names a distinct, unique title in the same domain. It preserves existing links and leaves ambiguous matches for manual review. A completed scan starts again after five minutes so newly synced material can contribute.

Create a dedicated **Auto with undo** client for the domains you want scanned. This command prints the client ID alone.

```sh
sudo -u recallos /usr/local/lib/recallos/recallos-hub \
  --database /var/lib/recallos/hub.sqlite client create --name 'Automatic links' \
  --domains school,projects,personal --write-policy auto_with_undo |
  python3 -c 'import json, sys; print(json.load(sys.stdin)["client"]["id"])'
```

Run `sudo systemctl edit recallos-hub` and add the following drop-in, replacing `CLIENT_ID` with the printed ID. Then run `sudo systemctl restart recallos-hub`.

```ini
[Service]
Environment=RECALLOS_AUTO_LINK_CLIENT_ID=CLIENT_ID
```

The hub journal reports scan totals and the IDs of successful link batches. An administrator covering the same domain can [undo a batch through the API](api.md#edits-previews-and-undo). Removing or undoing one of these links prevents the worker from recreating that pair. To stop the worker, remove the environment line and restart the hub.

## Updates and backup

Before updating, take a consistent backup using the SQLite backup command, or stop the hub while copying its database and WAL files. Protect backups with the same access controls as the live database. Extract the new release to a fresh directory and run its installer. It replaces the binaries, checks the restarted hub and restarts active connector services with the new worker. Your database stays in its state directory.
