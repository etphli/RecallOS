# Connectors

Open **Connectors** on a paired desktop and click **Connect** beside a source.

- **Google Drive, Gmail, and Google Calendar.** Enable the relevant APIs in your Google Cloud project. Configure consent and download an OAuth client JSON of type Desktop app. Click **Import Google OAuth client JSON** once. RecallOS keeps it in the computer's credential store for all three connectors. Choose a destination and click **Sign in with Google** to review the read-only grant in your browser. [Google desktop OAuth](https://developers.google.com/identity/protocols/oauth2/native-app)
- **Notion.** Create a read-only OAuth integration in the Notion developer portal and register `http://127.0.0.1:16427/` as the redirect URI. Enter its client ID and secret in RecallOS, click **Sign in with Notion**, and choose pages to share. Existing Markdown exports also work. [Notion authorization](https://developers.notion.com/guides/authorization/overview)
- **School Outlook and OneNote.** Choose **Sign in on your Pi**, start the Terminal session, and unlock the vault. RecallOS opens the viewer when the Pi browser is ready. Once your mailbox or notebooks load, choose **I’m signed in** in RecallOS. The connector shows when you confirmed browser access and lets you import selected exports. Approved Microsoft Graph access for scheduled sync stays under advanced connection options. [Pi sign-in and imports](pi-interactive.md)
- **Organato, Canvas, and GitHub.** Choose a destination and paste the approved API credential. RecallOS fills in the official Organato address. For Canvas, enter your school’s server address. Correct either address in Details.
- **Canva.** Export a PDF Standard with selectable text, then import it from the Canva card. Replace the same export to update a configured `canva_export` worker. The connector reads exported text. [Canva PDF formats](https://www.canva.com/help/download-file-types/)

For an Organato workspace that already syncs Canvas, open **Settings → Canvas → Synced Canvas data** in Organato and enable **Allow Canvas reads with an Organato API key**. On its next sync, RecallOS reads the exported catalogue into the Organato connector’s destination domain. It links shared assignments and courses to their Organato records where possible. The regular work, subjects, and attachments still sync if the catalogue is disabled or the Organato deployment predates the endpoint. Organato controls Inbox import and access separately. Any RecallOS client with a grant for the destination domain can read the imported data.

Quick setup requires a hub administrator with write access to the destination. The Pi installer enables it and the hub stores the credentials encrypted in its private state directory. Existing workers continue to appear in Connectors. On a self-hosted Unix hub, set `RECALLOS_MANAGED_CONNECTORS_DIR` to a private directory with a writable parent and run the hub on a loopback listener.

Managed setup accepts the official Organato hosts and HTTPS Canvas tenants under `instructure.com`. For a self-hosted provider, the Pi operator can add its exact trusted origin to the comma-separated `RECALLOS_ORGANATO_ORIGINS` or `RECALLOS_CANVAS_ORIGINS` service environment and restart the hub. An origin includes scheme, host and any nondefault port.


For export sources, choose a destination and select the file on your desktop. Use **Advanced worker setup** for scheduled file imports, OAuth refresh, or a custom worker configuration. The [REST API](api.md#ingestion-and-connectors) also supports standalone workers on the Pi or on the machine that owns a watched folder.

| Source type | What it reads |
| --- | --- |
| `organato` | Subjects, work items, todos, calendar-enabled todos with dates, downloadable briefs, and the optional Canvas catalogue. |
| `notion` | Pages shared with the OAuth integration and their Markdown content. |
| `canva_export` | Text from a Canva PDF Standard export. |
| `canvas` | Courses, teachers and TAs, modules and items, announcements, assignments with rubrics, your submissions, and grades visible to your API key. |
| `gdrive` | Files visible to the OAuth grant, folder-to-domain rules, native document exports, and the Drive changes feed. |
| `gmail` | Email threads and plain-text or HTML bodies. The first import reads up to 50 threads per run. Later runs read Gmail history to update changed threads. |
| `gcal` | Primary-calendar events and recurrence rules, with incremental sync after the first scan. |
| `github` | Selected repositories or repositories discovered through a token, plus READMEs, releases, and issue or pull request entries. |
| `outlook_graph` | Outlook mail, supported file attachments and calendar events through delegated Graph access. |
| `onenote_graph` | OneNote notebooks, section groups, sections, pages and supported embedded files through delegated Graph access. |
| `outlook_export` | An Outlook `.eml` message with supported attachments, or an `.ics` calendar file. |
| `onenote_export` | A OneNote PDF, or a page saved as Word, Markdown, plain text, or HTML. |
| `claude` | The extracted `conversations.json` from a Claude export, or a written summary in Markdown or plain text. |
| `provider_export` | Exports from 50 named sources, including Obsidian, Notion, Todoist, Jira, Firefox and Feedly. [Supported formats and import instructions](provider-imports.md) |
| `breezer` | An HTML bookmark export from the Chromium Bookmark Manager. Each record stores the URL and title. |
| `local_fs` | Markdown, plain text, PDF, DOCX, CSV, TSV, JSON, TOML, YAML, and HTML in one selected folder. |

## Run one source

Build from the repository root with a current Rust toolchain.

```sh
cargo build --release -p recallos-pi-browser-bridge
target/release/recallos-pi-browser-bridge run connector.json --once
```

The example uses a synthetic OneNote export. Create a hub token with `auto_with_undo` and grants for the source's configured domains. On the Pi, use the encrypted setup below. For a local worker without a master key, put the token on its own line in a private file. Use an HTTPS hub URL for a remote Pi or a loopback HTTP URL for development.

```json
{
  "hub": "https://recallos.example.invalid",
  "hub_token_file": "/var/lib/recallos-school-notes/hub-token",
  "domain": "school",
  "device": "school-account-1",
  "state_dir": "/var/lib/recallos-school-notes",
  "interval_seconds": 900,
  "source": {
    "type": "onenote_export",
    "path": "/var/lib/recallos-school-notes/fixture.pdf",
    "import_id": "notebook-section-page"
  }
}
```

Keep `device` stable and distinct for each configuration of a connector. Connectors shows one worker per connector and device ID, so two OneNote accounts need different IDs. Use a unique state directory per worker. A OneNote export or Claude summary defaults to its file stem as its identity. Set `import_id` to keep the identity when renaming the file, or to distinguish two files with the same name. Outlook uses the message or calendar event ID when available.

Run without `--once` to poll at the configured interval. Local folders also trigger a scan on filesystem changes. The folder walker ignores symbolic links and paths under `.git`, `node_modules`, `target`, `build`, and `.next`. Each scan sends the current projection and the hub deduplicates it. The `local_fs` worker reads the PDF text layer, so scanned pages in local folders need a searchable text layer. OneNote exports can use [bounded OCR for images and PDFs](pi-interactive.md), including PDFs that mix images and selectable text.

The [systemd unit](../workers/pi-browser-bridge/systemd/recallos-connector@.service) uses an instance name such as `school-notes`. Place its config at `/etc/recallos/connectors/school-notes.json`, set `state_dir` to `/var/lib/recallos-school-notes`, and give the dedicated `recallos` service account access to the selected inputs and credential files. Keep mutable refresh tokens and cursors in the instance's state directory. The bundled unit keeps home directories private, so use an explicit input path outside home directories for the Pi service. On macOS or Windows, run the local-folder worker as the user who has access to the chosen folder.

## Encrypt credentials on the Pi

After installing the Pi release, create one host key. Run these commands on the Pi and adapt the instance name to your config. Key generation refuses to replace an existing key, so reuse it when setting up another instance.

```sh
bridge=/usr/local/lib/recallos/recallos-pi-browser-bridge
config=/etc/recallos/connectors/school-notes.json
state=/var/lib/recallos-school-notes
sudo install -d -m 0755 /etc/recallos/connectors
sudo install -d -o recallos -g recallos -m 0700 /etc/recallos/keys "$state"
sudo -u recallos "$bridge" credential-keygen /etc/recallos/keys/connector.key
```

Add `"credential_key_file": "/etc/recallos/keys/connector.key"` at the top level of the worker's JSON config. Keep the other credential file settings, with one distinct file per credential. For a new Pi instance, put the credential files under its private state directory so the service can save OAuth refreshes there.

Import each initial token or client secret. This Bash example hides terminal input and passes it through stdin. Use the path from the corresponding config field. An existing private input file also works via shell redirection.

```bash
sudo -v
(
  set +x
  IFS= read -r -s -p 'Hub token: ' token || exit 1
  printf '\n' >&2
  builtin printf '%s\n' "$token" |
    sudo -n -u recallos "$bridge" credential-import "$config" "$state/hub-token"
)
```

For an existing worker, stop it with `sudo systemctl stop recallos-connector@school-notes.service` before editing the config or changing credentials. With the key configured, run the command below once for each existing credential file. Use its configured path and make sure the service account can read it and replace it in its parent directory. Move legacy OAuth refresh files into the state directory and update their paths if needed for the unit's write restrictions.

```sh
sudo -u recallos "$bridge" credential-migrate "$config" "$state/hub-token"
```

Migration replaces each plaintext file at its existing path. It verifies an already encrypted file and leaves it in place, so you can repeat the command after an interruption. Finish importing or migrating every configured credential before starting the service.

```sh
sudo systemctl enable --now recallos-connector@school-notes.service
```

With the key configured, the worker requires authenticated AES-256-GCM envelopes for the hub token and any provider API key, access token, OAuth client secret or refresh token. An unreadable key, invalid envelope or failed authentication stops the credential from being used. Configs without `credential_key_file` still read explicit plaintext token files, including tokens supplied by an external secret manager.

The key is a raw 32-byte file with mode `0600` inside a `0700` directory owned by `recallos`. This protects copies of the credential files and backups that exclude the key. The worker decrypts credentials in memory. Root and the `recallos` account can read the key, and anyone who gets the key and the encrypted files, including from an unencrypted Pi disk image, can decrypt them. Keep a separately protected key backup if you need to restore the credentials. If you lose the key, generate a new one and reimport or reauthorize the credentials. Migration leaves any earlier plaintext backups and storage remnants in place. If old copies may have been exposed, revoke and reissue those credentials.

## Rotate a worker's hub token

Before rotating in **AI & Access**, locate `hub_token_file` in the config of each worker that uses the selected client. Make sure you can stop and start those workers. Rotation immediately invalidates the old token. Copy the replacement before closing the dialog.

1. Stop the worker. On the Pi, use `sudo systemctl stop recallos-connector@school-notes.service` with your instance name.
2. For an encrypted store, repeat the `credential-import` example above with the replacement hub token and the exact `hub_token_file` path from your config. For a worker without `credential_key_file`, replace the contents of its private token file, or update the secret that supplies it. Use private input and keep the token out of command arguments and logs.
3. Start the worker again so it reads the new token. On the Pi, use `sudo systemctl start recallos-connector@school-notes.service`. Check **Connectors** for the next check-in. If you restarted immediately, the hub can take up to 30 seconds to release the previous session, or up to six minutes if a sync was interrupted.

If the same client also supplies an MCP adapter, update `RECALLOS_MCP_TOKEN` in its stdio config and restart the adapter or host app. For HTTP, update the caller's bearer token and restart any process that caches it.

![Confirmation before rotating a connector token](images/connector-rotation.png)

## Source settings

Set `source` to the settings for one connector. Each token file holds a single user-authorized API key or token.

| Source type | JSON fields inside `source` |
| --- | --- |
| `organato` | `base` is the hosted URL ending in `/api/v1`. Set `token_file`. |
| `canvas` | `base` is the institution's Canvas origin, for example `https://canvas.example.invalid`. Set `token_file` to an authorized Canvas API key. |
| `github` | Set `repositories` to a nonempty list of `owner/repo` names to sync only those repositories. Set `token_file` for authenticated access. Discovery requires a token. |
| `gdrive` | Set `credential` and optionally `folder_domains`, a map from Google Drive folder IDs to RecallOS domains. The nearest matching ancestor wins. |
| `gmail`, `gcal`, `outlook_graph`, `onenote_graph` | Set `credential`. |
| `outlook_export`, `onenote_export`, `claude` | Set `path` and optionally `import_id`. |
| `breezer` | Set `path` to the exported bookmarks HTML file. |
| `local_fs` | Set `root` to the selected folder and `root_id` to a stable name unique on the device. Optionally set `max_file_bytes`, up to 20 MiB. |

For example, this `source` syncs the public RecallOS repository anonymously.

```json
{
  "type": "github",
  "repositories": ["etphli/RecallOS"]
}
```

Add more `owner/repo` names to sync multiple repositories. To authenticate selected lookups, add `token_file` pointing to a GitHub token with read access to those repositories, their contents, and issues. Omit `repositories` and set `token_file` to discover repositories available to the token. GitHub lists pull requests alongside issues in the repository issues API. Anonymous requests share a GitHub limit of 60 requests per hour per IP address. The worker still needs its own hub token. [GitHub REST API rate limits](https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api)

An external secret manager can supply a short-lived token through `"credential": {"type":"access_token","token_file":"/path/to/access-token"}`. To let the worker renew a delegated token, set an OAuth credential and run the consent command on the same computer as your browser.

```json
{
  "type": "oauth",
  "client_id": "YOUR_REGISTERED_CLIENT_ID",
  "refresh_token_file": "/var/lib/recallos-school-mail/refresh-token"
}
```

```sh
target/release/recallos-pi-browser-bridge authorize connector.json
```

The command prints a provider consent URL and listens on a temporary loopback port for an OAuth callback with PKCE. It saves the refresh token in the configured storage format. When the provider rotates the token, the worker writes the replacement to a private temporary file, syncs it to disk, atomically replaces the old file, and syncs the directory on the Pi. With encryption enabled, that write contains ciphertext throughout.

To complete consent on a separate desktop, use a local config with a private refresh-token destination on encrypted storage. Feed that token into the Pi's `credential-import` command over a private channel, such as SSH with no pseudo-terminal, and remove the local copy when finished. Stop the worker instance before replacing its credentials and start it again afterwards.

For Google, enable the relevant API in your project and register a Desktop app OAuth client. If the client download includes a client secret, set `client_secret_file` in the credential object. Each connector requests its own read-only scope. Drive exports Docs as Markdown, Sheets as first-sheet CSV, and Slides as searchable PDF text. Connected Google Workspace accounts remain subject to their organization's consent policy. [Google desktop OAuth](https://developers.google.com/identity/protocols/oauth2/native-app) · [Drive export formats](https://developers.google.com/workspace/drive/api/guides/ref-export-formats)

## School Microsoft

If your school authorizes delegated access, register or obtain the approved Microsoft Entra public client with the `http://localhost` desktop redirect. Set `tenant` in the OAuth credential. Complete sign-in and MFA in your browser. Outlook requests delegated `Mail.Read` and `Calendars.Read`. OneNote requests `Notes.Read`. The worker uses the issued access token with Microsoft Graph. A rejected or expired login leaves existing hub records available. If reauthorization is required, the connector status is `needs_reauth`. [Microsoft delegated access](https://learn.microsoft.com/graph/auth-v2-user)

If the tenant requires approval, use the school's approval process or import files you are authorized to export.

- In Outlook, open the message's menu and use **Download** to get an EML where the client offers it. Use an authorized ICS file export or calendar attachment for calendar data. [Outlook export instructions](https://support.microsoft.com/en-au/outlook/mail/save-an-outlook-message-as-a-eml-file-a-pdf-file-or-as-a-draft)
- In OneNote, export the selected page or section as a PDF in a client that offers that feature. Set a distinct import ID for each page or section you want to refresh. [OneNote export instructions](https://support.microsoft.com/en-us/onenote/send-onenote-notes-in-email)

## Claude and Breezer

Extract `conversations.json` from the Claude data download and select that file. RecallOS reads the conversation messages and skips other files in the archive. [Claude data exports](https://support.claude.com/en/articles/9450526-export-your-claude-data)

In Breezer, export the bookmarks you want to share through Bookmark Manager and select the HTML file. The importer records HTTP and HTTPS links. To carry notes from a research page, save the notes in a selected local folder. Breezer's existing assistant host and tool registry remain under the browser's own authority.

## Manage workers in Connectors

Upgrade the hub and worker together. Each worker appears after its first authorized check-in. A hub administrator with `auto_with_undo` and access to the worker’s routing domains can choose its default domain and request a sync. The worker token needs `auto_with_undo`, access to its configured default and any Drive folder domains, and access to the new default. Keep grants for prior domains if the worker still updates records there.

- **Default domain** applies on the next run. A desktop selection takes precedence over the config’s `domain` field for newly seen records. Drive folder rules still take priority. Existing sources and nodes keep their domains. A sync skips new links across those domains.
- **Sync now** queues one request for the selected worker. A running request or an existing queue entry blocks another request. Workers normally check in within five seconds. The hub keeps a queued request across restarts and expires it after two minutes. Workers that have missed check-in for 30 seconds and `--once` imports cannot accept new manual requests.
- **Last run** reports the worker’s acknowledged result. A stopped worker can leave an interrupted run visible for up to six minutes before the hub reports a failure. Existing imports remain available when the source asks for authorization or a run fails.

Use one running process per connector and device ID. A replacement process can take over that ID with the same token after the prior check-in or run expires. Revoking the token removes its worker registrations and settings. Older worker reports are status only.

The [optional Microsoft browser workspace](pi-interactive.md) encrypts its profile and downloads when the vault is locked. Sign in there and run the documented import command for a selected export.

## Sync behavior

The worker verifies the hub grant before fetching content, sends parents before dependent records, and saves a cursor after the hub acknowledges every batch. It then reports the run result. A failed batch can replay using the same source keys and content hashes to avoid duplicate nodes.

Documents and manual export files have a 20 MiB input limit. The worker projects up to 128 KiB of text per record. A scan supports up to 10,000 records and 96 MiB of projected data. Organato stores due instants and local due dates as supplied, retaining the time information needed for Australia/Sydney dates. Drive and Calendar rebuild their cursors after HTTP 410. Deleted, archived, cancelled and inaccessible records do not cause automatic deletion from RecallOS through this ingest path. Use the hub's archive operation for data you want to remove from active views.

```sh
cargo test -p recallos-connectors -p recallos-pi-browser-bridge
```
