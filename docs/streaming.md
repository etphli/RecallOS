# Streaming Chat

The desktop POSTs to `/v1/chat/stream` with its usual bearer token and JSON. The response is a stream of SSE messages, each containing one JSON object on the data line. Types below describe the wire format.

```ts
type ChatRequest = {
  message: string
  node_ids?: string[]
  domains?: string[]
  file?: { name: string; content: string }
}
type ChatEvent =
  | {type: "progress"; text: string}
  | {type: "summary_delta"; text: string}
  | {type: "text_delta"; text: string}
  | {type: "proposal"; operations: Operation[]}
  | {type: "file_proposal"; name: string; content: string}
  | {type: "done"}
  | {type: "error"; message: string}
```

`Operation` uses the definition in api.md. The client appends text deltas in order. A summary delta carries a provider's user-facing reasoning summary when available. Progress events describe observable actions, such as reading the selected context or validating changes. Raw model reasoning is private. A disconnect cancels the request. A stream that ends before a terminal event is interrupted and its partial proposals cannot be applied.

Graph proposals go through the authenticated batch preview and apply flow. For a file request, the desktop displays which local document will be sent to Codex. The native file picker supplies its name and text. The desktop binds the resulting proposal to the same native file handle and original content hash. File names in model output are display labels and grant no filesystem access. File writes require an explicit user action after preview, with a fresh content check. A chat request alone never writes a file.
