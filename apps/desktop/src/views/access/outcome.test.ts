import { describe, expect, it } from "vitest";
import type { AccessEvent } from "../../api/types";
import { mcpConfig, outcome } from "./AccessView";

const ev = (tool: string, status: number, ids: string[] = [], summary = ""): AccessEvent => ({
  id: "e", client_id: "c", tool_or_endpoint: tool, query_summary: summary, domains_accessed: [], returned_node_ids: ids, timestamp: "", status,
});

describe("access log outcome", () => {
  it("describes reads, writes and proposals", () => {
    expect(outcome(ev("mcp:recall_search", 200, ["a"]))).toBe("1 node returned");
    expect(outcome(ev("POST /v1/search", 200, ["a", "b"]))).toBe("2 nodes returned");
    expect(outcome(ev("mcp:recall_write_fact", 202, ["a"]))).toBe("Proposed a change to 1 node, waiting for review");
    expect(outcome(ev("POST /v1/batches", 200, ["a"]))).toBe("Changed 1 node");
    expect(outcome(ev("mcp:recall_write_fact", 200))).toBe("Change saved");
    expect(outcome(ev("GET /v1/graph", 403))).toBe("Blocked: no grant for this domain");
  });
});

describe("MCP config", () => {
  it("passes the token as RECALLOS_MCP_TOKEN", () => {
    const config = JSON.parse(mcpConfig("https://hub.example", "tok"));
    expect(config.mcpServers.recallos).toEqual({
      command: "recallos-mcp", args: ["stdio"], env: { RECALLOS_HUB_URL: "https://hub.example", RECALLOS_MCP_TOKEN: "tok" },
    });
  });
});
