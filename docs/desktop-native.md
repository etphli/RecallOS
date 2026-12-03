# RecallOS desktop commands

Import `invoke` from `@tauri-apps/api/core`. These commands are available to the bundled `main` webview.

| Command | Arguments | Result |
| --- | --- | --- |
| `connect_hub` | `{ url: string, token: string }` | `{ url: string, status: "online" }` after authenticating with `GET /v1/access/me` |
| `connection_info` | Omit | `{ url: string \| null, status: "disconnected" \| "online" \| "offline" }` from an authenticated hub check |
| `disconnect_hub` | Omit | `{ url: null, status: "disconnected" }` |
| `hub_request` | `{ method: string, path: string, body?: unknown }` | `{ data: unknown, offline: boolean }`. A 204 returns `data: null` |
| `import_provider_export` | `{ request: { provider, domainId, clientId, hubUrl } }` (strings) | Opens the native file picker and shows the source, record count, hub and destination for confirmation. Returns `{ confirmed: number }` or `null` on cancellation. Requires an online pairing with ingest access. |
| `sync_standard_folders` | `{ sortOptions: { model?: string, speed: "standard" \| "fast" } }` | Resolves Downloads and Desktop through the OS, shows one native confirmation, then saves both persistent AI-sorted watches atomically. Returns all watches, or `null` on cancel. |
| `start_file_watch` | `{ domainId: string, maxBytes?: number, persistent?: boolean, sortOptions?: { model?: string, speed: "standard" \| "fast" } }` | A watcher after a native folder picker and confirmation, or `null` if the user cancels |
| `open_pi_viewer` | Optional `port` from 1 to 65535 (default 16081) | Opens the loopback viewer on that port in the system browser |
| `search_t3_threads` | `{ query: string }` | Up to 30 local T3 Code v2 matches, each with `id`, `title`, `project` and `excerpt`. Queries need at least three characters. |
| `list_file_watches` | Omit | An array of watchers |
| `stop_file_watch` | `{ id: string }` | `null` |

A watcher has `id`, `path`, `domainId`, `maxBytes`, `persistent`, `aiSorted`, and `lastError` (string or null). The native confirmation shows the folder, hub, destination domain, and what the watch will send.

If Desktop or Downloads points to a cloud folder, the confirmation shows the resolved location. The watch follows that approved directory and pauses if the directory is replaced.

- **Until quit.** With `persistent` omitted or false, RecallOS watches for new and changed files during this session. Existing session-only approvals expire on quit.
- **Sync existing files and continue after relaunch.** With `persistent: true`, RecallOS scans the approved folder and resumes it on relaunch. This includes tray launches at login when Start at login is enabled. RecallOS encrypts the saved settings locally with a key derived from the pairing credential. Stop removes that watch and its upload history. Disconnecting or pairing again clears all watches for the old pairing.

RecallOS checks the hub origin, authenticated client, and domain ingest grant before resuming and again before each upload. A watch pauses if the original directory is missing, has been replaced, or can only be reached through a symbolic link. Closing the main window hides it and keeps watches running. Choosing Quit in the tray ends the process.

Watches send Markdown, text, CSV, JSON, PDF, and DOCX to `/v1/ingest`. The default size limit is 2 MiB per file and the maximum is 4 MiB. Each file can contribute up to 512 KiB of extracted text. Hidden items, symbolic links, and the `node_modules`, `target`, `build`, and `dist` directories are skipped. Scans process files in small batches. A rescan catches up after missed file events or an unavailable hub. Session-only watches keep an in-memory baseline of paths and content hashes. Rescans after missed events upload files added or changed since approval, including changes that preserve the file’s timestamp. Persistent watches keep a keyed history of successful uploads and skip unchanged files across launches. Use `list_file_watches` to refresh pause and retry messages.

Rejected commands return `{ code: string, message: string, status?: number }`. Hub HTTP errors keep their documented `error.code` and `error.message`. `not_connected` indicates setup is needed and `offline` indicates an unreachable hub with no usable cached response. A rejected credential appears as `disconnected` with its saved URL in `connection_info`. A fresh pairing replaces that credential. Use the per-response `offline` flag to label stale data and use `connection_info` for the connection indicator.

## Hub transport and offline reads

The URL is the hub's HTTP origin, for example `https://recallos.example.ts.net` or `http://127.0.0.1:7431` for local development. Remote hubs use HTTPS with a trusted server certificate. Plain HTTP is limited to literal loopback IPs and `localhost`. The native client adds the Bearer header and uses no redirects or system proxies.

`hub_request` accepts the documented `/v1` routes in [the hub API](api.md) with their documented HTTP verbs. File ingest and Chat streaming use their dedicated native commands. Include query parameters in `path`. The cached response belongs to the exact method and path and includes the query string. Clarification list, defer, and resolve requests require a live hub connection. Approved read routes are `GET /v1/domains`, `/v1/graph`, `/v1/search`, `/v1/nodes/{id}`, `/v1/profile`, `/v1/timeline`, and `/v1/access/me`. Cache entries expire after 24 hours. Reads larger than 8 MiB remain online-only. The native client checks client identity and grants against `/v1/access/me` before refreshing the cache. It serves cached responses only when it cannot reach the hub, and clears the cache after an auth denial or a change in the authenticated scope. Offline reads can reflect grants as they were when the hub was last reachable.

The operating system credential store contains the hub URL, token, and a generated cache key. The cache is encrypted in the app's local data directory. Pairing creates a new cache and disconnecting deletes the saved credential and cache. There is no credential retrieval command.

The desktop search palette labels offline results as coming from the cached graph. It matches word prefixes in node titles, kinds, and summaries in visible domains covered by the last verified grants. Offline queries can be new, and source text search requires a live hub. When the app learns of a grant removal, it clears the previous workspace and uses the updated scope.

## Packaging

From `apps/desktop`, use `npm ci`, then `npm run tauri -- dev` for development or `npm run tauri -- build` on macOS or Windows. The default bundle produces a macOS app and DMG or Windows MSI and NSIS installer on the corresponding host. Build assets live in `src-tauri/icons`. macOS bundles are ad-hoc signed for local installation. Developer ID signing and notarization require separate release credentials.

## Start at login and edit files

| Command | Arguments | Result |
| --- | --- | --- |
| `autostart_status` | Omit | `boolean` |
| `set_autostart` | `{ enabled: boolean }` | `boolean` reflecting the saved state |
| `pick_edit_file` | Omit | `{ fileId: string, path: string, name: string, text: string }` after the native file picker, or `null` on cancel |
| `preview_file_edit` | `{ fileId: string, text: string }` | `{ id: string, path: string, diff: string }` for the selected file |
| `apply_file_edit` | `{ id: string }` using the preview ID | `{ path: string, undoId: string }` after native confirmation, or `null` on cancel |
| `undo_file_edit` | `{ id: string }` using the undo ID | `{ path: string }` after native confirmation, or `null` on cancel |

Startup opens RecallOS in the tray and is off unless enabled. File edits apply to the specific file picked in the native dialog. Pass its `fileId` to Chat. The desktop resolves that ID to the selected file snapshot. File selections, previews, and undo IDs are local to the running app and expire after 30 minutes. The native confirmation shows the path and approved diff. A file changed after the preview or after the edit returns `file_conflict` on apply or undo respectively. RecallOS currently supports UTF-8 text files up to 64 KiB and changes that fit in the native confirmation dialog.

## Chat streams

Call `get_chat_models` with `{ host: "local" | "hub" }`. It returns `{ default_model, models: [{ id, label, supports_fast }] }` for the chosen host. Listing models sends no Chat text or graph context.

Invoke `stream_chat` with `{ id, request, onEvent }`. Generate `id` with `crypto.randomUUID()` and pass a Tauri `Channel` as `onEvent`. The request accepts `{ message, nodeIds?, domains?, fileId?, previousTurns?, host?, model?, speed? }`. Omit `host` to run on the paired hub. Choose `"local"` for a user-triggered turn on the Mac. Use a model ID from the chosen host's catalog. Speed defaults to `"standard"`. Request `"fast"` only for models with `supports_fast: true`. Use the `previous_turns` item shape for `previousTurns`. [Streaming Chat](streaming.md)

Local Chat requires a live pairing and a signed-in Codex CLI on the Mac. Desktop checks fixed install paths such as `~/.local/bin/codex` so a Finder launch can find the CLI. It reuses the CLI's file login inside the existing isolated runner. If local Chat fails, it reports the error and keeps the selected host. The Pi can prepare graph context and validate proposals while its own Codex runner is disabled.

Include a file handle only after the user approves using that file for the turn. On the hub host, Desktop sends its name and text with the message. On the local host, the hub gets the message, the filename and a pairing-specific fingerprint of the selected file. The Codex CLI on the Mac sends the selected text to the model provider. Desktop keeps the free-text reply and file rewrite off the hub for turns with a local attachment. It sends proposed graph operations and their values to the hub for validation, so those values may include information derived from the file. A follow-up can reuse the local draft from memory if the file is unchanged and the hub confirms that the prior context is still in scope.

Channel messages use the public streaming event types. `file_proposal` also carries `preview: { id, path, diff }`. Use that ID for `apply_file_edit`. Hosted proposals require the upstream `done` event. Local proposals require successful validation by the paired hub. Call `cancel_chat` with `{ id }` to cancel a running stream. Cancellation rejects the stream command with `cancelled`. Stream or terminal errors reject the command. Graph proposals use the normal hub batch preview and apply commands. [Streaming Chat](streaming.md)

Clicking a source URL calls `open_source_url` from the bundled desktop window. HTTP and HTTPS addresses open in the system browser. Local file paths remain selectable text.


### Local search and AI preferences

In Search, choose **Search T3 Code** to find thread titles and indexed messages from this computer’s T3 Code v2 history. Enter three or more characters, then select a result to read the matching excerpt in RecallOS. Local searches use its read-only SQLite index and do not send queries or messages to the RecallOS hub.

Open **Settings → AI settings** to choose the Codex host, model and speed for Chat. The composer uses the same preferences. Fast mode requires a model with priority-tier support. Folder sorting uses the local host’s model and speed at the time the watch is approved.

For a mixed folder, choose **Sort School and Personal with AI** in the folder destination menu. The native confirmation covers both domains and the use of OpenAI. Each new or changed document sends its filename and up to 4,000 characters to Codex. New uncertain items go to Personal with low confidence for the startup review. An unavailable model pauses uploads until retry. Existing items follow the hub’s existing source routing and manual locks.
