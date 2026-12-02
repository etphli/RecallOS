import mark from "../assets/recallos-mark.svg";
import { useStore, type View } from "../state/store";

const TABS: { id: View; label: string }[] = [
  { id: "web", label: "Web" },
  { id: "tree", label: "Tree" },
  { id: "chat", label: "Chat" },
  { id: "connectors", label: "Connectors" },
  { id: "access", label: "AI & Access" },
];

const STATUS_TEXT: Record<string, string> = { demo: "Demo workspace", online: "Hub online", offline: "Cached offline", disconnected: "Hub disconnected" };

export function TopBar({ attention }: { attention: { connectors: number } }) {
  const view = useStore((s) => s.view);
  const setView = useStore((s) => s.setView);
  const conn = useStore((s) => s.conn);
  const offline = useStore((s) => s.offline);
  const streaming = useStore((s) => s.turns.some((t) => t.role === "assistant" && t.status === "streaming"));
  const setPalette = useStore((s) => s.setPalette);
  const setHubPanel = useStore((s) => s.setHubPanel);
  const hubOpen = useStore((s) => s.hubPanelOpen);
  const status = conn.status === "online" && offline ? "offline" : conn.status;
  const mac = typeof navigator !== "undefined" && /Mac/.test(navigator.platform);

  return (
    <header className="topbar">
      <div className="brand">
        <img src={mark} alt="" />
        <span>RecallOS</span>
      </div>
      <nav className="nav" aria-label="Views">
        {TABS.map((t, i) => (
          <button key={t.id} aria-current={view === t.id ? "page" : undefined} onClick={() => setView(t.id)} title={`${t.label} (${mac ? "⌘" : "Ctrl+"}${i + 1})`}>
            {t.label}
            {t.id === "chat" && streaming && view !== "chat" && <span className="live-dot" aria-label="Chat is working" />}
            {t.id === "connectors" && attention.connectors > 0 && <span className="badge" aria-label={`${attention.connectors} need attention`}>{attention.connectors}</span>}
          </button>
        ))}
      </nav>
      <div className="spacer" />
      <button className="search-trigger" onClick={() => setPalette(true)}>
        <span>Search your graph</span>
        <span className="kbd">{mac ? "⌘K" : "Ctrl K"}</span>
      </button>
      <button className="conn" data-status={status} onClick={() => setHubPanel(!hubOpen)} aria-expanded={hubOpen}>
        <span className="dot" />
        {STATUS_TEXT[status] ?? status}
      </button>
    </header>
  );
}
