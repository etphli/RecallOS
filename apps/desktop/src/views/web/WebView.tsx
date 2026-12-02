import { useEffect, useMemo, useRef, useState } from "react";
import { GraphScene } from "./GraphScene";
import { domainColor, useStore } from "../../state/store";
import { Inspector } from "./Inspector";

declare global {
  interface Window {
    __recallos?: { scene: GraphScene | null };
  }
}

export function WebView() {
  const stageRef = useRef<HTMLDivElement>(null);
  const sceneRef = useRef<GraphScene | null>(null);
  const nodes = useStore((s) => s.nodes);
  const edges = useStore((s) => s.edges);
  const domains = useStore((s) => s.domains);
  const graphVersion = useStore((s) => s.graphVersion);
  const hidden = useStore((s) => s.hiddenDomains);
  const selectedId = useStore((s) => s.selectedId);
  const focusTick = useStore((s) => s.focusTick);
  const select = useStore((s) => s.select);
  const toggleDomain = useStore((s) => s.toggleDomain);
  const [stats, setStats] = useState({ fps: 0, settling: true });
  const [hover, setHover] = useState<string | null>(null);

  const visible = useMemo(() => {
    const ns = [...nodes.values()].filter((n) => !hidden.has(n.domain_id));
    const ids = new Set(ns.map((n) => n.id));
    const es = [...edges.values()].filter((e) => ids.has(e.from_node_id) && ids.has(e.to_node_id));
    return { ns, es };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [graphVersion, hidden]);

  const counts = useMemo(() => {
    const c = new Map<string, number>();
    for (const n of nodes.values()) c.set(n.domain_id, (c.get(n.domain_id) ?? 0) + 1);
    return c;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [graphVersion]);

  useEffect(() => {
    const scene = new GraphScene(stageRef.current!, {
      onHover: setHover,
      onSelect: (id) => useStore.getState().select(id),
      onOpen: (id) => useStore.getState().select(id, { focus: true }),
      onStats: setStats,
    });
    sceneRef.current = scene;
    window.__recallos = { scene };
    return () => {
      scene.dispose();
      sceneRef.current = null;
      if (window.__recallos) window.__recallos.scene = null;
    };
  }, []);

  useEffect(() => {
    sceneRef.current?.setData(visible.ns, visible.es, domains);
  }, [visible, domains]);

  useEffect(() => {
    sceneRef.current?.setSelected(selectedId);
  }, [selectedId, visible]);

  useEffect(() => {
    if (focusTick && selectedId) {
      // Give the scene a frame to place a freshly-added node.
      const t = setTimeout(() => sceneRef.current?.focus(selectedId), 30);
      return () => clearTimeout(t);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [focusTick]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.target as HTMLElement).closest("input, textarea, select")) return;
      if (e.key === "Escape") select(null);
      if (e.key === "f" && !e.metaKey && !e.ctrlKey) sceneRef.current?.fit();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [select]);

  const hoverNode = hover ? nodes.get(hover) : null;

  return (
    <div className="web">
      <div className="web-stage" ref={stageRef} />
      <aside className="filters" aria-label="Domains">
        <h3>Domains</h3>
        {domains.map((d) => (
          <button key={d.id} className="filter-row" aria-pressed={!hidden.has(d.id)} onClick={() => toggleDomain(d.id)} style={{ "--c": domainColor(domains, d.id) } as React.CSSProperties}>
            <span className="dot" />
            {d.display_name}
            <span className="count">{(counts.get(d.id) ?? 0).toLocaleString()}</span>
          </button>
        ))}
      </aside>
      {visible.ns.length === 0 && (
        <div className="web-empty">
          <div>
            <p>No nodes to show.</p>
            <p className="muted">{nodes.size ? "Every domain is hidden. Turn one back on." : "Connect a source in Connectors to start filling your web."}</p>
          </div>
        </div>
      )}
      <div className="web-stats" aria-live="off">
        <span>{visible.ns.length.toLocaleString()} nodes</span>
        <span>{visible.es.length.toLocaleString()} links</span>
        <span data-testid="fps">{stats.fps} fps</span>
        {stats.settling && <span>arranging…</span>}
      </div>
      {!selectedId && (
        <div className="web-hint">{hoverNode ? hoverNode.title : "Drag to orbit, scroll to zoom, click a node to inspect. F refits."}</div>
      )}
      {selectedId && <Inspector id={selectedId} />}
    </div>
  );
}
