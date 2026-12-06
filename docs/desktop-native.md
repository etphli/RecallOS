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
| `list_t3_projects` | `{ query: string }` | Matching local T3 Code v2 projects with `id` and `title`. An empty query lists projects. |
| `search_t3_threads` | `{ query: string, projectId?: string }` | Up to 30 local T3 Code v2 matches, each with `id`, `title`, `project` and `excerpt`. Enter at least three characters for text search, or use an empty query with a project ID to list its threads. |
| `list_file_watches` | Omit | An array of watchers |
| `update_file_watch` | `{ id: string, schedule: { cadence: "live" \| "quarter_hour" \| "hourly" \| "daily", pluggedInOnly: boolean }, sortOptions? }` | Saves changes to the approved watch and returns its updated status. Optional `sortOptions` can change the model only on an existing AI-sorted watch. |
| `stop_file_watch` | `{ id: string }` | `null` |

A watcher has `id`, `path`, `domainId`, `maxBytes`, `persistent`, `aiSorted`, and `lastError` (string or null). The native confirmation shows the folder, hub, destination domain, and what the watch will send.

If Desktop or Downloads points to a cloud folder, the confirmation shows the resolved location. The watch follows that approved directory and pauses if the directory is replaced.

- **Until quit.** With `persistent` omitted or false, RecallOS watches for new and changed files during this session. Existing session-only approvals expire on quit.
- **Sync existing files and continue after relaunch.** With `persistent: true`, RecallOS scans the approved folder and resumes it on relaunch. This includes tray launches at login when Start at login is enabled. RecallOS encrypts the saved settings locally with a key derived from the pairing credential. Stop removes that watch and its upload history. Disconnecting or pairing again clears all watches for the old pairing.

RecallOS checks the hub origin, authenticated client, and domain ingest grant before resuming and again before each upload. A watch pauses if the original directory is missing, has been replaced, or can only be reached through a symbolic link. Closing the main window hides it and keeps watches running. Choosing Quit in the tray ends the process.

Watches send Markdown, text, CSV, JSON, PDF, and DOCX to `/v1/ingest`. The default size limit is 2 MiB per file and the maximum is 4 MiB. Each file can contribute up to 512 KiB of extracted text. Hidden items, symbolic links, and the `node_modules`, `target`, `build`, and `dist` directories are skipped. Scans process files in small batches. A rescan catches up after missed file events or an unavailable hub. Session-only watches keep an in-memory baseline of paths and content hashes. Rescans after missed events upload files added or changed since approval, including changes that preserve the file’s timestamp. Persistent watches keep a keyed history of successful uploads and skip unchanged files across launches. Use `list_file_watches` to refresh pause and retry messages.

In **Connectors → Files on this device**, each watch has **Sync settings**. Choose live sync, 15 minutes, hourly, or daily. A scheduled watch scans once when it starts or its settings change, then waits for the chosen interval. The plugged-in-only option pauses new work on battery and checks every 15 seconds while paused. Changing the schedule or the sorting model keeps the approved folder and confirmed upload history.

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
| `chat_auto_apply` | Optional `{ enable: boolean }` | Returns the saved setting. Enabling it for the first time opens native confirmation. |
| `apply_file_edit` | `{ id: string }` using the preview ID | `{ path: string, undoId: string }` after native confirmation, or `null` on cancel. A completed Chat preview can use the saved Auto-apply setting. |
| `undo_file_edit` | `{ id: string }` using the undo ID | `{ path: string }` after native confirmation, or `null` on cancel |

Startup opens RecallOS in the tray and is off unless enabled. File edits apply to the specific file picked in the native dialog. Pass its `fileId` to Chat. The desktop resolves that ID to the selected file snapshot. File selections, previews, and undo IDs are local to the running app and expire after 30 minutes. The native confirmation shows the path and approved diff. A file changed after the preview or after the edit returns `file_conflict` on apply or undo respectively. RecallOS currently supports UTF-8 text files up to 64 KiB and changes that fit in the native confirmation dialog.

## Chat streams

Call `get_chat_models` with `{ host: "local" | "hub" }`. It returns `{ default_model, models: [{ id, label, supports_fast, reasoning_efforts }] }` for the chosen host. Listing models sends no Chat text or graph context.

Invoke `stream_chat` with `{ id, request, onEvent }`. Generate `id` with `crypto.randomUUID()` and pass a Tauri `Channel` as `onEvent`. The request accepts `{ message, nodeIds?, domains?, fileId?, previousTurns?, host?, model?, speed?, effort?, standalone? }`. Omit `host` to run on the paired hub. Choose `"local"` for a user-triggered turn on the Mac. Use a model ID from the chosen host's catalog. Speed defaults to `"standard"`. Request `"fast"` only for models with `supports_fast: true`. Use an effort from the selected model's `reasoning_efforts`, or omit it for the model default. Use the `previous_turns` item shape for `previousTurns`. [Streaming Chat](streaming.md)

Local Chat requires a signed-in Codex CLI. Desktop checks fixed install paths such as `~/.local/bin/codex` so a Finder launch can find the CLI. It reuses the CLI's file login inside the isolated runner. With **Use hub context** enabled, the Pi prepares graph context and validates proposals while its own Codex runner can stay disabled.

Use `{ host: "local", standalone: true }` with no domains or node IDs for Chat without graph context. In the sample workspace, select **Use local Codex** to start a standalone chat. In a paired workspace, turn off **Use hub context** in the Chat model picker. If a paired local turn fails to reach the hub during preparation, native code emits `cached_context` and reads the encrypted, unexpired graph for that pairing. It checks the original selection against the last verified domain grants. Send prior cached turn IDs in `cachedPreviousTurns`. Cached turns can answer from node titles, summaries, and properties. Live source search, sync, and graph edits require the hub.

Both modes use the signed-in Codex provider and support an explicitly attached text file. Recent turns are kept in the desktop process. Answers that used the cache stay tied to the pairing and domain scope. File drafts carry into a follow-up when the same unchanged file is attached again.

Include a file handle only after the user approves using that file for the turn. On the hub host, Desktop sends its name and text with the message. On the local host, the hub gets the message, the filename and a pairing-specific fingerprint of the selected file. The Codex CLI on the Mac sends the selected text to the model provider. Desktop keeps the free-text reply and file rewrite off the hub for turns with a local attachment. It sends proposed graph operations and their values to the hub for validation, so those values may include information derived from the file. A follow-up can reuse the local draft from memory if the file is unchanged and the hub confirms that the prior context is still in scope.

Channel messages use the public streaming event types. `file_proposal` also carries `preview: { id, path, diff }`. Use that ID for `apply_file_edit`. Hosted proposals require the upstream `done` event. Paired local proposals require successful hub validation. Standalone Chat validates the attached file proposal locally and returns no graph operations. Call `cancel_chat` with `{ id }` to cancel a running stream. Cancellation rejects the stream command with `cancelled`. Stream or terminal errors reject the command. Graph proposals use the normal hub batch preview and apply commands. [Streaming Chat](streaming.md)

Clicking a source URL calls `open_source_url` from the bundled desktop window. HTTP and HTTPS addresses open in the system browser. Local file paths remain selectable text.


### Local search and AI preferences

In Search, choose **Search T3 Code** to browse local projects and threads. Select a project to list its threads, or enter three characters to search their titles and indexed messages. Select a thread to read the matching excerpt. RecallOS reads the local SQLite index without sending projects, queries, or messages to the hub.

Right-click a file in the Explorer to reveal it in Finder, open its RecallOS record, or remove the record with Undo. Reveal works for files from a watch on the current device. Removing a record archives it in RecallOS and leaves the original file on disk.

Open **Hub and AI settings** to see the hub’s default Chat model, its background model, and the choices saved on local folder watches. The Chat picker lists the reasoning levels available for its selected model. Chat renders Markdown replies and keeps file edits tied to the attached text file. Enable **Auto-apply edits** to write a completed turn’s validated proposals without a second confirmation. Undo stays available.

Open **Settings → AI settings** to choose the Codex host, model and speed for Chat. The composer uses the same preferences. Fast mode requires a model with priority-tier support. Folder sorting uses the local host’s model and speed at the time the watch is approved.

For a mixed folder, choose **Sort School and Personal with AI** in the folder destination menu. The native confirmation covers both domains and the use of OpenAI. Each new or changed document sends its filename and up to 4,000 characters to Codex. New uncertain items go to Personal with low confidence for the startup review. An unavailable model pauses uploads until retry. Existing items follow the hub’s existing source routing and manual locks.
