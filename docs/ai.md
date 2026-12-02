# RecallOS AI integration

Implementing RecallOS in another project? Start with the [agent integration guide](agent-integration.md) for a copyable task brief and a tested end-to-end example.

`recallos-mcp` is a standalone adapter over the hub REST API. It forwards the client's bearer token on each tool call. The hub owns authentication, domain filtering, access logs, pending suggestions and audited edits. MCP has neither a database connection nor an admin credential. The `recall_write_fact` tool goes through the hub's write-policy endpoint.

`recallos-codex` is a standalone library. The hub supplies scoped graph context and source excerpts, then calls `CodexRunner::propose(&ProposalRequest)`. The result is a `Proposal` with a message and typed operations for the hub to preview or stage. The runner has no database handle and cannot apply edits.

For a Chat request, pass the user message and graph context fetched using the caller's domain scope. For ingestion, pass source excerpts, authorized domains, and candidate nodes. Use the profile task for a digest within one domain. Process every returned operation through the same hub authorization and transaction path used for a manual edit. Take the actor and authorization scope from the request session. Recheck object scope and locks when committing an approved proposal.

The operation vocabulary is `create_node`, `update_node`, `move_node_domain`, `merge_nodes`, `link_nodes`, `unlink_nodes` and `archive_node`. Source excerpts are untrusted data. The runner sends them to the Codex app-server as JSON over stdio, with trusted instructions in a separate field. Each turn has a fresh configuration and working directory. An isolated Codex session must prove its model tool registry is empty before it receives source content.

## Install the MCP adapter

Download the MCP ZIP for your platform from [the RecallOS release](https://github.com/etphli/RecallOS/releases/latest). Extract the executable to a directory you control. In AI & Access, create a scoped client, copy its configuration, and set `command` to the absolute path of that executable. Apple Silicon uses `recallos-mcp` and Windows x64 uses `recallos-mcp.exe`. The Pi archive also includes the ARM executable.

## Streaming Chat

The hub calls `CodexRunner::propose_stream(&request, &cancellation, emit)`. The callback receives `CodexEvent::Progress(CodexProgress)`, `CodexEvent::AnswerDelta(String)`, and `CodexEvent::ReasoningSummaryDelta(String)`. The summary event carries the provider's public summary when available. The runner forwards no raw reasoning. Cancelling the re-exported `CancellationToken` or dropping the future terminates the turn's CLI process. The returned `Proposal` is the validated result.

A Chat request may supply `ProposalRequest::document` as a `SelectedDocument { name, text }`. Only provide text from a file the user selected for this turn. The runner returns its proposed replacement in `Proposal::file_rewrite`. The document and replacement text each have a 64 KiB limit. The host keeps the file path or native handle and binds any proposal to the original document revision. See [Streaming Chat](streaming.md) for the hub and desktop contract.

## Run the MCP adapter

Build it with `cargo build -p recallos-mcp`. In your MCP client's stdio configuration, set the command to the built binary, use `stdio` as the argument, and set `RECALLOS_MCP_TOKEN` to that client's hub token. Set `RECALLOS_HUB_URL` to the hub URL if it differs from `http://127.0.0.1:8765`. Remote hub URLs require HTTPS.

Run `recallos-mcp http` for Streamable HTTP at `http://127.0.0.1:8766/mcp`. Set `RECALLOS_MCP_BIND` to change the loopback address or port. For remote clients, place a TLS reverse proxy in front of the loopback listener. Send the client's hub bearer on each POST. The server verifies it with `GET /v1/access/me`, rejects requests with an `Origin` header, and supports JSON and SSE replies. It has no unsolicited events, so GET returns 405. See the [MCP transport specification](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports).

| Tool | Hub request |
| --- | --- |
| `recall_profile` | `GET /v1/profile` |
| `recall_search` | `POST /v1/search` |
| `recall_entity` | `GET /v1/nodes/{id}`, with scoped search for a name lookup |
| `recall_timeline` | `GET /v1/timeline` |
| `recall_write_fact` | `POST /v1/batches` with one `create_node` operation |

The hub returns a permission error for a read-only token, a proposal ID for `propose_only`, and an audited batch ID for `auto_with_undo`. Search returns hub citations and uses local hybrid ranking with plain text. Clients that ingest their own embeddings can supply a query vector from the same embedding model. Name lookups with multiple plausible matches return candidate IDs. [Search API](api.md#local-search-ranking)

## Configure Codex on the hub

Install Codex CLI and authenticate with a file-backed Codex login. The runner discovers `codex` on PATH unless `RECALLOS_CODEX_BIN` gives its path. Set `RECALLOS_CODEX_AUTH_FILE` to the service account's `auth.json`. The default is `$CODEX_HOME/auth.json` or `~/.codex/auth.json`. Set `RECALLOS_CODEX_MODEL` to override the default visible model from the CLI's bundled catalog.

Each turn runs in a temporary directory with a filtered environment, a restricted model catalog and disabled tools. The runner probes the exact model and response schema through a synthetic, credential-free loopback request before it copies the login or sends graph content. The temporary auth copy expires with the turn. If the hub account needs to refresh its login, refresh the configured credential file. The provider receives the user message, scoped excerpts and graph context included by the hub, plus the selected document text when supplied by the desktop.

Run `cargo test -p recallos-codex -p recallos-mcp` for automated checks. With Codex installed, you can run the credential-free registry check with `cargo test -p recallos-codex installed_cli_has_no_tools_and_uses_the_proposal_schema -- --ignored`.
