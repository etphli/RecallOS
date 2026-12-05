import { useEffect, useMemo, useRef, useState } from "react";
import { create } from "zustand";
import { GraphScene } from "./GraphScene";
import { useStore } from "../../state/store";

declare global {
  interface Window {
    __recallos?: { scene: GraphScene | null };
  }
}

/** Frame rate and layout state for the status bar. */
export const useWebStats = create<{ fps: number; settling: boolean; visibleNodes: number; visibleLinks: number }>(() => ({
  fps: 0, settling: true, visibleNodes: 0, visibleLinks: 0,
}));

export function WebView({ onInspect }: { onInspect: () => void }) {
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
  const [hover, setHover] = useState<string | null>(null);

  const visible = useMemo(() => {
    const ns = [...nodes.values()].filter((n) => !hidden.has(n.domain_id));
    const ids = new Set(ns.map((n) => n.id));
    const es = [...edges.values()].filter((e) => ids.has(e.from_node_id) && ids.has(e.to_node_id));
    return { ns, es };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [graphVersion, hidden]);

  useEffect(() => {
    const scene = new GraphScene(stageRef.current!, {
      onHover: setHover,
      onSelect: (id) => {
        useStore.getState().select(id);
        if (id) onInspect();
      },
      onOpen: (id) => {
        useStore.getState().select(id, { focus: true });
        onInspect();
      },
      onStats: (s) => useWebStats.setState(s),
    });
    sceneRef.current = scene;
    window.__recallos = { scene };
    return () => {
      scene.dispose();
      sceneRef.current = null;
      if (window.__recallos) window.__recallos.scene = null;
    };
  }, [onInspect]);

  useEffect(() => {
    sceneRef.current?.setData(visible.ns, visible.es, domains);
    useWebStats.setState({ visibleNodes: visible.ns.length, visibleLinks: visible.es.length });
  }, [visible, domains]);

  useEffect(() => {
    sceneRef.current?.setSelected(selectedId);
  }, [selectedId, visible]);

  useEffect(() => {
    if (focusTick && selectedId) {
      const t = setTimeout(() => sceneRef.current?.focus(selectedId), 30);
      return () => clearTimeout(t);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [focusTick]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const { view, hubPanelOpen, paletteOpen } = useStore.getState();
      if (view !== "web" || hubPanelOpen || paletteOpen || (e.target as HTMLElement).closest("input, textarea, select")) return;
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
      {visible.ns.length === 0 && (
        <div className="web-empty">
          <p>{nodes.size ? "Every domain is hidden." : "Nothing in your graph yet."}</p>
          <p className="muted">{nodes.size ? "Use the eye next to a domain in the explorer to show it again." : "Set up a source in Connectors to start filling the web."}</p>
        </div>
      )}
      <div className="web-tools">
        <button className="tool" onClick={() => sceneRef.current?.fit()} title="Frame everything (F)">Fit</button>
      </div>
      {hoverNode && <div className="web-hover">{hoverNode.title}</div>}
    </div>
  );
}
