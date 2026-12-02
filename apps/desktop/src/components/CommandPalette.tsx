import { useEffect, useMemo, useRef, useState } from "react";
import type { SearchResult } from "../api/types";
import { kindLabel } from "../lib/format";
import { matchingExcerpt, searchWords } from "../lib/search";
import { domainColor, services, useStore, type View } from "../state/store";
import { connectorName } from "./NodeParts";

type ViewItem = { type: "view"; view: View; title: string };
type Item = ViewItem | { type: "node"; result: SearchResult };

const VIEWS: ViewItem[] = [
  { type: "view", view: "web", title: "Go to Web" },
  { type: "view", view: "tree", title: "Go to Tree" },
  { type: "view", view: "chat", title: "Go to Chat" },
  { type: "view", view: "connectors", title: "Go to Connectors" },
  { type: "view", view: "access", title: "Go to AI & Access" },
];

const optionId = (item: Item) => item.type === "view" ? `palette-view-${item.view}` : `palette-node-${item.result.node.id}`;

export function CommandPalette() {
  const open = useStore((s) => s.paletteOpen);
  return open ? <Palette /> : null;
}

function Palette() {
  const domains = useStore((s) => s.domains);
  const hidden = useStore((s) => s.hiddenDomains);
  const me = useStore((s) => s.me);
  const loading = useStore((s) => s.loading);
  const graphVersion = useStore((s) => s.graphVersion);
  const hub = useStore(() => services.hub);
  const [q, setQ] = useState("");
  const [activeId, setActiveId] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLUListElement>(null);
  const query = q.trim();
  const terms = useMemo(() => searchWords(query).slice(0, 32), [query]);
  const scope = useMemo(() => me?.allowed_domains.filter((id) => !hidden.has(id)) ?? [], [me, hidden]);
  const request = useMemo(() => query && scope.length && !loading ? { hub, query, scope, graphVersion } : null,
    [hub, query, scope, loading, graphVersion]);
  const [response, setResponse] = useState<{
    request: NonNullable<typeof request>;
    outcome: { kind: "success"; results: SearchResult[] } | { kind: "error" };
  } | null>(null);

  useEffect(() => {
    const previous = document.activeElement;
    inputRef.current?.focus();
    return () => {
      if (previous instanceof HTMLElement) previous.focus();
    };
  }, []);

  useEffect(() => {
    if (!request) return;
    let current = true;
    const timer = window.setTimeout(async () => {
      try {
        const results = await request.hub.search(request.query, { domains: request.scope, limit: 40 });
        if (current && request.hub === services.hub) setResponse({ request, outcome: { kind: "success", results } });
      } catch {
        if (current && request.hub === services.hub) setResponse({ request, outcome: { kind: "error" } });
      }
    }, 150);
    return () => {
      current = false;
      window.clearTimeout(timer);
    };
  }, [request]);

  const outcome = response?.request === request ? response.outcome : null;
  const pending = !!query && (loading || (!!request && !outcome));
  const items: Item[] = [
    ...(outcome?.kind === "success" ? outcome.results.map((result): Item => ({ type: "node", result })) : []),
    ...VIEWS.filter((item) => item.title.toLowerCase().includes(query.toLowerCase())),
  ];
  const active = Math.max(0, items.findIndex((item) => optionId(item) === activeId));
  const selected = items[active];
  const selectedId = selected && optionId(selected);
  useEffect(() => {
    if (selectedId) document.getElementById(selectedId)?.scrollIntoView({ block: "nearest" });
  }, [selectedId]);

  const close = () => useStore.getState().setPalette(false);
  const choose = (item: Item | undefined) => {
    if (!item) return;
    const state = useStore.getState();
    if (item.type === "view") {
      close();
      state.setView(item.view);
      return;
    }
    const { node } = item.result;
    if (hub !== services.hub || state.graphVersion !== graphVersion || state.loading ||
        state.hiddenDomains.has(node.domain_id) || !state.me?.allowed_domains.includes(node.domain_id)) return;
    // Search spans the hub, including nodes outside the loaded graph's limit.
    if (!state.nodes.has(node.id)) {
      useStore.setState({ nodes: new Map(state.nodes).set(node.id, node), graphVersion: state.graphVersion + 1 });
    }
    close();
    state.select(node.id, { focus: true, view: state.view === "tree" ? "tree" : "web" });
  };

  return (
    <div className="scrim" onMouseDown={(e) => e.target === e.currentTarget && close()}>
      <div className="palette" role="dialog" aria-modal="true" aria-label="Search">
        <input
          ref={inputRef}
          value={q}
          placeholder="Search nodes and sources, or jump to a view"
          aria-label="Search"
          role="combobox"
          aria-autocomplete="list"
          aria-expanded="true"
          aria-controls="palette-list"
          aria-activedescendant={selectedId}
          onChange={(e) => {
            setQ(e.target.value);
            setActiveId(null);
            if (listRef.current) listRef.current.scrollTop = 0;
          }}
          onKeyDown={(e) => {
            if (e.nativeEvent.isComposing) return;
            if (e.key === "ArrowDown" || e.key === "ArrowUp") {
              e.preventDefault();
              if (!items.length) return;
              const next = Math.max(0, Math.min(items.length - 1, active + (e.key === "ArrowDown" ? 1 : -1)));
              setActiveId(optionId(items[next]));
            } else if (e.key === "Enter") {
              e.preventDefault();
              choose(selected);
            } else if (e.key === "Escape") close();
            else if (e.key === "Tab") e.preventDefault();
          }}
        />
        <ul id="palette-list" ref={listRef} role="listbox" aria-label="Search results" aria-busy={pending}>
          {items.map((item, i) => {
            const node = item.type === "node" ? item.result.node : null;
            const domain = node && domains.find((d) => d.id === node.domain_id);
            const excerpt = item.type === "node" ? sourceExcerpt(item.result, terms) : null;
            return (
              <li key={optionId(item)} role="presentation">
                <button id={optionId(item)} role="option" aria-selected={i === active} tabIndex={-1}
                  onMouseEnter={() => setActiveId(optionId(item))} onMouseDown={(e) => e.preventDefault()} onClick={() => choose(item)}>
                  <span className="dot" style={node ? { backgroundColor: domainColor(domains, node.domain_id) } : undefined} />
                  <span className="palette-match">
                    <span className="palette-match-title">
                      <span className="title">{item.type === "view" ? item.title : item.result.node.title}</span>
                      {node && <span className="kind">{kindLabel(node.kind)} in {domain?.display_name ?? node.domain_id}</span>}
                    </span>
                    {excerpt && <span className="palette-excerpt"><span>{excerpt.label}</span> {excerpt.text}</span>}
                  </span>
                </button>
              </li>
            );
          })}
        </ul>
        {pending && <div className="empty" role="status">Searching…</div>}
        {outcome?.kind === "error" && <div className="empty" role="status">Couldn’t search this workspace.</div>}
        {!pending && outcome?.kind !== "error" && !items.length && (
          <div className="empty" role="status">{scope.length ? `Nothing matches “${query}”.` : "No visible domains to search."}</div>
        )}
        <footer>
          <span><span className="kbd">↑↓</span> move</span>
          <span><span className="kbd">Enter</span> open</span>
          <span><span className="kbd">Esc</span> close</span>
        </footer>
      </div>
    </div>
  );
}

function sourceExcerpt(result: SearchResult, terms: string[]) {
  for (const source of result.sources) {
    const text = matchingExcerpt(source.raw_text, terms);
    if (text) return { label: connectorName(source.connector), text };
  }
  return null;
}
