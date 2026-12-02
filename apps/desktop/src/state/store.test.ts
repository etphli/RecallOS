import { beforeEach, describe, expect, it, vi } from "vitest";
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

describe("property save notices", () => {
  beforeEach(async () => {
    await useStore.getState().useDemo();
    services.demo!.latencyMs = 0;
  });

  it("keeps separate notices by node and preserves the undo order of overlapping saves", async () => {
    const { saveProperty, undoPropertySave } = useStore.getState();
    const notices = () => useStore.getState().toasts.filter((toast) => toast.kind === "property-save");
    await Promise.all([
      saveProperty("g-mc", "platform", "Linux", "Platform saved"),
      saveProperty("g-mc", "platform", "macOS", "Platform saved"),
      saveProperty("a-chem", "room", "Lab 2", "Room added"),
    ]);
    expect(notices().map((toast) => toast.nodeId).sort()).toEqual(["a-chem", "g-mc"]);
    const minecraftNotice = () => notices().find((toast) => toast.nodeId === "g-mc")!;
    const platform = () => useStore.getState().nodes.get("g-mc")?.properties.platform;
    const newest = minecraftNotice().id;
    expect(platform()).toBe("macOS");
    await Promise.all([undoPropertySave(newest), undoPropertySave(newest)]);
    expect(platform()).toBe("Linux");
    await undoPropertySave(minecraftNotice().id);
    expect(platform()).toBe("Windows PC");
    expect(notices().map((toast) => toast.nodeId)).toEqual(["a-chem"]);
  });

  it("keeps earlier edits reachable after an undo fails", async () => {
    const { saveProperty, undoPropertySave } = useStore.getState();
    const notice = () => useStore.getState().toasts.find((toast) => toast.kind === "property-save")!;
    await saveProperty("g-mc", "platform", "Linux", "Platform saved");
    await saveProperty("g-mc", "platform", "macOS", "Platform saved");
    const revert = vi.spyOn(services.hub, "revert").mockRejectedValueOnce(new Error("Hub unavailable"));
    try {
      const id = notice().id;
      await undoPropertySave(id);
      expect(notice().id).toBe(id);
      expect(useStore.getState().toasts).toContainEqual(expect.objectContaining({ tone: "error", text: "Hub unavailable" }));
      await undoPropertySave(id);
      expect(useStore.getState().nodes.get("g-mc")?.properties.platform).toBe("Linux");
      await undoPropertySave(notice().id);
      expect(useStore.getState().nodes.get("g-mc")?.properties.platform).toBe("Windows PC");
    } finally {
      revert.mockRestore();
    }
  });

  it("restores the existing Undo after a pending save fails", async () => {
    const { saveProperty, undoPropertySave } = useStore.getState();
    const notice = () => useStore.getState().toasts.find((toast) => toast.kind === "property-save");
    await saveProperty("g-mc", "platform", "Linux", "Platform saved");
    const id = notice()!.id;
    let release = () => {};
    const held = new Promise<void>((resolve) => { release = resolve; });
    const apply = vi.spyOn(services.hub, "apply").mockImplementationOnce(async () => {
      await held;
      throw new Error("Hub unavailable");
    });
    const revert = vi.spyOn(services.hub, "revert");
    try {
      const saving = saveProperty("g-mc", "platform", "macOS", "Platform saved");
      const blockedUndo = undoPropertySave(id);
      release();
      expect(await saving).toBe(false);
      await blockedUndo;
      expect(revert).not.toHaveBeenCalled();
      expect(notice()?.id).toBe(id);
      await undoPropertySave(id);
      expect(revert).toHaveBeenCalledTimes(1);
      expect(useStore.getState().nodes.get("g-mc")?.properties.platform).toBe("Windows PC");
    } finally {
      release();
      apply.mockRestore();
      revert.mockRestore();
    }
  });
});

describe("graph refresh", () => {
  beforeEach(async () => {
    await useStore.getState().useDemo();
  });

  it("preserves selection and graph references when a snapshot is unchanged", async () => {
    useStore.getState().select("g-mc", { focus: true });
    const before = useStore.getState();
    await before.reloadGraph();
    const after = useStore.getState();
    expect(after.selectedId).toBe("g-mc");
    expect(after.focusTick).toBe(before.focusTick);
    expect(after.nodes).toBe(before.nodes);
    expect(after.edges).toBe(before.edges);
    expect(after.domains).toBe(before.domains);
    expect(after.graphVersion).toBe(before.graphVersion);
  });

  it("coalesces reads and discards a snapshot taken before an edit completed", async () => {
    const store = useStore.getState();
    const transport = services.hub.transport;
    const request = transport.request.bind(transport);
    let release = () => {};
    const held = new Promise<void>((resolve) => { release = resolve; });
    let graphRequests = 0;
    const spy = vi.spyOn(transport, "request").mockImplementation(async (method, path, body) => {
      const result = await request(method, path, body);
      if (path.startsWith("/v1/graph?") && ++graphRequests === 1) {
        await held;
      }
      return result;
    });
    try {
      const refreshing = store.reloadGraph();
      await vi.waitFor(() => expect(graphRequests).toBe(1));
      expect(store.reloadGraph()).toBe(refreshing);
      expect(await store.manualEdit([{ op: "update_node", id: "g-mc", title: "Updated locally" }], "Saved")).toBe(true);
      const midEditVersion = useStore.getState().graphVersion;
      release();
      await refreshing;
      expect(useStore.getState().nodes.get("g-mc")?.title).toBe("Updated locally");
      expect(useStore.getState().graphVersion).toBe(midEditVersion);
      expect(graphRequests).toBe(2);
    } finally {
      release();
      spy.mockRestore();
    }
  });
});
