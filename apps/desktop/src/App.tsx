import { useEffect, useState } from "react";
import { services, useStore, type View } from "./state/store";
import { TopBar } from "./components/TopBar";
import { HubPanel } from "./components/HubPanel";
import { CommandPalette } from "./components/CommandPalette";
import { Toasts } from "./components/Toasts";
import { WebView } from "./views/web/WebView";
import { TreeView } from "./views/tree/TreeView";
import { ChatView } from "./views/chat/ChatView";
import { ConnectorsView } from "./views/connectors/ConnectorsView";
import { AccessView } from "./views/access/AccessView";

const ORDER: View[] = ["web", "tree", "chat", "connectors", "access"];

export function App() {
  const booted = useStore((s) => s.booted);
  const boot = useStore((s) => s.boot);
  const view = useStore((s) => s.view);
  const mode = useStore((s) => s.mode);
  const offline = useStore((s) => s.offline);
  const loadError = useStore((s) => s.loadError);
  const loading = useStore((s) => s.loading);
  const reloadGraph = useStore((s) => s.reloadGraph);
  const setHubPanel = useStore((s) => s.setHubPanel);
  const [needs, setNeeds] = useState(0);

  useEffect(() => {
    void boot();
  }, [boot]);

  // Connectors needing attention, for the nav badge.
  useEffect(() => {
    if (!booted) return;
    const load = () => services.hub.connectors().then((c) => setNeeds(c.filter((x) => x.status !== "connected").length), () => {});
    void load();
    const t = setInterval(load, 60000);
    return () => clearInterval(t);
  }, [booted, mode]);

  // Poll the native connection indicator while live.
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

  return (
    <div className="app">
      <TopBar attention={{ connectors: needs }} />
      <div>
        {mode === "demo" && booted && (
          <div className="demo-banner" role="note">
            <span>
              <strong>Demo workspace.</strong> Everything here is sample data for a fictional Year 12 student. Edits stay in this window.
            </span>
            <button className="btn small" onClick={() => setHubPanel(true)}>Connect your hub</button>
          </div>
        )}
        {mode === "live" && offline && (
          <div className="demo-banner offline-banner" role="status">
            <span><strong>Offline.</strong> Showing your last synced graph from this device's encrypted cache. Edits need the hub.</span>
            <button className="btn small" onClick={() => reloadGraph()}>Retry</button>
          </div>
        )}
      </div>
      <main className="main">
        {!booted ? (
          <div className="loading">Opening your graph…</div>
        ) : loadError && !loading ? (
          <div className="loading">
            <div style={{ textAlign: "center" }}>
              <p>Couldn't load the graph: {loadError}</p>
              <button className="btn" onClick={() => reloadGraph()}>Try again</button>
            </div>
          </div>
        ) : (
          <>
            <div className="view" style={{ overflow: "hidden", visibility: view === "web" ? "visible" : "hidden" }} aria-hidden={view !== "web"}>
              <WebView />
            </div>
            {view === "tree" && <div className="view" style={{ overflow: "hidden" }}><TreeView /></div>}
            {view === "chat" && <div className="view" style={{ overflow: "hidden" }}><ChatView /></div>}
            {view === "connectors" && <ConnectorsView />}
            {view === "access" && <AccessView />}
          </>
        )}
        <HubPanel />
      </main>
      <CommandPalette />
      <Toasts />
    </div>
  );
}
