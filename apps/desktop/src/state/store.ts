import { create } from "zustand";
import { HubClient } from "../api/hub";
import { HubError, isTauri, native, NativeTransport } from "../api/transport";
import { NativeChatStreamer, type ChatEvent, type ChatStreamer } from "../api/chat";
import { files as nativeFiles } from "../api/native";
import type { Batch, Change, Client, Domain, Edge, GraphNode, Operation } from "../api/types";
import { DemoHub } from "../demo/demoHub";
import { DemoChatStreamer } from "../demo/demoModel";
import { lineDiff, parseUnified, type DiffLine } from "../lib/diff";

export type View = "web" | "tree" | "chat" | "connectors" | "access";
export type Mode = "demo" | "live";
export type ConnStatus = "demo" | "online" | "offline" | "disconnected";

export type AttachedFile = { fileId: string; path: string | null; name: string; text: string; demo: boolean };

export type GraphCard = {
  operations: Operation[];
  state: "previewing" | "ready" | "applying" | "applied" | "proposed" | "reverting" | "reverted" | "discarded" | "stale" | "failed";
  preview?: Batch;
  applied?: Batch;
  error?: string;
};

export type FileCard = {
  name: string;
  path: string | null;
  fileId: string;
  content: string;
  demo: boolean;
  state: "previewing" | "ready" | "applying" | "applied" | "reverting" | "reverted" | "discarded" | "failed";
  diff: DiffLine[];
  previewId?: string;
  undoId?: string;
  error?: string;
};

export type UserTurn = { id: string; role: "user"; text: string; contextIds: string[]; fileName?: string; at: number };
export type AssistantTurn = {
  id: string;
  role: "assistant";
  streamId: string;
  status: "streaming" | "done" | "cancelled" | "interrupted" | "error";
  progress: string[];
  summary: string;
  text: string;
  error?: string;
  pendingOps?: Operation[];
  pendingFile?: { name: string; content: string; preview?: { id: string; path: string; diff: string } };
  graph?: GraphCard;
  file?: FileCard;
  fileRef?: AttachedFile;
  at: number;
};
export type Turn = UserTurn | AssistantTurn;

export type Toast = { id: number; text: string; tone: "info" | "error" | "success"; action?: { label: string; run: () => void } };

type Services = { hub: HubClient; streamer: ChatStreamer; demo: DemoHub | null };

const params = typeof location !== "undefined" ? new URLSearchParams(location.search) : new URLSearchParams();
const synthetic = Math.min(Number(params.get("nodes")) || 0, 20000);

function makeDemo(): Services {
  const demo = new DemoHub({ synthetic, latencyMs: 40 });
  return { hub: new HubClient(demo), streamer: new DemoChatStreamer(demo, Number(params.get("pace") ?? 1)), demo };
}

export const services: Services = makeDemo();
/** Demo-mode in-memory copies of files written by chat edits (never touches disk). */
const demoFiles = new Map<string, string>();

type State = {
  booted: boolean;
  mode: Mode;
  conn: { url: string | null; status: ConnStatus; note?: string };
  offline: boolean;
  me: Client | null;
  view: View;
  domains: Domain[];
  nodes: Map<string, GraphNode>;
  edges: Map<string, Edge>;
  graphVersion: number;
  loading: boolean;
  loadError: string | null;
  selectedId: string | null;
  focusTick: number;
  hiddenDomains: Set<string>;
  paletteOpen: boolean;
  hubPanelOpen: boolean;
  turns: Turn[];
  draftContext: string[];
  attached: AttachedFile | null;
  toasts: Toast[];
};

type Actions = {
  boot(): Promise<void>;
  setView(v: View): void;
  select(id: string | null, opts?: { focus?: boolean; view?: View }): void;
  toggleDomain(id: string): void;
  reloadGraph(): Promise<void>;
  applyChanges(changes: Change[]): void;
  connect(url: string, token: string): Promise<void>;
  disconnect(): Promise<void>;
  useDemo(): Promise<void>;
  refreshConnection(): Promise<void>;
  /** The sample workspace opens on a node with links and two sources, so the inspector has something real to show. */
  selectSampleDefault(): void;
  toast(text: string, tone?: Toast["tone"], action?: Toast["action"]): void;
  manualEdit(ops: Operation[], label: string): Promise<boolean>;
  setPalette(open: boolean): void;
  setHubPanel(open: boolean): void;
  setDraftContext(ids: string[]): void;
  setAttached(f: AttachedFile | null): void;
  sendChat(message: string): Promise<void>;
  cancelChat(turnId: string): void;
  applyGraph(turnId: string): Promise<void>;
  discardGraph(turnId: string): void;
  undoGraph(turnId: string): Promise<void>;
  repreviewGraph(turnId: string): Promise<void>;
  applyFile(turnId: string): Promise<void>;
  discardFile(turnId: string): void;
  undoFile(turnId: string): Promise<void>;
  clearChat(): void;
};

const SAMPLE_DEFAULT = "a-chem";
let toastSeq = 0;
let turnSeq = 0;

export const errText = (e: unknown) => (e instanceof HubError ? e.message : e instanceof Error ? e.message : String(e));

export const useStore = create<State & Actions>((set, get) => {
  const patchTurn = (id: string, fn: (t: AssistantTurn) => Partial<AssistantTurn>) =>
    set((s) => ({ turns: s.turns.map((t) => (t.id === id && t.role === "assistant" ? { ...t, ...fn(t) } : t)) }));
  const turn = (id: string) => get().turns.find((t) => t.id === id && t.role === "assistant") as AssistantTurn | undefined;
  const patchGraph = (id: string, p: Partial<GraphCard>) => patchTurn(id, (t) => ({ graph: { ...t.graph!, ...p } }));
  const patchFile = (id: string, p: Partial<FileCard>) => patchTurn(id, (t) => ({ file: { ...t.file!, ...p } }));

  const wireOffline = () => {
    services.hub.onOfflineChange = (offline) => set({ offline });
  };

  const previewGraph = async (id: string, operations: Operation[]) => {
    patchTurn(id, () => ({ graph: { operations, state: "previewing" } }));
    try {
      const preview = await services.hub.preview(operations);
      patchGraph(id, { preview, state: "ready" });
    } catch (e) {
      patchGraph(id, { state: "failed", error: errText(e) });
    }
  };

  const previewFile = async (id: string, ref: AttachedFile, proposal: NonNullable<AssistantTurn["pendingFile"]>) => {
    const { name, content, preview } = proposal;
    const card: FileCard = { name: ref.name || name, path: ref.path, fileId: ref.fileId, content, demo: ref.demo, state: "previewing", diff: [] };
    patchTurn(id, () => ({ file: card }));
    try {
      if (preview) {
        // The desktop shell already bound this proposal to the picked file and previewed it.
        patchFile(id, { diff: parseUnified(preview.diff), previewId: preview.id, path: preview.path, state: "ready" });
      } else if (ref.demo) {
        const before = demoFiles.get(ref.fileId) ?? ref.text;
        patchFile(id, { diff: lineDiff(before, content), state: "ready", previewId: `demo-${id}` });
      } else {
        const p = await nativeFiles.preview(ref.fileId, content);
        patchFile(id, { diff: parseUnified(p.diff), previewId: p.id, path: p.path, state: "ready" });
      }
    } catch (e) {
      patchFile(id, { state: "failed", error: errText(e) });
    }
  };

  return {
    booted: false,
    mode: "demo",
    conn: { url: null, status: "demo" },
    offline: false,
    me: null,
    view: "web",
    domains: [],
    nodes: new Map(),
    edges: new Map(),
    graphVersion: 0,
    loading: true,
    loadError: null,
    selectedId: null,
    focusTick: 0,
    hiddenDomains: new Set(),
    paletteOpen: false,
    hubPanelOpen: false,
    turns: [],
    draftContext: [],
    attached: null,
    toasts: [],

    async boot() {
      wireOffline();
      if (isTauri() && params.get("demo") !== "1") {
        try {
          const info = await native.info();
          if (info.url && info.status !== "disconnected") {
            services.hub = new HubClient(new NativeTransport());
            services.streamer = new NativeChatStreamer();
            services.demo = null;
            wireOffline();
            set({ mode: "live", conn: { url: info.url, status: info.status as ConnStatus } });
          } else if (info.url) {
            set({ conn: { url: info.url, status: "demo", note: "The saved hub token was rejected. Pair again to reconnect." } });
          }
        } catch (e) {
          set({ conn: { url: null, status: "demo", note: errText(e) } });
        }
      }
      await get().reloadGraph();
      set({ booted: true });
      get().selectSampleDefault();
    },

    setView(view) {
      set({ view });
    },

    select(id, opts = {}) {
      set((s) => ({ selectedId: id, focusTick: opts.focus ? s.focusTick + 1 : s.focusTick, ...(opts.view ? { view: opts.view } : {}) }));
    },

    toggleDomain(id) {
      set((s) => {
        const next = new Set(s.hiddenDomains);
        if (next.has(id)) next.delete(id);
        else next.add(id);
        return { hiddenDomains: next };
      });
    },

    async reloadGraph() {
      set({ loading: true, loadError: null });
      try {
        const [me, domains, graph] = await Promise.all([services.hub.me(), services.hub.domains(), services.hub.graph({ limit: 10000 })]);
        set((s) => ({
          me,
          domains,
          nodes: new Map(graph.nodes.map((n) => [n.id, n])),
          edges: new Map(graph.edges.map((e) => [e.id, e])),
          graphVersion: s.graphVersion + 1,
          loading: false,
          selectedId: s.selectedId && graph.nodes.some((n) => n.id === s.selectedId) ? s.selectedId : null,
        }));
      } catch (e) {
        set({ loading: false, loadError: errText(e) });
      }
    },

    applyChanges(changes) {
      set((s) => {
        const nodes = new Map(s.nodes);
        const edges = new Map(s.edges);
        for (const ch of changes) {
          if (ch.entity === "node") {
            const after = ch.after as GraphNode | null;
            if (after && !after.archived) nodes.set(ch.id, after);
            else nodes.delete(ch.id);
          } else if (ch.entity === "edge") {
            const after = ch.after as Edge | null;
            if (after) edges.set(ch.id, after);
            else edges.delete(ch.id);
          }
        }
        for (const [id, e] of edges) if (!nodes.has(e.from_node_id) || !nodes.has(e.to_node_id)) edges.delete(id);
        return { nodes, edges, graphVersion: s.graphVersion + 1, selectedId: s.selectedId && nodes.has(s.selectedId) ? s.selectedId : null };
      });
    },

    async connect(url, token) {
      const info = await native.connect(url.trim(), token.trim());
      services.hub = new HubClient(new NativeTransport());
      services.streamer = new NativeChatStreamer();
      services.demo = null;
      wireOffline();
      set({ mode: "live", conn: { url: info.url ?? url, status: (info.status as ConnStatus) || "online" }, turns: [], selectedId: null, attached: null, hubPanelOpen: false });
      await get().reloadGraph();
      get().toast("Connected to your hub", "success");
    },

    async disconnect() {
      if (isTauri()) await native.disconnect();
      await get().useDemo();
      get().toast("Disconnected. Showing the demo workspace.");
    },

    async useDemo() {
      Object.assign(services, makeDemo());
      wireOffline();
      set({ mode: "demo", conn: { url: null, status: "demo" }, offline: false, turns: [], selectedId: null, attached: null });
      await get().reloadGraph();
      get().selectSampleDefault();
    },

    selectSampleDefault() {
      if (get().mode === "demo" && !get().selectedId && get().nodes.has(SAMPLE_DEFAULT)) set({ selectedId: SAMPLE_DEFAULT });
    },

    async refreshConnection() {
      if (get().mode !== "live") return;
      try {
        const info = await native.info();
        set({ conn: { url: info.url, status: info.status as ConnStatus } });
      } catch {
        /* keep last known */
      }
    },

    toast(text, tone = "info", action) {
      const id = ++toastSeq;
      set((s) => ({ toasts: [...s.toasts.slice(-3), { id, text, tone, action }] }));
      setTimeout(() => set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) })), tone === "error" ? 6500 : action ? 8000 : 3800);
    },

    async manualEdit(ops, label) {
      try {
        const batch = await services.hub.apply(ops);
        if (batch.status === "proposed") {
          get().toast("Sent to an administrator for review");
          return true;
        }
        get().applyChanges(batch.changes);
        get().toast(`${label}. Locked against sync.`, "success", {
          label: "Undo",
          run: async () => {
            try {
              const r = await services.hub.revert(batch.batch_id);
              get().applyChanges(r.changes);
              get().toast("Undone");
            } catch (e) {
              get().toast(errText(e), "error");
            }
          },
        });
        return true;
      } catch (e) {
        get().toast(errText(e), "error");
        return false;
      }
    },

    setPalette(paletteOpen) {
      set({ paletteOpen });
    },
    setHubPanel(hubPanelOpen) {
      set({ hubPanelOpen });
    },
    setDraftContext(draftContext) {
      set({ draftContext });
    },
    setAttached(attached) {
      set({ attached });
    },
    clearChat() {
      set((s) => ({ turns: s.turns.filter((t) => t.role === "assistant" && t.status === "streaming") }));
    },

    async sendChat(message) {
      const text = message.trim();
      if (!text) return;
      const { draftContext, attached, domains, hiddenDomains } = get();
      const userId = `t${++turnSeq}`;
      const id = `t${++turnSeq}`;
      const streamId = `s-${Date.now().toString(36)}-${turnSeq}`;
      const visible = domains.map((d) => d.id).filter((d) => !hiddenDomains.has(d));
      set((s) => ({
        turns: [
          ...s.turns,
          { id: userId, role: "user", text, contextIds: draftContext, fileName: attached?.name, at: Date.now() },
          { id, role: "assistant", streamId, status: "streaming", progress: [], summary: "", text: "", at: Date.now(), fileRef: attached ?? undefined },
        ],
        attached: null,
      }));
      const request = {
        message: text,
        ...(draftContext.length ? { node_ids: draftContext } : {}),
        ...(visible.length !== domains.length ? { domains: visible } : {}),
        ...(attached ? { file: { fileId: attached.fileId, name: attached.name, content: demoFiles.get(attached.fileId) ?? attached.text } } : {}),
      };
      let terminal = false;
      const onEvent = (e: ChatEvent) => {
        if (turn(id)?.status !== "streaming") return;
        switch (e.type) {
          case "progress":
            patchTurn(id, (t) => ({ progress: [...t.progress, e.text] }));
            break;
          case "summary_delta":
            patchTurn(id, (t) => ({ summary: t.summary + e.text }));
            break;
          case "text_delta":
            patchTurn(id, (t) => ({ text: t.text + e.text }));
            break;
          case "proposal":
            patchTurn(id, (t) => ({ pendingOps: [...(t.pendingOps ?? []), ...e.operations] }));
            break;
          case "file_proposal":
            patchTurn(id, () => ({ pendingFile: { name: e.name, content: e.content, preview: e.preview } }));
            break;
          case "error":
            terminal = true;
            patchTurn(id, () => ({ status: "error", error: e.message }));
            break;
          case "done": {
            terminal = true;
            const t = turn(id)!;
            patchTurn(id, () => ({ status: "done" }));
            if (t.pendingOps?.length) void previewGraph(id, t.pendingOps);
            if (t.pendingFile && t.fileRef) void previewFile(id, t.fileRef, t.pendingFile);
            break;
          }
        }
      };
      try {
        await services.streamer.start(streamId, request, onEvent);
        if (!terminal && turn(id)?.status === "streaming") patchTurn(id, () => ({ status: "interrupted", error: "The stream ended early, so its proposed edits can't be applied." }));
      } catch (e) {
        if (e instanceof HubError && e.code === "cancelled") {
          if (turn(id)?.status === "streaming") patchTurn(id, () => ({ status: "cancelled" }));
        } else if (turn(id)?.status === "streaming") patchTurn(id, () => ({ status: "error", error: errText(e) }));
      }
    },

    cancelChat(turnId) {
      const t = turn(turnId);
      if (!t || t.status !== "streaming") return;
      patchTurn(turnId, () => ({ status: "cancelled" }));
      void services.streamer.cancel(t.streamId);
    },

    async applyGraph(turnId) {
      const g = turn(turnId)?.graph;
      if (!g || g.state !== "ready") return;
      patchGraph(turnId, { state: "applying" });
      try {
        const batch = await services.hub.apply(g.operations, g.preview?.preview_token);
        if (batch.status === "proposed") {
          patchGraph(turnId, { state: "proposed", applied: batch });
          get().toast("Saved as a proposal for review");
          return;
        }
        get().applyChanges(batch.changes);
        patchGraph(turnId, { state: "applied", applied: batch });
      } catch (e) {
        const stale = e instanceof HubError && e.code === "conflict";
        patchGraph(turnId, { state: stale ? "stale" : "failed", error: errText(e) });
      }
    },

    discardGraph(turnId) {
      patchGraph(turnId, { state: "discarded" });
    },

    async repreviewGraph(turnId) {
      const g = turn(turnId)?.graph;
      if (g) await previewGraph(turnId, g.operations);
    },

    async undoGraph(turnId) {
      const g = turn(turnId)?.graph;
      if (!g?.applied || g.state !== "applied") return;
      patchGraph(turnId, { state: "reverting" });
      try {
        const res = await services.hub.revert(g.applied.batch_id);
        get().applyChanges(res.changes);
        patchGraph(turnId, { state: "reverted" });
      } catch (e) {
        patchGraph(turnId, { state: "applied", error: errText(e) });
        get().toast(errText(e), "error");
      }
    },

    async applyFile(turnId) {
      const f = turn(turnId)?.file;
      if (!f || f.state !== "ready" || !f.previewId) return;
      patchFile(turnId, { state: "applying", error: undefined });
      try {
        if (f.demo) {
          demoFiles.set(f.fileId, f.content);
          patchFile(turnId, { state: "applied", undoId: `demo-undo-${turnId}` });
          return;
        }
        const res = await nativeFiles.apply(f.previewId);
        if (!res) patchFile(turnId, { state: "ready" });
        else patchFile(turnId, { state: "applied", undoId: res.undoId, path: res.path });
      } catch (e) {
        patchFile(turnId, { state: "failed", error: errText(e) });
      }
    },

    discardFile(turnId) {
      patchFile(turnId, { state: "discarded" });
    },

    async undoFile(turnId) {
      const t = turn(turnId);
      const f = t?.file;
      if (!f || f.state !== "applied" || !f.undoId) return;
      patchFile(turnId, { state: "reverting" });
      try {
        if (f.demo) {
          demoFiles.set(f.fileId, t!.fileRef?.text ?? "");
          patchFile(turnId, { state: "reverted" });
          return;
        }
        const res = await nativeFiles.undo(f.undoId);
        patchFile(turnId, { state: res ? "reverted" : "applied" });
      } catch (e) {
        patchFile(turnId, { state: "applied", error: errText(e) });
      }
    },
  };
});

export const domainColor = (domains: Domain[], id: string) => domains.find((d) => d.id === id)?.color ?? "#9AA3C7";
