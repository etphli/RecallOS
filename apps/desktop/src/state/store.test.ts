import { beforeEach, describe, expect, it } from "vitest";
import { services, useStore, type AssistantTurn } from "./store";
import { DemoChatStreamer } from "../demo/demoModel";

const lastAi = () => useStore.getState().turns.filter((t) => t.role === "assistant").pop() as AssistantTurn;
const until = async (fn: () => boolean) => {
  for (let i = 0; i < 200 && !fn(); i++) await new Promise((r) => setTimeout(r, 5));
  expect(fn()).toBe(true);
};

describe("chat workflow end to end against the demo hub", () => {
  beforeEach(async () => {
    await useStore.getState().useDemo();
    services.streamer = new DemoChatStreamer(services.demo!, 0);
    services.demo!.latencyMs = 0;
  });

  it("streams, previews, applies with the preview token, and undoes", async () => {
    const before = useStore.getState().nodes.get("g-mc")!;
    await useStore.getState().sendChat("move Minecraft server backups to projects");
    const t = lastAi();
    expect(t.status).toBe("done");
    expect(t.progress.length).toBeGreaterThan(1);
    expect(t.text).toContain("Moved");
    await until(() => lastAi().graph?.state === "ready");
    expect(useStore.getState().nodes.get("g-mc")!.domain_id).toBe("personal"); // preview changed nothing

    await useStore.getState().applyGraph(t.id);
    expect(lastAi().graph!.state).toBe("applied");
    expect(useStore.getState().nodes.get("g-mc")!.domain_id).toBe("projects");

    await useStore.getState().undoGraph(t.id);
    expect(lastAi().graph!.state).toBe("reverted");
    expect(useStore.getState().nodes.get("g-mc")).toEqual(before);
  });

  it("cancel stops the stream without proposing", async () => {
    services.streamer = new DemoChatStreamer(services.demo!, 1);
    const p = useStore.getState().sendChat("archive Steam");
    await until(() => !!lastAi());
    useStore.getState().cancelChat(lastAi().id);
    await p;
    expect(lastAi().status).toBe("cancelled");
    expect(lastAi().graph).toBeUndefined();
  });

  it("file edits: preview diff, write, undo — never written by the chat request alone", async () => {
    useStore.getState().setAttached({ fileId: "f1", path: null, name: "plan.md", text: "# Plan\nfirst draft\n", demo: true });
    await useStore.getState().sendChat("replace first draft with second draft");
    await until(() => lastAi().file?.state === "ready");
    const card = lastAi().file!;
    expect(card.diff.some((l) => l.kind === "add" && l.text === "second draft")).toBe(true);
    await useStore.getState().applyFile(lastAi().id);
    expect(lastAi().file!.state).toBe("applied");
    // The next request sees the written content.
    useStore.getState().setAttached({ fileId: "f1", path: null, name: "plan.md", text: "# Plan\nfirst draft\n", demo: true });
    await useStore.getState().sendChat("replace second draft with third draft");
    await until(() => lastAi().file?.state === "ready");
    await useStore.getState().undoFile(useStore.getState().turns[1].id);
    expect((useStore.getState().turns[1] as AssistantTurn).file!.state).toBe("reverted");
  });

  it("an interrupted stream can't be applied", async () => {
    services.streamer = { start: async (_id, _req, on) => on({ type: "proposal", operations: [{ op: "archive_node", id: "m-steam" }] }), cancel: async () => {} };
    await useStore.getState().sendChat("archive Steam");
    expect(lastAi().status).toBe("interrupted");
    expect(lastAi().graph).toBeUndefined();
  });
});
