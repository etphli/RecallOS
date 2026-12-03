import { Fragment, useCallback, useEffect, useMemo, useState } from "react";
import { useStore, VIEWS, type View } from "./state/store";
import { TopBar } from "./components/TopBar";
import { StatusBar } from "./components/StatusBar";
import { Explorer } from "./components/Explorer";
import { HubPanel } from "./components/HubPanel";
import { CommandPalette } from "./components/CommandPalette";
import { Toasts } from "./components/Toasts";
import { NarrowBar, type Sheet } from "./components/NarrowBar";
import { StartupClarification } from "./components/StartupClarification";
import { WebView, useWebStats } from "./views/web/WebView";
import { Inspector } from "./views/web/Inspector";
import { TreeView, TreeDock } from "./views/tree/TreeView";
import { ChatSide, ChatView } from "./views/chat/ChatView";
import { ConnectorsView } from "./views/connectors/ConnectorsView";
import { AccessDock, AccessView } from "./views/access/AccessView";
import { isTauri } from "./api/transport";

const WITH_EXPLORER = new Set<View>(["web", "tree", "chat"]);
const GRAPH_REFRESH_MS = 15000;

export function App() {
  const booted = useStore((s) => s.booted);
  const boot = useStore((s) => s.boot);
  const view = useStore((s) => s.view);
  const mode = useStore((s) => s.mode);
  const offline = useStore((s) => s.offline);
  const loadError = useStore((s) => s.loadError);
  const loading = useStore((s) => s.loading);
  const reloadGraph = useStore((s) => s.reloadGraph);
  const workspaceVersion = useStore((s) => s.workspaceVersion);
  const connectors = useStore((s) => s.connectors);
  const refreshConnectors = useStore((s) => s.refreshConnectors);
  const stats = useWebStats();
  const [sheet, setSheet] = useState<Sheet>(null);
  const revealNodeDetails = useCallback(() => {
    if (window.matchMedia("(max-width: 960px)").matches) setSheet("dock");
  }, []);
  const { needs, syncing } = useMemo(() => {
    const workers = connectors?.workers ?? [];
    const managed = new Set(workers.map((worker) => worker.connector));
    const legacy = (connectors?.connectors ?? []).filter((source) => !managed.has(source.connector) && source.status !== "connected");
    const attention = workers.filter((worker) =>
      !worker.worker_authorized || worker.activity === "expired" ||
      (worker.continuous && !worker.online) ||
      (worker.last_run && worker.last_run.status !== "connected"),
    );
    return {
      needs: legacy.length + attention.length,
      syncing: workers.some((worker) => worker.activity === "queued" || worker.activity === "running"),
    };
  }, [connectors]);

  useEffect(() => {
    void boot();
  }, [boot]);

  useEffect(() => {
    if (!booted) return;
    void refreshConnectors();
    if (mode !== "live") return;
    const timer = setInterval(() => void refreshConnectors(), syncing || view === "connectors" ? 5000 : 30000);
    return () => clearInterval(timer);
  }, [booted, mode, view, syncing, workspaceVersion, refreshConnectors]);

  useEffect(() => {
    if (!booted || mode !== "live") return;
    const refresh = () => { void reloadGraph(); };
    const foreground = () => {
      if (document.visibilityState === "visible") refresh();
    };
    const timer = setInterval(refresh, GRAPH_REFRESH_MS);
    window.addEventListener("focus", foreground);
    window.addEventListener("online", refresh);
    document.addEventListener("visibilitychange", foreground);
    return () => {
      clearInterval(timer);
      window.removeEventListener("focus", foreground);
      window.removeEventListener("online", refresh);
      document.removeEventListener("visibilitychange", foreground);
    };
  }, [booted, mode, reloadGraph]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const mod = e.metaKey || e.ctrlKey;
      if (mod && e.key.toLowerCase() === "k") {
        e.preventDefault();
        useStore.getState().setPalette(!useStore.getState().paletteOpen);
      } else if (mod && /^[1-5]$/.test(e.key)) {
        e.preventDefault();
        useStore.getState().setView(VIEWS[Number(e.key) - 1]);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // A narrow window shows the rail or dock as a sheet. Leaving the view closes it, and
  // picking a node from the rail closes it too, opening the details on the Web view.
  useEffect(() => setSheet(null), [view]);
  useEffect(() => {
    if (!sheet) return;
    const panel = document.querySelector<HTMLElement>(`.workspace > .${sheet}`);
    const toggle = document.querySelector<HTMLButtonElement>(`.narrow-${sheet}`);
    const width = window.matchMedia(sheet === "rail" ? "(max-width: 680px)" : "(max-width: 960px)");
    if (!panel || !width.matches) {
      setSheet(null);
      return;
    }
    panel.tabIndex = -1;
    panel.focus({ preventScroll: true });
    const onResize = () => {
      if (!width.matches) setSheet(null);
    };
    width.addEventListener("change", onResize);
    const onKey = (e: KeyboardEvent) => {
      if (e.target instanceof Element && e.target.closest("dialog[open]")) return;
      if (e.key === "Escape" && !useStore.getState().paletteOpen && !useStore.getState().hubPanelOpen) {
        e.preventDefault();
        e.stopPropagation();
        setSheet(null);
      }
    };
    // Capture runs before the palette's own Escape handler closes it.
    window.addEventListener("keydown", onKey, true);
    return () => {
      width.removeEventListener("change", onResize);
      window.removeEventListener("keydown", onKey, true);
      panel.removeAttribute("tabindex");
      if (document.activeElement === document.body || panel.contains(document.activeElement)) {
        toggle?.focus({ preventScroll: true });
      }
    };
  }, [sheet]);

  const dock = view === "web" ? <Inspector /> : view === "tree" ? <TreeDock /> : view === "chat" ? <ChatSide /> : view === "access" ? <AccessDock /> : null;
  const graphReady = booted && !loading && !loadError;
  const chatAvailable = booted && view === "chat" && (graphReady || isTauri());

  return (
    <div className="app">
      <TopBar attention={{ connectors: needs }} />
      {mode === "live" && offline && (
        <div className="notice" role="status">
          <span>{loadError || loading
            ? "The hub isn't reachable and a cached graph isn't available yet."
            : "The hub isn't reachable. You're seeing the last synced graph. Edits need the hub."}</span>
          <button className="btn small" onClick={() => reloadGraph(true)}>Retry</button>
        </div>
      )}
      {graphReady && <NarrowBar view={view} rail={WITH_EXPLORER.has(view)} dock={!!dock} sheet={sheet} setSheet={setSheet} />}
      <div className="workspace" data-view={view} data-rail={graphReady && WITH_EXPLORER.has(view) || undefined} data-dock={graphReady && !!dock || undefined} data-sheet={graphReady ? sheet ?? undefined : undefined}>
        {(!booted || loading) && !chatAvailable ? (
          <div className="loading">Opening your graph</div>
        ) : loadError && !chatAvailable ? (
          <div className="loading">
            <p>Couldn't load the graph: {loadError}</p>
            <button className="btn" onClick={() => reloadGraph()}>Try again</button>
          </div>
        ) : (
          <Fragment key={workspaceVersion}>
            {graphReady && WITH_EXPLORER.has(view) && <Explorer onChoose={sheet === "rail" ? () => setSheet(view === "web" ? "dock" : null) : undefined} />}
            <main className="main" inert={graphReady && sheet !== null}>
              {/* The web stays mounted so its layout and camera survive tab switches. */}
              <div className="pane" hidden={view !== "web"}>
                <WebView onInspect={revealNodeDetails} />
              </div>
              {view === "tree" && <div className="pane scroll"><TreeView /></div>}
              {view === "chat" && <div className="pane"><ChatView /></div>}
              {view === "connectors" && <div className="pane scroll"><ConnectorsView /></div>}
              {view === "access" && <div className="pane scroll"><AccessView /></div>}
            </main>
            {graphReady && dock}
          </Fragment>
        )}
        <HubPanel />
        {!chatAvailable && <Toasts />}
      </div>
      <StatusBar fps={stats.fps} settling={stats.settling} />
      <CommandPalette key={`palette-${workspaceVersion}`} />
      <StartupClarification key={`clarification-${workspaceVersion}`} />
    </div>
  );
}
