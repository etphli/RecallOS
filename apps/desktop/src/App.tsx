import { useEffect, useState } from "react";
import { services, useStore, type View } from "./state/store";
import { TopBar } from "./components/TopBar";
import { StatusBar } from "./components/StatusBar";
import { Explorer } from "./components/Explorer";
import { HubPanel } from "./components/HubPanel";
import { CommandPalette } from "./components/CommandPalette";
import { Toasts } from "./components/Toasts";
import { StartupClarification } from "./components/StartupClarification";
import { WebView, useWebStats } from "./views/web/WebView";
import { Inspector } from "./views/web/Inspector";
import { TreeView, TreeDock } from "./views/tree/TreeView";
import { ChatSide, ChatView } from "./views/chat/ChatView";
import { ConnectorsView } from "./views/connectors/ConnectorsView";
import { AccessDock, AccessView } from "./views/access/AccessView";

const ORDER: View[] = ["web", "tree", "chat", "connectors", "access"];
const WITH_EXPLORER = new Set<View>(["web", "tree", "chat"]);

export function App() {
  const booted = useStore((s) => s.booted);
  const boot = useStore((s) => s.boot);
  const view = useStore((s) => s.view);
  const mode = useStore((s) => s.mode);
  const offline = useStore((s) => s.offline);
  const loadError = useStore((s) => s.loadError);
  const loading = useStore((s) => s.loading);
  const reloadGraph = useStore((s) => s.reloadGraph);
  const stats = useWebStats();
  const [needs, setNeeds] = useState(0);

  useEffect(() => {
    void boot();
  }, [boot]);

  // Connectors needing attention, for the tab count.
  useEffect(() => {
    if (!booted) return;
    let active = true;
    const load = async () => {
      try {
        const { workers, connectors } = await services.hub.connectorOverview();
        if (!active) return;
        const managed = new Set(workers.map(worker => worker.connector));
        const legacy = connectors.filter(source => !managed.has(source.connector) && source.status !== "connected");
        const attention = workers.filter(worker =>
          !worker.worker_authorized || worker.activity === "expired" ||
          (worker.continuous && !worker.online) ||
          (worker.last_run && worker.last_run.status !== "connected"),
        );
        setNeeds(legacy.length + attention.length);
      } catch {
        if (active) setNeeds(0);
      }
    };
    void load();
    const timer = setInterval(load, 60000);
    return () => { active = false; clearInterval(timer); };
  }, [booted, mode, view]);

  useEffect(() => {
    if (mode !== "live") return;
    const t = setInterval(() => void useStore.getState().refreshConnection(), 30000);
    return () => clearInterval(t);
  }, [mode]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const mod = e.metaKey || e.ctrlKey;
      if (mod && e.key.toLowerCase() === "k") {
        e.preventDefault();
        useStore.getState().setPalette(!useStore.getState().paletteOpen);
      } else if (mod && /^[1-5]$/.test(e.key)) {
        e.preventDefault();
        useStore.getState().setView(ORDER[Number(e.key) - 1]);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const dock = view === "web" ? <Inspector /> : view === "tree" ? <TreeDock /> : view === "chat" ? <ChatSide /> : view === "access" ? <AccessDock /> : null;

  return (
    <div className="app">
      <TopBar attention={{ connectors: needs }} />
      {mode === "live" && offline && (
        <div className="notice" role="status">
          <span>The hub isn't reachable. You're seeing the last synced graph from this device's encrypted cache; edits need the hub.</span>
          <button className="btn small" onClick={() => reloadGraph()}>Retry</button>
        </div>
      )}
      <div className="workspace" data-view={view} data-rail={WITH_EXPLORER.has(view) || undefined} data-dock={!!dock || undefined}>
        {!booted ? (
          <div className="loading">Opening your graph</div>
        ) : loadError && !loading ? (
          <div className="loading">
            <p>Couldn't load the graph: {loadError}</p>
            <button className="btn" onClick={() => reloadGraph()}>Try again</button>
          </div>
        ) : (
          <>
            {WITH_EXPLORER.has(view) && <Explorer />}
            <main className="main">
              {/* The web stays mounted so its layout and camera survive tab switches. */}
              <div className="pane" hidden={view !== "web"}>
                <WebView />
              </div>
              {view === "tree" && <div className="pane scroll"><TreeView /></div>}
              {view === "chat" && <div className="pane"><ChatView /></div>}
              {view === "connectors" && <div className="pane scroll"><ConnectorsView /></div>}
              {view === "access" && <div className="pane scroll"><AccessView /></div>}
            </main>
            {dock}
          </>
        )}
        <HubPanel />
      </div>
      <StatusBar fps={stats.fps} settling={stats.settling} />
      <CommandPalette />
      <Toasts />
      <StartupClarification />
    </div>
  );
}
