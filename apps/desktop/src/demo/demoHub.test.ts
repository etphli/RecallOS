import { describe, expect, it } from "vitest";
import { DemoHub } from "./demoHub";
import { HubClient } from "../api/hub";
import { HubError } from "../api/transport";

const setup = () => {
  const demo = new DemoHub();
  return { demo, hub: new HubClient(demo) };
};
const snapshot = (d: DemoHub) => JSON.stringify({ n: [...d.nodes.entries()], e: [...d.edges.entries()], s: [...d.nodeSources.entries()] });

describe("demo hub follows docs/api.md semantics", () => {
  it("returns the documented shapes", async () => {
    const { hub } = setup();
    const me = await hub.me();
    expect(me.is_admin).toBe(true);
    const graph = await hub.graph();
    expect(graph.nodes.length).toBeGreaterThan(60);
    const ids = new Set(graph.nodes.map((n) => n.id));
    for (const e of graph.edges) expect(ids.has(e.from_node_id) && ids.has(e.to_node_id)).toBe(true);
    const nb = await hub.node("a-chem");
    expect(nb.node.id).toBe("a-chem");
    expect(nb.sources.length).toBeGreaterThanOrEqual(2);
    const res = await hub.search("prac report");
    expect(res[0].node.title.toLowerCase()).toContain("prac");
  });

  it("preview changes nothing, apply with token commits, revert restores exactly", async () => {
    const { demo, hub } = setup();
    const before = snapshot(demo);
    const ops = [{ op: "merge_nodes" as const, source_id: "a-chem-dup", target_id: "a-chem" }];
    const preview = await hub.preview(ops);
    expect(preview.status).toBe("preview");
    expect(preview.changes.length).toBeGreaterThan(2);
    expect(snapshot(demo)).toBe(before);

    const applied = await hub.apply(ops, preview.preview_token);
    expect(applied.status).toBe("applied");
    expect(demo.nodes.get("a-chem-dup")!.archived).toBe(true);
    expect(demo.nodes.get("a-chem")!.user_locked).toBe(true);
    expect((await hub.node("a-chem")).sources.length).toBeGreaterThanOrEqual(2);

    await hub.revert(applied.batch_id);
    expect(snapshot(demo)).toBe(before);
    await expect(hub.revert(applied.batch_id)).rejects.toMatchObject({ code: "conflict" });
  });

  it("rejects a stale preview and a revert after later edits", async () => {
    const { hub } = setup();
    const p = await hub.preview([{ op: "update_node", id: "a-hist", title: "A" }]);
    await hub.apply([{ op: "update_node", id: "a-hist", title: "B" }]);
    await expect(hub.apply([{ op: "update_node", id: "a-hist", title: "A" }], p.preview_token)).rejects.toMatchObject({ code: "conflict" });

    const first = await hub.apply([{ op: "update_node", id: "a-phys", summary: "one" }]);
    await hub.apply([{ op: "update_node", id: "a-phys", summary: "two" }]);
    await expect(hub.revert(first.batch_id)).rejects.toMatchObject({ code: "conflict" });
  });

  it("keeps preview IDs stable when applying with the token", async () => {
    const { hub } = setup();
    const p = await hub.preview([{ op: "create_node", domain_id: "school", kind: "note", title: "New" }]);
    const applied = await hub.apply([{ op: "create_node", domain_id: "school", kind: "note", title: "New" }], p.preview_token);
    expect(applied.changes[0].id).toBe(p.changes[0].id);
  });

  it("batches are atomic and validate merges across domains", async () => {
    const { demo, hub } = setup();
    const before = snapshot(demo);
    await expect(
      hub.apply([
        { op: "update_node", id: "a-math", title: "changed" },
        { op: "merge_nodes", source_id: "g-mc", target_id: "a-math" },
      ]),
    ).rejects.toBeInstanceOf(HubError);
    expect(snapshot(demo)).toBe(before);
  });

  it("scopes reads to the client's domain grants", async () => {
    const { demo, hub } = setup();
    demo.me = demo.clients.find((c) => c.id === "cl-study")!; // school only
    const g = await hub.graph();
    expect(g.nodes.every((n) => n.domain_id === "school")).toBe(true);
    await expect(hub.graph({ domains: ["personal"] })).rejects.toMatchObject({ code: "forbidden" });
    await expect(hub.node("g-mc")).rejects.toMatchObject({ code: "not_found" });
    const nb = await hub.node("sub-phys");
    expect(nb.nodes.every((n) => n.domain_id === "school")).toBe(true); // never traverses into personal ("You")
  });

  it("issues a token once and lists clients", async () => {
    const { hub } = setup();
    const { client, token } = await hub.createClient({ name: "claude-desktop", allowed_domains: ["school"], write_policy: "propose_only" });
    expect(token).toMatch(/^rcl_/);
    expect((await hub.clients()).some((c) => c.id === client.id)).toBe(true);
    expect(JSON.stringify(await hub.audit())).not.toContain(token);
  });
});
