# Streaming Chat

The desktop POSTs to `/v1/chat/stream` with its usual bearer token and JSON. The response is a stream of SSE messages, each containing one JSON object on the data line. Types below describe the wire format.

```ts
type ChatRequest = {
  message: string
  node_ids?: string[]
  domains?: string[]
  file?: { name: string; content: string }
  file_selection?: string
  previous_turns?: { id: string; pending_graph?: boolean; pending_file?: boolean }[]
}
type ChatEvent =
  | {type: "progress"; text: string}
  | {type: "summary_delta"; text: string}
  | {type: "text_delta"; text: string}
  | {type: "proposal"; operations: Operation[]}
  | {type: "file_proposal"; name: string; content: string}
  | {type: "context"; id: string}
  | {type: "done"}
  | {type: "error"; message: string}
```

`Operation` uses the definition in api.md. The client appends text deltas in order. A summary delta carries a provider's user-facing reasoning summary when available. Progress events describe observable actions, such as reading the selected context or validating changes. Raw model reasoning is private. A disconnect cancels the request. A stream that ends before a terminal event is interrupted and its partial proposals cannot be applied.

Graph proposals go through the authenticated batch preview and apply flow. For a file request, the desktop displays which local document will be sent to Codex. The native file picker supplies its name and text. The desktop binds the resulting proposal to the same native file handle and original content hash. File names in model output are display labels and grant no filesystem access. File writes require an explicit user action after preview, with a fresh content check. A chat request alone never writes a file.

A client can request continuation by including `previous_turns`, starting with an empty array. An optional `context` event supplies an ID for a completed turn. Use it only after `done`. A follow-up can pass up to four completed IDs in chronological order, with flags for drafts that are still pending in the client. The hub caches up to 128 turns in memory. IDs expire after 30 minutes. The hub forwards up to 24 KiB of prior requests, public answers, and pending drafts per call. Unavailable IDs are skipped. The hub checks client ownership, current grants, and the visibility of prior graph nodes and sources before reuse. Each Codex call starts in a fresh isolated session.

The desktop adds an opaque `file_selection` key when it sends an attached file. The hub can reuse a file turn only when the current request explicitly includes that same selection and unchanged file contents. The key is scoped to the native process and hub credential. Requests that omit `previous_turns` receive the original event stream.
