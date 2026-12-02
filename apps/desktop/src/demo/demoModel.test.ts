import { describe, expect, it } from "vitest";
import { DemoHub } from "./demoHub";
import { DemoChatStreamer, planFor } from "./demoModel";
import type { ChatEvent } from "../api/chat";

describe("demo chat model", () => {
  const hub = new DemoHub();
  it("maps edit commands to typed operations", () => {
    expect(planFor(hub, { message: "merge Mod 6 Prac Report into Module 6 practical report" }).operations).toEqual([
      { op: "merge_nodes", source_id: "a-chem-dup", target_id: "a-chem" },
    ]);
    expect(planFor(hub, { message: "move Minecraft server backups to projects" }).operations).toEqual([{ op: "move_node_domain", id: "g-mc", domain_id: "projects" }]);
    expect(planFor(hub, { message: "rename this to Chem prac", node_ids: ["a-chem"] }).operations).toEqual([{ op: "update_node", id: "a-chem", title: "Chem prac" }]);
    expect(planFor(hub, { message: "move Physics to nowhere" }).operations).toBeUndefined();
  });

  it("proposes a whole-file rewrite for an attached document", () => {
    const plan = planFor(hub, { message: "replace draft with final", file: { name: "notes.md", content: "a draft\nmore draft" } });
    expect(plan.file).toEqual({ name: "notes.md", content: "a final\nmore final" });
  });

  it("describes a merge as awaiting approval in the streamed reply", async () => {
    const events: ChatEvent[] = [];
    await new DemoChatStreamer(hub, 0).start(
      "merge",
      { message: "merge Mod 6 Prac Report into Module 6 practical report" },
      (event) => events.push(event),
    );
    const reply = events.filter((event) => event.type === "text_delta").map((event) => event.text).join("");
    expect(reply).toMatch(/^Approve this proposal to merge “Mod 6 Prac Report” into “Module 6 practical report”\./);
    expect(events.at(-2)).toMatchObject({
      type: "proposal",
      operations: [{ op: "merge_nodes", source_id: "a-chem-dup", target_id: "a-chem" }],
    });
    expect(hub.nodes.get("a-chem-dup")?.archived).toBe(false);
  });

  it("streams progress, summary, text, proposal, then done; cancel rejects", async () => {
    const s = new DemoChatStreamer(hub, 0);
    const events: ChatEvent[] = [];
    await s.start("x", { message: "archive Steam" }, (e) => events.push(e));
    const types = events.map((e) => e.type);
    expect(types[0]).toBe("progress");
    expect(types).toContain("summary_delta");
    expect(types).toContain("text_delta");
    expect(types.slice(-2)).toEqual(["proposal", "done"]);

    const p = s.start("y", { message: "archive Steam" }, () => {});
    await s.cancel("y");
    await expect(p).rejects.toMatchObject({ code: "cancelled" });
  });
});
