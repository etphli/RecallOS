import { useStore } from "../state/store";
import { count } from "../lib/format";

/** Bottom bar: counts, layout state and what kind of data you're looking at. */
export function StatusBar({ fps, settling }: { fps: number; settling: boolean }) {
  const mode = useStore((s) => s.mode);
  const nodes = useStore((s) => s.nodes.size);
  const edges = useStore((s) => s.edges.size);
  const hidden = useStore((s) => s.hiddenDomains.size);
  const me = useStore((s) => s.me);
  const offline = useStore((s) => s.offline);
  const view = useStore((s) => s.view);
  const setHubPanel = useStore((s) => s.setHubPanel);
  return (
    <footer className="statusbar">
      {mode === "demo" ? (
        <button className="status-demo" onClick={() => setHubPanel(true)}>
          Sample data for a fictional student. Edits stay in this window. Connect your hub
        </button>
      ) : (
        <span>{offline ? "Showing cached data" : `Signed in as ${me?.name ?? "…"}`}</span>
      )}
      <span className="spacer" />
      <span className="web-stats">
        <span>{count(nodes, "node")}</span>
        <span>{count(edges, "link")}</span>
        {hidden > 0 && <span>{hidden} hidden</span>}
        {view === "web" && <span data-testid="fps">{fps} fps</span>}
        {view === "web" && settling && <span>arranging</span>}
      </span>
    </footer>
  );
}
