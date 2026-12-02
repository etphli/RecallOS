import { describe, expect, it, vi } from "vitest";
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

  it("searches source text with domain and kind scope, including after a node moves", async () => {
    const { demo, hub } = setup();
    const results = await hub.search("submiss", { domains: ["school"], kinds: ["assignment"] });
    expect(results.map(({ node }) => node.id)).toContain("a-chem");
    expect(results.find(({ node }) => node.id === "a-chem")?.sources).toEqual(expect.arrayContaining([
      expect.objectContaining({ connector: "canvas", raw_text: expect.stringContaining("Submission type") }),
    ]));
    expect(await hub.search("submiss", { domains: ["personal"] })).toEqual([]);
    const request = vi.spyOn(demo, "request");
    expect(await hub.search("submiss", { domains: [] })).toEqual([]);
    expect(request).not.toHaveBeenCalled();
    request.mockRestore();

    await hub.apply([{ op: "move_node_domain", id: "a-chem", domain_id: "personal" }]);
    expect((await hub.search("submiss")).map(({ node }) => node.id)).not.toContain("a-chem");
    const moved = await hub.search("practical", { domains: ["personal"] });
    expect(moved.find(({ node }) => node.id === "a-chem")?.sources).toEqual([]);
  });

  it("issues a token once and lists clients", async () => {
    const { hub } = setup();
    const { client, token } = await hub.createClient({ name: "claude-desktop", allowed_domains: ["school"], write_policy: "propose_only" });
    expect(token).toMatch(/^rcl_/);
    expect((await hub.clients()).some((c) => c.id === client.id)).toBe(true);
    expect(JSON.stringify(await hub.audit())).not.toContain(token);
  });

  it("answers only scoped uncertain imports and rejects a second answer", async () => {
    const demo = new DemoHub({ synthetic: 10 });
    const hub = new HubClient(demo);
    const { clarifications } = await hub.clarifications();
    expect(clarifications.map((q) => q.title)).toEqual(["Prototype review notes"]);
    const [question] = clarifications;
    const owner = demo.me;
    demo.me = { ...owner, allowed_domains: ["projects"] };
    expect(await hub.clarifications()).toEqual({ clarifications: [], domains: [] });
    await expect(hub.resolveClarification(question, "projects")).rejects.toMatchObject({ code: "not_found" });
    demo.me = { ...owner, allowed_domains: ["school"] };
    expect((await hub.clarifications()).domains.map((d) => d.id)).toEqual(["school"]);
    await expect(hub.resolveClarification(question, "projects")).rejects.toMatchObject({ code: "forbidden" });
    demo.me = { ...owner, write_policy: "propose_only" };
    await expect(hub.clarifications()).rejects.toMatchObject({ code: "forbidden" });
    demo.me = owner;
    const batch = await hub.resolveClarification(question, "projects");
    expect((await hub.node(question.node_id)).node).toMatchObject({ domain_id: "projects", user_locked: true });
    expect((await hub.clarifications()).clarifications).toEqual([]);
    await expect(hub.deferClarification(question, "skip")).rejects.toMatchObject({ code: "conflict" });
    const logged = (await hub.audit()).find((event) => event.tool_or_endpoint === "POST /v1/clarifications/{id}/resolve" && event.status === 200);
    expect(logged?.returned_node_ids).toEqual([question.node_id]);
    demo.me = { ...owner, allowed_domains: ["projects"] };
    expect((await hub.audit()).some((event) => event.id === logged?.id)).toBe(false);
    demo.me = owner;
    await hub.revert(batch.batch_id);
    expect((await hub.clarifications()).clarifications).toEqual([question]);
  });

  it("snoozes for a day and keeps the same import skipped after a revision changes", async () => {
    const { demo, hub } = setup();
    const time = vi.spyOn(Date, "now").mockReturnValue(1_800_000_000_000);
    try {
      const [question] = (await hub.clarifications()).clarifications;
      const deferral = await hub.deferClarification(question, "snooze");
      expect(deferral.snoozed_until).toBe(new Date(Date.now() + 86_400_000).toISOString());
      expect((await hub.clarifications()).clarifications).toEqual([]);
      time.mockReturnValue(Date.now() + 86_400_000);
      const [reopened] = (await hub.clarifications()).clarifications;
      expect(reopened.revision).not.toBe(question.revision);
      await expect(hub.deferClarification(question, "skip")).rejects.toMatchObject({ code: "conflict" });
      await hub.deferClarification(reopened, "skip");
      const node = demo.nodes.get(question.node_id);
      if (!node) throw new Error("Missing demo import");
      demo.nodes.set(node.id, { ...node, updated_at: new Date().toISOString() });
      expect((await hub.clarifications()).clarifications).toEqual([]);
      expect((await hub.node(node.id)).node.user_locked).toBe(false);
    } finally {
      time.mockRestore();
    }
  });
});
