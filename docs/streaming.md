# Chat protocol

All Chat endpoints use the same bearer authentication as the graph API. The desktop can run a turn with graph context on a paired Mac or ask the hub to run it. Standalone desktop Chat uses the local Codex CLI without calling these endpoints. [Desktop Chat streams](desktop-native.md#chat-streams)

```ts
type ChatRequest = {
  message: string
  node_ids?: string[]
  domains?: string[]
  file?: { name: string; content?: string }
  file_selection?: string
  previous_turns?: { id: string; pending_graph?: boolean; pending_file?: boolean }[]
  options?: { model?: string; speed?: "standard" | "fast" }
}
```

## Run Chat on the paired Mac

1. `POST /v1/chat/prepare` accepts a `ChatRequest`. It returns `{id, request, history_ids}`. The scoped `request` is a Codex `ProposalRequest`. Each ID in `history_ids` matches the entry at the same position in `request.history`. The array is empty when the hub retains no history.
2. The Mac runs its local Codex CLI using its local login, passing the selected model and speed to the runner. For a file turn, send the plain file name to the hub and omit `file.content` or send an empty string. The Mac binds the opaque `file_selection` hash to the selected file's contents and fills in `request.document.text` locally.
3. `POST /v1/chat/complete` accepts `{id, proposal: {message, operations}}` and returns `{operations, context_id}`. Keep file replacements on the Mac. For file turns, the Mac sends an empty `message` to keep file-derived answer text local. Use the returned `context_id` for follow-ups when it is present.

The hub can serve paired-Mac Chat with `--without-codex`. It retains up to 128 preparations in memory for five minutes and evicts the oldest when the cache fills. Only the preparing client can complete a turn. The hub consumes the preparation before validating the proposal and rechecks the selected domains, write policy, and visibility of its graph context. An expired, evicted, or already consumed preparation returns HTTP 404.

The hub includes a scoped `workspace` snapshot in the prepared request. It lists whether the caller can edit the graph, connector states, and indexed source counts for the selected domains. It includes no provider credentials. Chat retrieves a bounded page of evidence for explicit mail and GitHub requests. A follow-up resumes its scoped search from the previous page and can report when the index has no more matching results. Automated mail matching uses promotion labels, mailing-list markers, and no-reply senders. A Pi browser sign-in requires selected Outlook or OneNote exports before Chat can read their contents.

Complete validates proposed operations against the prepared graph and the current database. Graph proposals still go through the authenticated batch preview and apply flow. The desktop binds file proposals to the original native file handle and content hash. The user must preview and confirm a file edit, and the desktop rechecks the file before writing.

## Run Chat on the hub

`GET /v1/chat/models` returns `{default_model, models: [{id, label, supports_fast}]}` for the installed hub CLI. The endpoint returns HTTP 503 with error code `codex_unavailable` if the hub cannot discover its models.

`POST /v1/chat/stream` accepts a `ChatRequest` and returns server-sent events (SSE). When present, `options` selects the model and speed for that turn. Omitting `options` uses the hub's existing Codex defaults. A hosted file turn sends the selected file text to the hub and Codex.

```ts
type ChatEvent =
  | {type: "progress"; text: string}
  | {type: "connector_context"; connectors: ChatConnector[]}
  | {type: "summary_delta"; text: string}
  | {type: "text_delta"; text: string}
  | {type: "proposal"; operations: Operation[]}
  | {type: "file_proposal"; name: string; content: string}
  | {type: "context"; id: string}
  | {type: "done"}
  | {type: "error"; message: string}
```

`connector_context` contains the status and indexed source count of connectors requested in the turn. `can_sync` indicates that one visible worker is eligible, identified by `sync_device`. A client can offer the authenticated connector sync action using that device. Model-generated text cannot trigger it.

`Operation` uses the definition in api.md. The client appends text deltas in order. A summary delta carries a provider's user-facing reasoning summary when available. Progress events describe observable actions, such as reading the selected context or validating changes. Raw model reasoning is private. A disconnect cancels the request. A stream that ends before a terminal event is interrupted and its partial proposals cannot be applied.

## Continue a conversation

A client opts in to continuation by sending `previous_turns`, starting with an empty array. For hosted Chat, an optional `context` event supplies a completed turn ID to use after `done`. For paired-Mac Chat, Complete returns this ID as `context_id` or returns `null` when history is unavailable.

Pass up to four completed IDs in chronological order and flag drafts still pending in the client. The hub caches up to 128 completed turns in memory for 30 minutes. It forwards up to 24 KiB of prior messages, public answers, and pending drafts per call. It skips unavailable IDs and checks client ownership, current grants, and the visibility of prior graph nodes and sources before reuse.

File turns require the same selection and unchanged contents to carry history forward. The desktop scopes the selection key to the native process and hub credential. For paired-Mac Chat, the desktop uses `history_ids` to restore local file drafts only for turns that the hub retained. Each Codex call starts in a fresh isolated session.
