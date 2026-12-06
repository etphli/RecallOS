import { create } from "zustand";
import { HubClient } from "../api/hub";
import { HubError, isTauri, native, NativeTransport } from "../api/transport";
import { NativeChatStreamer, type ChatConnector, type ChatEvent, type ChatExecution, type ChatInput, type ChatStreamer } from "../api/chat";
import { files as nativeFiles } from "../api/native";
import type { Batch, Change, Client, ConnectorOverview, Domain, Edge, GraphNode, Operation } from "../api/types";
import { DemoHub } from "../demo/demoHub";
import { DemoChatStreamer } from "../demo/demoModel";
import { lineDiff, parseUnified, type DiffLine } from "../lib/diff";

export const VIEWS = ["web", "tree", "chat", "connectors", "access"] as const;
export type View = (typeof VIEWS)[number];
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

export type UserTurn = { id: string; role: "user"; text: string; contextIds: string[]; fileName?: string; standalone?: true; cachedContext?: true; at: number };
export type AssistantTurn = {
  connectorContext?: ChatConnector[];
  execution?: ChatExecution;
  id: string;
  role: "assistant";
  streamId: string;
  status: "streaming" | "done" | "cancelled" | "interrupted" | "error";
  contextId?: string;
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

type ToastAction = { label: string; run: () => void };
type ToastBase = { id: number; text: string; tone: "info" | "error" | "success" };
type PropertySave = { batchId: string; label: string; previous?: PropertySave };
type PropertySaveToast = ToastBase & { kind: "property-save"; nodeId: string; save: PropertySave };
export type Toast = (ToastBase & { kind: "notice"; action?: ToastAction }) | PropertySaveToast;
type PropertyWrite = { kind: "save" | "undo"; task: Promise<unknown> };

type Services = { hub: HubClient; streamer: ChatStreamer; demo: DemoHub | null };

const params = typeof location !== "undefined" ? new URLSearchParams(location.search) : new URLSearchParams();
const synthetic = Math.min(Number(params.get("nodes")) || 0, 20000);

function makeDemo(): Services {
  const demo = new DemoHub({ synthetic, latencyMs: 40 });
  return { hub: new HubClient(demo), streamer: new DemoChatStreamer(demo, Number(params.get("pace") ?? 1)), demo };
}

export const services: Services = makeDemo();
const nativeStreamer = new NativeChatStreamer();
/** Demo-mode in-memory copies of files written by chat edits (never touches disk). */
const demoFiles = new Map<string, string>();

type State = {
  booted: boolean;
  mode: Mode;
  conn: { url: string | null; status: ConnStatus; note?: string };
  offline: boolean;
  offlineGraphAvailable: boolean;
  me: Client | null;
  view: View;
  domains: Domain[];
  nodes: Map<string, GraphNode>;
  edges: Map<string, Edge>;
  graphVersion: number;
  neighborhoodVersion: number;
  workspaceVersion: number;
  connectors: ConnectorOverview | null;
  connectorFocus: string | null;
  connectorsError: string | null;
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
  propertyWrites: ReadonlyMap<string, PropertyWrite>;
};

type Actions = {
  boot(): Promise<void>;
  setView(v: View): void;
  openConnector(id: string): void;
  select(id: string | null, opts?: { focus?: boolean; view?: View }): void;
  toggleDomain(id: string): void;
  reloadGraph(afterCurrent?: boolean): Promise<void>;
  refreshConnectors(afterCurrent?: boolean): Promise<void>;
  applyChanges(changes: Change[], linkedNodes?: GraphNode[]): void;
  connect(url: string, token: string): Promise<void>;
  disconnect(): Promise<void>;
  useDemo(): Promise<void>;
  /** The sample workspace opens on a node with links and two sources, so the inspector has something real to show. */
  selectSampleDefault(): void;
  toast(text: string, tone?: Toast["tone"], action?: ToastAction): void;
  dismissToast(id: number): void;
  undoPropertySave(id: number): Promise<void>;
  manualEdit(ops: Operation[], label: string, linkedNodes?: GraphNode[]): Promise<boolean>;
  saveProperty(nodeId: string, key: string, value: unknown, label: string): Promise<boolean>;
  setPalette(open: boolean): void;
  setHubPanel(open: boolean): void;
  setDraftContext(ids: string[]): void;
  setAttached(f: AttachedFile | null): void;
  sendChat(message: string, execution?: ChatExecution, autoApply?: boolean): Promise<void>;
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

function sameData(a: unknown, b: unknown) {
  return a === b || JSON.stringify(a) === JSON.stringify(b);
}

function reconcile<T extends { id: string }>(previous: Map<string, T>, incoming: T[]) {
  const next = new Map<string, T>();
  let changed = previous.size !== incoming.length;
  for (const item of incoming) {
    const existing = previous.get(item.id);
    if (existing && sameData(existing, item)) next.set(item.id, existing);
    else {
      changed = true;
      next.set(item.id, item);
    }
  }
  return changed ? next : previous;
}

function authorizationChanged(previous: Client | null, next: Client) {
  return previous && (previous.id !== next.id || previous.is_admin !== next.is_admin
    || previous.write_policy !== next.write_policy
    || previous.allowed_domains.some((domain) => !next.allowed_domains.includes(domain)));
}

const REPAIR_NOTE = "The saved hub token was rejected. Pair this device again with a new token.";

// A sync or mutation can finish during a read. Queue one fresh read behind it.
function serializeRefresh(refresh: (hub: HubClient) => Promise<void>) {
  let active: { hub: HubClient; again: boolean; done: Promise<void> } | undefined;
  return (afterCurrent = false) => {
    const hub = services.hub;
    if (active?.hub === hub) {
      active.again ||= afterCurrent;
      return active.done;
    }
    const task = { hub, again: false, done: Promise.resolve() };
    active = task;
    task.done = (async () => {
      try {
        do {
          task.again = false;
          await refresh(hub);
        } while (task.again && services.hub === hub);
      } finally {
        if (active === task) active = undefined;
      }
    })();
    return task.done;
  };
}

export const useStore = create<State & Actions>((set, get) => {
  const patchTurn = (id: string, fn: (t: AssistantTurn) => Partial<AssistantTurn>) =>
    set((s) => ({ turns: s.turns.map((t) => (t.id === id && t.role === "assistant" ? { ...t, ...fn(t) } : t)) }));
  const turn = (id: string) => get().turns.find((t) => t.id === id && t.role === "assistant") as AssistantTurn | undefined;
  const patchGraph = (id: string, p: Partial<GraphCard>) => patchTurn(id, (t) => ({ graph: { ...t.graph!, ...p } }));
  const patchFile = (id: string, p: Partial<FileCard>) => patchTurn(id, (t) => ({ file: { ...t.file!, ...p } }));

  async function queuePropertyWrite<T>(nodeId: string, kind: PropertyWrite["kind"], write: () => Promise<T>): Promise<T> {
    const task = (get().propertyWrites.get(nodeId)?.task ?? Promise.resolve()).then(write);
    const pending = { kind, task };
    set((s) => ({ propertyWrites: new Map(s.propertyWrites).set(nodeId, pending) }));
    try {
      return await task;
    } finally {
      set((s) => {
        if (s.propertyWrites.get(nodeId) !== pending) return s;
        const propertyWrites = new Map(s.propertyWrites);
        propertyWrites.delete(nodeId);
        return { propertyWrites };
      });
    }
  }

  const addToast = (toast: Toast) => set((s) => {
    const toasts = s.toasts.filter((t) => t.kind !== "property-save" || toast.kind !== "property-save" || t.nodeId !== toast.nodeId);
    toasts.push(toast);
    // Keep at most four. Plain notices make way first so an Undo stays reachable.
    if (toasts.length > 4) {
      const plain = toasts.findIndex((t) => t.kind === "notice" && !t.action);
      toasts.splice(plain >= 0 ? plain : 0, 1);
    }
    return { toasts };
  });

  const showPropertySave = (nodeId: string, save: PropertySave) => addToast({
    id: ++toastSeq,
    kind: "property-save",
    nodeId,
    save,
    text: `${save.label}. Locked against sync.`,
    tone: "success",
  });

  function manualEdit(ops: Operation[], label: string, { propertyNodeId, linkedNodes }: { propertyNodeId?: string; linkedNodes?: GraphNode[] } = {}) {
    const hub = services.hub;
    const workspace = get().workspaceVersion;
    const current = () => get().workspaceVersion === workspace;
    const apply = async () => {
      if (!current()) return false;
      try {
        const batch = await hub.apply(ops);
        if (!current()) return false;
        if (batch.status === "proposed") {
          get().toast("Sent to an administrator for review");
          return true;
        }
        get().applyChanges(batch.changes, linkedNodes);
        if (propertyNodeId !== undefined) {
          const notice = get().toasts.find((t) => t.kind === "property-save" && t.nodeId === propertyNodeId);
          const previous = notice?.kind === "property-save" ? notice.save : undefined;
          showPropertySave(propertyNodeId, { batchId: batch.batch_id, label, previous });
          return true;
        }
        get().toast(`${label}. Locked against sync.`, "success", {
          label: "Undo",
          run: async () => {
            if (!current()) return;
            try {
              const reverted = await hub.revert(batch.batch_id);
              if (!current()) return;
              get().applyChanges(reverted.changes);
              get().toast("Undone");
            } catch (e) {
              if (current()) get().toast(errText(e), "error");
            }
          },
        });
        return true;
      } catch (e) {
        if (current()) get().toast(errText(e), "error");
        return false;
      }
    };
    return propertyNodeId === undefined ? apply() : queuePropertyWrite(propertyNodeId, "save", apply);
  }

  const clearWorkspace = (): Partial<State> => {
    const s = get();
    for (const t of s.turns) {
      if (t.role === "assistant" && t.status === "streaming") {
        if (t.execution?.cachedContext) void nativeStreamer.cancel(t.streamId).catch(() => {});
        else if (!t.execution?.standalone) void services.streamer.cancel(t.streamId).catch(() => {});
      }
    }
    return {
      me: null,
      offlineGraphAvailable: false,
      domains: [],
      nodes: new Map(),
      edges: new Map(),
      graphVersion: s.graphVersion + 1,
      workspaceVersion: s.workspaceVersion + 1,
      selectedId: null,
      hiddenDomains: new Set(),
      focusTick: 0,
      paletteOpen: false,
      turns: s.turns.filter((t) => t.role === "user"
        ? t.standalone && !t.cachedContext
        : t.execution?.standalone && !t.execution.cachedContext),
      draftContext: [],
      attached: null,
      toasts: [],
      propertyWrites: new Map(),
      connectors: null,
      connectorFocus: null,
      connectorsError: null,
      loadError: null,
      loading: true,
    };
  };

  const showDemo = (url: string | null = null, note?: string) => {
    const cleared = clearWorkspace();
    Object.assign(services, makeDemo());
    set({
      ...cleared, mode: "demo", offline: false, hubPanelOpen: !!note,
      conn: { url, status: note ? "disconnected" : "demo", note },
    });
    void get().reloadGraph().then(() => get().selectSampleDefault());
  };

  const showLive = (url: string, offline: boolean) => {
    const cleared = clearWorkspace();
    const hub = new HubClient(new NativeTransport((error) => {
      if (services.hub === hub && (error.status === 401 || error.code === "not_connected")) {
        showDemo(url, REPAIR_NOTE);
      }
    }));
    hub.onOfflineChange = (cached) => {
      if (services.hub === hub && cached !== get().offline) void get().reloadGraph();
    };
    Object.assign(services, { hub, streamer: nativeStreamer, demo: null });
    set({ ...cleared, mode: "live", offline, conn: { url, status: offline ? "offline" : "online" }, hubPanelOpen: false });
  };

  const reloadGraph = serializeRefresh(async (hub) => {
    // Track cache use for this refresh independently of concurrent UI requests.
    const reader = new HubClient(hub.transport);
    let usedCache = false;
    reader.onOfflineChange = (cached) => { usedCache ||= cached; };
    try {
      let me = await reader.me();
      if (services.hub !== hub) return;
      const live = get().mode === "live";
      if (live && authorizationChanged(get().me, me)) {
        set({ ...clearWorkspace(), me });
      }
      let version = get().graphVersion;
      const [domains, graph] = await Promise.all([reader.domains(), reader.graph({ limit: 10000 })]);
      if (services.hub !== hub) return;
      if (live) {
        // Each native read checks grants. A revocation between reads can narrow
        // the domain list after /me has already returned.
        const grants = new Set(domains.map((domain) => domain.id));
        me = { ...me, allowed_domains: me.allowed_domains.filter((domain) => grants.has(domain)) };
        if (authorizationChanged(get().me, me)) {
          set({ ...clearWorkspace(), me });
          version = get().graphVersion;
        }
      }
      if (version !== get().graphVersion) {
        void reloadGraph(true);
        return;
      }
      const selectedId = get().selectedId;
      const snapshotIds = new Set(graph.nodes.map((node) => node.id));
      const hasOlderLinks = selectedId && [...get().edges.values()].some((edge) => (
        (edge.from_node_id === selectedId && !snapshotIds.has(edge.to_node_id))
        || (edge.to_node_id === selectedId && !snapshotIds.has(edge.from_node_id))
      ));
      if (live && !usedCache && selectedId && (!snapshotIds.has(selectedId) || hasOlderLinks)) {
        // Keep the selected node and its visible links when they fall outside the recent graph.
        try {
          const neighborhood = await reader.node(selectedId, 1);
          graph.nodes.push(...neighborhood.nodes.filter((node) => !node.archived && !snapshotIds.has(node.id)));
          const knownEdges = new Set(graph.edges.map((edge) => edge.id));
          graph.edges.push(...neighborhood.edges.filter((edge) => !knownEdges.has(edge.id)));
        } catch (e) {
          if (!(e instanceof HubError && e.status === 404)) throw e;
        }
        if (services.hub !== hub) return;
        if (version !== get().graphVersion || selectedId !== get().selectedId) {
          void reloadGraph(true);
          return;
        }
      }
      set((s) => {
        const keepGraph = usedCache && !s.loading && !s.loadError;
        const grants = new Set(me.allowed_domains);
        const incoming = live ? graph.nodes.filter((node) => grants.has(node.domain_id)) : graph.nodes;
        const nodes = keepGraph ? s.nodes : reconcile(s.nodes, incoming);
        const edges = keepGraph ? s.edges : reconcile(s.edges, graph.edges.filter((edge) =>
          nodes.has(edge.from_node_id) && nodes.has(edge.to_node_id)));
        const changed = nodes !== s.nodes || edges !== s.edges;
        const scopedDomains = live ? domains.filter((domain) => grants.has(domain.id)) : domains;
        const status = s.mode === "demo" ? s.conn.status : usedCache ? "offline" : "online";
        const next = {
          me: s.me && sameData(s.me, { ...me, last_seen_at: s.me.last_seen_at }) ? s.me : me,
          domains: keepGraph || sameData(s.domains, scopedDomains) ? s.domains : scopedDomains,
          nodes,
          edges,
          graphVersion: changed ? s.graphVersion + 1 : s.graphVersion,
          // A locked node can keep identical graph fields while its source changes.
          neighborhoodVersion: s.neighborhoodVersion + (live && !usedCache && s.selectedId ? 1 : 0),
          selectedId: s.selectedId && nodes.has(s.selectedId) ? s.selectedId : null,
          offline: usedCache,
          offlineGraphAvailable: usedCache,
          conn: s.conn.status === status ? s.conn : { ...s.conn, status },
          loading: false,
          loadError: null,
        };
        return Object.entries(next).every(([key, value]) => Reflect.get(s, key) === value) ? s : next;
      });
    } catch (e) {
      if (services.hub !== hub) return;
      const s = get();
      if (s.mode === "live" && e instanceof HubError && e.status === 403) {
        // The workspace reads only require a valid pairing, even without grants.
        showDemo(s.conn.url, REPAIR_NOTE);
        return;
      }
      const offline = usedCache || (e instanceof HubError && e.code === "offline");
      set({
        loading: false,
        // The previous graph can stay on screen even when a scoped cache read fails.
        offlineGraphAvailable: false,
        loadError: s.loading || s.loadError ? errText(e) : null,
        ...(offline && !s.offline ? { offline, conn: { ...s.conn, status: "offline" } } : {}),
      });
    }
  });

  const refreshConnectors = serializeRefresh(async (hub) => {
    const workspace = get().workspaceVersion;
    const current = () => services.hub === hub && get().workspaceVersion === workspace;
    try {
      const next = await hub.connectorOverview();
      if (!current()) return;
      const previous = get().connectors;
      if (previous && hub.offline) return;
      if (!sameData(previous, next) || get().connectorsError) set({ connectors: next, connectorsError: null });
      if (!previous || hub.offline || get().mode !== "live") return;
      const finished = next.workers.some((worker) => {
        const before = previous.workers.find((candidate) => candidate.connector === worker.connector && candidate.device === worker.device);
        return worker.last_run && worker.last_run.finished_at !== before?.last_run?.finished_at;
      });
      if (finished) void reloadGraph(true);
    } catch (e) {
      if (current() && get().connectorsError !== errText(e)) set({ connectorsError: errText(e) });
    }
  });

  let bootTask: Promise<void> | undefined;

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
    offlineGraphAvailable: false,
    me: null,
    view: isTauri() ? "web" : VIEWS.find((view) => view === params.get("view")) ?? "web",
    domains: [],
    nodes: new Map(),
    edges: new Map(),
    graphVersion: 0,
    neighborhoodVersion: 0,
    workspaceVersion: 0,
    connectors: null,
    connectorFocus: null,
    connectorsError: null,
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
    propertyWrites: new Map(),

    boot() {
      bootTask ??= (async () => {
        if (isTauri() && params.get("demo") !== "1") {
          try {
            const info = await native.info();
            if (info.url && info.status === "disconnected") showDemo(info.url, REPAIR_NOTE);
            else if (info.url) showLive(info.url, info.status === "offline");
          } catch (e) {
            showDemo(null, errText(e));
          }
        }
        await reloadGraph();
        set({ booted: true });
        get().selectSampleDefault();
      })();
      return bootTask;
    },

    setView(view) {
      set({ view, connectorFocus: null });
    },

    openConnector(id) {
      set({ view: "connectors", connectorFocus: id });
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

    reloadGraph,
    refreshConnectors,

    applyChanges(changes, linkedNodes = []) {
      let restored = false;
      set((s) => {
        const nodes = new Map(s.nodes);
        const edges = new Map(s.edges);
        const linkTargets = new Map(linkedNodes.filter((node) => !node.archived && s.me?.allowed_domains.includes(node.domain_id))
          .map((node) => [node.id, node]));
        for (const ch of changes) {
          if (ch.entity === "node") {
            const after = ch.after as GraphNode | null;
            if (after && !after.archived) {
              if ((ch.before as GraphNode | null)?.archived) restored = true;
              nodes.set(ch.id, after);
            } else nodes.delete(ch.id);
          } else if (ch.entity === "edge") {
            const after = ch.after as Edge | null;
            if (after) {
              for (const id of [after.from_node_id, after.to_node_id]) {
                const target = linkTargets.get(id);
                if (target && !nodes.has(id)) nodes.set(id, target);
              }
              edges.set(ch.id, after);
            } else edges.delete(ch.id);
          }
        }
        for (const [id, e] of edges) if (!nodes.has(e.from_node_id) || !nodes.has(e.to_node_id)) edges.delete(id);
        return { nodes, edges, graphVersion: s.graphVersion + 1, selectedId: s.selectedId && nodes.has(s.selectedId) ? s.selectedId : null };
      });
      // Archive hides incident links without editing them, so its undo only returns the node.
      if (restored) void reloadGraph(true);
    },

    async connect(url, token) {
      const info = await native.connect(url.trim(), token.trim());
      showLive(info.url ?? url.trim(), info.status === "offline");
      await reloadGraph();
      if (get().mode === "live") get().toast("Connected to your hub", "success");
    },

    async disconnect() {
      if (isTauri()) await native.disconnect();
      await get().useDemo();
      get().toast("Disconnected. Showing the demo workspace.");
    },

    async useDemo() {
      showDemo();
      await reloadGraph();
    },

    selectSampleDefault() {
      if (get().mode === "demo" && !get().selectedId && get().nodes.has(SAMPLE_DEFAULT)) set({ selectedId: SAMPLE_DEFAULT });
    },

    toast(text, tone = "info", action) {
      addToast({ id: ++toastSeq, kind: "notice", text, tone, action });
    },

    dismissToast(id) {
      set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) }));
    },

    async undoPropertySave(id) {
      const notice = get().toasts.find((t) => t.id === id);
      if (notice?.kind !== "property-save" || get().propertyWrites.has(notice.nodeId)) return;
      const { nodeId, save } = notice;
      const hub = services.hub;
      const workspace = get().workspaceVersion;
      await queuePropertyWrite(nodeId, "undo", async () => {
        if (!get().toasts.some((t) => t.id === id)) return;
        try {
          const reverted = await hub.revert(save.batchId);
          if (get().workspaceVersion !== workspace) return;
          get().applyChanges(reverted.changes);
          if (!get().toasts.some((t) => t.id === id)) return;
          if (save.previous) showPropertySave(nodeId, save.previous);
          else {
            get().dismissToast(id);
            get().toast("Undone");
          }
        } catch (e) {
          if (get().workspaceVersion === workspace) get().toast(errText(e), "error");
        }
      });
    },

    manualEdit(ops, label, linkedNodes) {
      return manualEdit(ops, label, { linkedNodes });
    },

    saveProperty(nodeId, key, value, label) {
      return manualEdit([{ op: "update_node", id: nodeId, properties: { [key]: value } }], label, { propertyNodeId: nodeId });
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

    async sendChat(message, execution, autoApply = false) {
      const text = message.trim();
      if (!text) return;
      const { mode, draftContext, attached: pickedFile, domains, hiddenDomains, turns, workspaceVersion } = get();
      let standalone = execution?.standalone === true;
      let cachedContext = false;
      if (standalone && (!isTauri() || execution?.host !== "local")) return;
      const streamer = standalone ? nativeStreamer : services.streamer;
      const sampleChat = mode === "demo" && !standalone;
      const attached = pickedFile?.demo === sampleChat ? pickedFile : null;
      const contextIds = standalone ? [] : draftContext;
      const userId = `t${++turnSeq}`;
      const id = `t${++turnSeq}`;
      const streamId = crypto.randomUUID();
      const visible = domains.map((d) => d.id).filter((d) => !hiddenDomains.has(d));
      function previousTurns(withoutHub: boolean, usingCache: boolean) {
        const previous = [];
        for (let i = turns.length - 1; i >= 0 && previous.length < 4; i--) {
          const earlier = turns[i];
          if (earlier.role !== "assistant" || earlier.status !== "done" || !earlier.contextId) continue;
          if ((earlier.execution?.standalone === true) !== withoutHub) continue;
          if ((earlier.execution?.cachedContext === true) !== usingCache) continue;
          if (earlier.fileRef && (!attached || earlier.fileRef.path !== attached.path || earlier.fileRef.text !== attached.text)) continue;
          previous.push({
            id: earlier.contextId,
            pending_graph: earlier.graph?.state === "previewing" || earlier.graph?.state === "ready",
            pending_file: earlier.file?.state === "previewing" || earlier.file?.state === "ready",
          });
        }
        return previous.reverse();
      }
      set((s) => ({
        turns: [
          ...s.turns,
          { id: userId, role: "user", text, contextIds, fileName: attached?.name, standalone: execution?.standalone, at: Date.now() },
          { id, role: "assistant", streamId, status: "streaming", progress: [], summary: "", text: "", at: Date.now(), fileRef: attached ?? undefined, execution },
        ],
        attached: null,
      }));
      const file = attached ? { fileId: attached.fileId, name: attached.name, content: demoFiles.get(attached.fileId) ?? attached.text } : undefined;
      const request: ChatInput = {
        message: text,
        execution,
        ...(contextIds.length ? { node_ids: contextIds } : {}),
        ...(!standalone && domains.length ? { domains: visible } : {}),
        file,
        previous_turns: previousTurns(standalone, false),
        ...(execution?.host === "local" && !standalone ? { cached_previous_turns: previousTurns(true, true) } : {}),
      };
      let terminal = false;
      let contextId: string | undefined;
      const onEvent = (e: ChatEvent) => {
        if (((!standalone || cachedContext) && workspaceVersion !== get().workspaceVersion) || turn(id)?.status !== "streaming") return;
        switch (e.type) {
          case "cached_context": {
            if (standalone || execution?.host !== "local" || streamer !== nativeStreamer) break;
            standalone = true;
            cachedContext = true;
            const localExecution: ChatExecution = { ...execution, standalone: true, cachedContext: true };
            set((s) => ({ turns: s.turns.map((t) => {
              if (t.id === userId && t.role === "user") return { ...t, standalone: true, cachedContext: true };
              if (t.id === id && t.role === "assistant") return { ...t, execution: localExecution, progress: ["Hub unavailable. Checking the cached graph"] };
              return t;
            }) }));
            break;
          }
          case "connector_context":
            if (!standalone) patchTurn(id, () => ({ connectorContext: e.connectors }));
            break;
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
            if (!standalone) patchTurn(id, (t) => ({ pendingOps: [...(t.pendingOps ?? []), ...e.operations] }));
            break;
          case "file_proposal":
            patchTurn(id, () => ({ pendingFile: { name: e.name, content: e.content, preview: e.preview } }));
            break;
          case "context":
            contextId = e.id;
            break;
          case "error":
            terminal = true;
            patchTurn(id, () => ({ status: "error", error: e.message }));
            break;
          case "done": {
            terminal = true;
            const t = turn(id)!;
            const includeContext = get().turns.some((candidate) => candidate.id === userId);
            patchTurn(id, () => ({ status: "done", contextId: includeContext ? contextId : undefined }));
            const auto = autoApply && (standalone || get().mode === "live");
            const stillAllowed = async () => auto && await nativeFiles.autoApply().catch(() => false)
              && (standalone && !cachedContext || get().workspaceVersion === workspaceVersion);
            if (t.pendingOps?.length) void previewGraph(id, t.pendingOps).then(async () => {
              if (await stillAllowed()) await get().applyGraph(id);
            });
            if (t.pendingFile && t.fileRef) void previewFile(id, t.fileRef, t.pendingFile).then(async () => {
              if (await stillAllowed()) await get().applyFile(id);
            });
            break;
          }
        }
      };
      try {
        await streamer.start(streamId, request, onEvent);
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
      void (t.execution?.standalone ? nativeStreamer : services.streamer).cancel(t.streamId);
    },

    async applyGraph(turnId) {
      const g = turn(turnId)?.graph;
      if (!g || g.state !== "ready") return;
      patchGraph(turnId, { state: "applying" });
      try {
        const batch = await services.hub.apply(g.operations, g.preview?.preview_token);
        if (!turn(turnId)) return;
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
        if (!turn(turnId)) return;
        get().applyChanges(res.changes);
        patchGraph(turnId, { state: "reverted" });
      } catch (e) {
        if (!turn(turnId)) return;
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
