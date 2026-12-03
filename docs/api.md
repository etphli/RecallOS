# RecallOS hub API

Use `/v1` and send `Authorization: Bearer <token>` on every request except `GET /health`. JSON uses snake_case. IDs are strings and timestamps are UTC RFC 3339 strings. Requests with JSON bodies use `Content-Type: application/json`. List filters `domains` and `kinds` take comma-separated values. Absent domain filters use the token's domain grants. Explicit filters containing an ungranted domain return 403. An object outside the caller's scope returns 404, including on mutation.

Errors have the shape `{"error":{"code":"forbidden","message":"..."}}`. Codes are `invalid_request` (400), `unauthorized` (401), `forbidden` (403), `not_found` (404), `method_not_allowed` (405), `conflict` (409), `body_too_large` (413), `busy` (429), `internal` (500), and `codex_unavailable` (503). Bearer tokens are secret and appear only when issued.

## Graph reads

| Method and path | Query | Response |
| --- | --- | --- |
| GET /health | | `{"status":"ok"}` |
| GET /v1/domains | | `{"domains":Domain[]}` |
| GET /v1/graph | `domains,kinds,limit` (default 5000, max 10000) | `{"nodes":Node[],"edges":Edge[]}` |
| GET /v1/search | `q,domains,kinds,limit` (default 20, max 100) | `{"results":SearchResult[]}` |
| POST /v1/search | JSON `{"query":"...", "domains":["school"], "kinds":["note"], "limit":20, "embedding":[0.1,0.2]}` | `{"results":SearchResult[]}` |
| GET /v1/nodes/{id} | `depth` (default 1, max 3) | `{"node":Node,"nodes":Node[],"edges":Edge[],"sources":Source[]}` |
| GET /v1/profile | `domain` | `{"nodes":Node[]}` |
| GET /v1/timeline | `domain,from_iso,to_iso,limit` (default 50, max 500) | `{"nodes":Node[]}` |

Plain-text search combines SQLite prefix matches with the hub's built-in sparse vector ranking. Exact titles come first, followed by other prefix matches and related-only hits. Empty queries without a vector return recent matching nodes. See [Local search ranking](#local-search-ranking).

POST also accepts a client-supplied `embedding`. In this mode the hub fuses the existing lexical rank with cosine rank over client-supplied source embeddings of matching length. The built-in sparse vectors belong to a separate index. Use the same embedding model or feature space for both client ingestion and query vectors. The API has no model identifier to distinguish client models of the same dimension.

Graph, search, and timeline exclude archived nodes. Archived nodes can still be opened by ID. Neighborhoods include the root and are bounded to 500 nodes. They return up to 12 source excerpts of 16,384 characters each for the root. Search returns up to three source excerpts of 1,024 characters each per result. An edge is visible only when both endpoints are visible. Source visibility uses the source's domain, including after a node moves. Timeline uses `properties.due_at`, `properties.dueAt`, `properties.dueDateLocal`, `properties.start_at`, `properties.date`, or the node's `updated_at`, in that order.

### Local search ranking

The hub builds binary word vectors from node titles, summaries, and eligible source text as part of its normal SQLite indexing transaction. It lowercases words, removes common English stop words, and maps a small, built-in list of English synonyms to shared terms. Related matches depend on those shared terms. For example, a search for `automobile` can find a source that says `car`.

Each indexed passage contributes up to 128 distinct terms from its first 4,096 characters. The query contributes up to 32 distinct terms. Both skip words longer than 48 characters. SQLite uses the inverted index for the query terms and scores eligible passages that share at least one of those terms. Each node takes its best passage cosine score, regardless of when the passage was indexed. The hub combines up to 100 nodes from each ranking using reciprocal rank fusion within the text-match priorities above. The returned score is a ranking score.

```ts
type Domain = { id: string; display_name: string; color: string; default_ai_readable: boolean }
type Node = {
  id: string; domain_id: string; kind: string; title: string; summary: string
  properties: Record<string, unknown>; confidence: number; user_locked: boolean
  archived: boolean; created_at: string; updated_at: string
}
type Edge = {
  id: string; from_node_id: string; to_node_id: string; relation: string
  weight: number; user_locked: boolean; source_id: string | null; created_at: string
}
type Source = {
  id: string; connector: string; external_id: string; device_id: string | null
  domain_hint: string; content_hash: string; raw_uri: string | null
  raw_text: string; metadata: Record<string, unknown>; synced_at: string
}
type SearchResult = { node: Node; score: number; sources: Source[] }
```

## Edits, previews, and undo

`POST /v1/batches/preview` and `POST /v1/batches` accept `{"operations":Operation[]}`. Each batch accepts 1 to 100 operations. Preview runs the same validation and rolls back its transaction. Apply returns the committed diff. To apply exactly the previewed edit, send the returned `preview_token` alongside `operations`. The hub returns 409 if the affected state changed and keeps server-generated IDs stable for that preview. Direct writes without a preview token are also supported.

```ts
type Operation =
  | { op: "create_node"; id?: string; domain_id: string; kind: string; title: string; summary?: string; properties?: Record<string, unknown>; confidence?: number }
  | { op: "update_node"; id: string; kind?: string; title?: string; summary?: string; properties?: Record<string, unknown>; confidence?: number }
  | { op: "move_node_domain"; id: string; domain_id: string }
  | { op: "merge_nodes"; source_id: string; target_id: string }
  | { op: "link_nodes"; id?: string; from_node_id: string; to_node_id: string; relation: string; weight?: number }
  | { op: "unlink_nodes"; id: string }
  | { op: "archive_node"; id: string }

type Change = { entity: "node" | "edge" | "node_source" | "source"; id: string; before: object | null; after: object | null }
type Batch = { batch_id: string; changes: Change[]; status: "preview" | "applied" | "proposed"; preview_token?: string; proposal_id?: string }
```

Updates merge property keys, and manual node/edge edits lock the affected rows. A merge requires both nodes in the same domain. Merging archives the source node and transfers its links and provenance. A domain move requires grants for the old and new domains and any domains touched by incident edges. An edit batch is atomic.

`POST /v1/batches/{batch_id}/revert` returns a new applied `Batch`. Undo rejects a previously reverted batch or a batch whose affected rows changed afterward. Preview tokens are bound to the issuing client and expire after 15 minutes. Undo is recorded in the journal.

Write policies are `none` (403), `propose_only` (stores a proposal on apply and returns 202), and `auto_with_undo` (applies). Both write policies can preview. Auto writers can undo their own batches within their current scope. Administrators can undo any batch within their own scope.

`GET /v1/proposals` returns `{"proposals":Proposal[]}` for an administrator's scope or a writer's own pending proposals within scope. A proposal has `id,client_id,operations,changes,created_at`. Administrators use `POST /v1/proposals/{id}/apply` (returns the batch) and `POST /v1/proposals/{id}/reject` (204). Reviewing a stale proposal returns 409 on apply.

## Ingestion and connectors

`POST /v1/ingest` requires `auto_with_undo` and accepts `{"records":IngestedRecord[]}`. All records are validated and committed together. The hub identifies records by connector, external ID, and device ID. The same content hash and domain give an unchanged result. Sync updates source evidence and skips changes to locked nodes. To reclassify a source, the caller must have grants for both domains.

```ts
type SourceRef = { external_id: string; connector?: string; device_id?: string | null }
type IngestedRecord = {
  connector: string; external_id: string; device_id?: string | null
  domain_id: string; content_hash: string; raw_uri?: string | null; raw_text?: string
  metadata?: Record<string, unknown>; kind: string; title: string; summary?: string
  properties?: Record<string, unknown>; confidence?: number; embedding?: number[]
  links_complete?: boolean
  links?: { target: SourceRef; relation: string; weight?: number }[]
}
type IngestResult = { source_id: string; node_id: string; status: "created" | "updated" | "unchanged" }
```

A successful response is `{"results":IngestResult[],"batch_id":string|null}`. Revert a non-null batch ID through the batch undo endpoint. Null means the entire request was unchanged. Link targets resolve by source identity, including records in the same batch. The omitted connector and device ID inherit from the current record. Set `links_complete` for an authoritative snapshot of a source’s outgoing relations. Missing unlocked relations owned by that source are removed within the caller’s grants and recorded for undo. Organato sends a snapshot whenever its projection changes. An unresolved reference returns 404. Resolve and submit dependent records together when linking newly synced items.

## Startup clarification

An unlocked, active imported node with confidence strictly below 0.70 can prompt the user to confirm its domain. The caller needs `auto_with_undo`, access to the node's current domain, and access to at least one of its sources. A missing confidence on ingest defaults to 1. Untitled Claude conversation exports and Drive files outside all configured folder rules arrive at 0.50 in the default domain. Their source remains available to inspect before deciding.

| Method and path | Input | Response |
| --- | --- | --- |
| GET /v1/clarifications | `domains,limit` (default 20, max 100) | `{"clarifications":Clarification[],"domains":Domain[]}` |
| POST /v1/clarifications/{id}/defer | `{"revision":"…","action":"skip"}` or `{"revision":"…","action":"snooze"}` | `{"node_id":string,"snoozed_until":string|null}` |
| POST /v1/clarifications/{id}/resolve | `{"revision":"…","domain_id":"projects"}` | Applied `Batch` |

A clarification contains `node_id,title,domain_id,revision`. The ID is the imported node's ID. The list is newest first. Its optional domain filter applies to the node's current domain. Domain choices cover the caller's grants and are empty when there are no pending questions.

Skip dismisses the question for the node. Snooze hides it for 24 hours. Both apply across devices using the hub. Resolving locks the node's chosen domain against automated edits while preserving source access under the source's domain. Moving a node requires grants for the destination and for its incident edges, as with a manual move. Undo a resolution through the batch undo endpoint.

Send the revision from the question the user saw. Refresh the list on 409, which means the question changed or is no longer pending, or on 404 if it has left the caller's scope. The hub records requests in the access audit and successful resolutions in the edit journal.

## Connector status

`GET /v1/connectors` returns `{connectors,workers,quick_setup,managed}`. Workers and managed connections are limited to the caller's scope. Each worker has `connector,device,domain_id,available_domains,continuous,online,worker_authorized,activity,last_run`. Activity is `idle`, `queued`, `running`, or `expired`. A completed `last_run` has `finished_at,status,message`.

When `quick_setup` is true, send `PUT /v1/connectors/{connector}/connection` with `{client_id,domain_id,credential,base_url?,reconnect?}`. The current client must be an administrator with `auto_with_undo` and access to the original and current routing domains. Use the original `domain_id` for updates. Organato and Canvas require an approved `base_url` at setup. Include it again to correct the provider address. Repeat requests with the same settings and credential are safe to retry.

The response and the `managed` list identify the connector, device and original domain. Organato and Canvas also return their saved `base_url`. If `needs_reconnect` is true, ask the operator to reconnect, then send `reconnect: true` with the provider credential. Keep credential values out of diagnostics and request logs.

`PUT /v1/connectors/{connector}/settings` accepts `{"device":"…","domain_id":"…"}`. `POST /v1/connectors/{connector}/sync` accepts `{"device":"…"}` and returns 202 if the request is queued. Both require an administrator with `auto_with_undo` and access to the worker’s routing domains. Both return the current worker state. A pending or running sync, stale check-in, or one-time worker returns 409 when requesting a sync.

Workers use `POST /v1/connectors/{connector}/worker` with the worker token, a `device`, and an `action`. A `poll` registers or checks in with `session,domain_id,folder_domains,continuous,due` and returns the effective `domain_id` and nullable `run_id`. An `ingest` sends `run_id,records` and returns the usual ingest acknowledgements while preserving existing source domains. A `finish` sends `run_id,status,message` and returns `{"acknowledged":true}`. The token that registered that connector and device owns those operations.

`PUT /v1/connectors/{connector}` remains available for legacy status reports. It requires an auto writer and accepts `domain_id,status,message`. Supported statuses are `connected`, `needs_reauth`, and `error`. Keep credentials out of status messages.

## Access administration

`GET /v1/access/me` returns the authenticated `Client`. Administrators can manage non-administrator clients whose full grants are covered by their own. The administrative role is assigned locally.

```ts
type Client = {
  id: string; name: string; allowed_domains: string[]
  write_policy: "none" | "propose_only" | "auto_with_undo"
  is_admin: boolean; last_seen_at: string | null
}
type ClientInput = { name: string; allowed_domains: string[]; write_policy: Client["write_policy"] }
type AccessEvent = {
  id: string; client_id: string; tool_or_endpoint: string; query_summary: string
  domains_accessed: string[]; returned_node_ids: string[]; timestamp: string; status: number
}
```

| Method and path | Request | Response |
| --- | --- | --- |
| GET /v1/access/clients | | `{"clients":Client[]}` |
| POST /v1/access/clients | `ClientInput` | `{"client":Client,"token":"..."}` (201) |
| PUT /v1/access/clients/{id} | `ClientInput` | `Client` |
| DELETE /v1/access/clients/{id} | | 204 |
| POST /v1/access/clients/{id}/rotate | | `{"client":Client,"token":"..."}` (200) |
| GET /v1/access/audit | optional `?limit=100` (max 500) | `{"events":AccessEvent[]}` |
| POST /v1/domains | `Domain` | `Domain` (201) |

An administrator can rotate a non-admin client whose domains are all within the administrator's grants. Rotation immediately invalidates the old token and returns the replacement once. The client ID, grants, write policy, audit history, and connector worker ownership are preserved.

Audit returns recent authenticated requests visible to the administrator. Poll this endpoint for the access log view. The audit stores route metadata and IDs while keeping tokens, request bodies, and query text out of the log. Custom domains created over HTTP are added to the creating administrator's grants.

## Streaming Chat

For hub-hosted Chat, `GET /v1/chat/models` lists the model IDs and speed options supported by the hub's Codex CLI. `POST /v1/chat/stream` returns answer text, progress and proposed edits as server-sent events.

For desktop-hosted Chat, use `POST /v1/chat/prepare` to read scoped context, run Codex on the desktop, then submit the proposed graph operations to `POST /v1/chat/complete` for validation. Both modes use the normal preview and apply endpoints for graph changes. The desktop handles review and confirmation for a selected file. [Chat requests, events and file handling](streaming.md)

## Hub CLI

```sh
recallos-hub --database /var/lib/recallos/hub.sqlite client create --name desktop --admin
recallos-hub --database /var/lib/recallos/hub.sqlite serve --bind 127.0.0.1:8765
```

The first command prints the new client and its bearer token as JSON. The database stores only the token hash. New Unix database files use mode 0600. Terminate TLS at the host proxy, such as Tailscale Serve. The hub listens on loopback by default.

Issue narrowly scoped clients with `client create --name NAME --domains school,projects --write-policy none`. Available policy values match the JSON contract. Rotate a client locally with `client rotate --id ID`. The local command also supports administrators and prints the replacement token once as JSON. Revoke a client locally with `client revoke --id ID`.

To enable automatic Codex extraction and profile digests, pass `--codex-worker-client-id ID` to `serve` or set `RECALLOS_CODEX_WORKER_CLIENT_ID`. The client must be an auto writer. The worker processes one domain at a time within the client's current grants. For a graph-only server, use `serve --without-codex`.
