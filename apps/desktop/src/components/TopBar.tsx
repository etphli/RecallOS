import mark from "../assets/recallos-mark.svg";
import { useStore, type View } from "../state/store";

const TABS: { id: View; label: string }[] = [
  { id: "web", label: "Web" },
  { id: "tree", label: "Tree" },
  { id: "chat", label: "Chat" },
  { id: "connectors", label: "Connectors" },
  { id: "access", label: "AI & Access" },
];

const STATUS_TEXT: Record<string, string> = { demo: "Sample workspace", online: "Hub online", offline: "Offline, cached", disconnected: "Hub disconnected" };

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
    <header className="titlebar">
      <div className="brand">
        <img src={mark} alt="" width={18} height={18} />
        <span>RecallOS</span>
      </div>
      <nav className="tabs" aria-label="Views">
        {TABS.map((t, i) => (
          <button key={t.id} aria-current={view === t.id ? "page" : undefined} onClick={() => setView(t.id)} title={`${t.label}  ${mac ? "⌘" : "Ctrl+"}${i + 1}`}>
            {t.label}
            {t.id === "chat" && streaming && view !== "chat" && <span className="tab-live" aria-label="Chat is working" />}
            {t.id === "connectors" && attention.connectors > 0 && <span className="tab-count" aria-label={`${attention.connectors} need attention`}>{attention.connectors}</span>}
          </button>
        ))}
      </nav>
      <div className="spacer" />
      <button className="search-trigger" onClick={() => setPalette(true)} aria-label="Search" title={`Search  ${mac ? "⌘K" : "Ctrl K"}`}>
        <svg width="13" height="13" viewBox="0 0 16 16" aria-hidden="true"><circle cx="7" cy="7" r="4.5" fill="none" stroke="currentColor" strokeWidth="1.4" /><path d="m10.5 10.5 3 3" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" /></svg>
        <span>Search</span>
        <kbd>{mac ? "⌘K" : "Ctrl K"}</kbd>
      </button>
      <button className="conn" title="Hub and AI settings" data-status={status} onClick={() => setHubPanel(!hubOpen)} aria-expanded={hubOpen}>
        <span className="conn-dot" />
        {STATUS_TEXT[status] ?? status} · Settings
      </button>
    </header>
  );
}
