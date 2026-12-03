import { useEffect, useMemo, useRef, useState } from "react";
import { HubClient } from "../api/hub";
import { T3Search } from "./T3Search";
import { HubError, isTauri } from "../api/transport";
import type { GraphNode, SearchResult } from "../api/types";
import { kindLabel } from "../lib/format";
import { matchingExcerpt, searchCachedNodes, searchWords } from "../lib/search";
import { domainColor, services, useStore, type View } from "../state/store";
import { connectorName } from "./NodeParts";

type ViewItem = { type: "view"; view: View; title: string };
type Item = ViewItem | { type: "node"; node: GraphNode; sources: SearchResult["sources"] } | { type: "cached-node"; node: GraphNode };
const RESULT_LIMIT = 40;

const VIEWS: ViewItem[] = [
  { type: "view", view: "web", title: "Go to Web" },
  { type: "view", view: "tree", title: "Go to Tree" },
  { type: "view", view: "chat", title: "Go to Chat" },
  { type: "view", view: "connectors", title: "Go to Connectors" },
  { type: "view", view: "access", title: "Go to AI & Access" },
];

const optionId = (item: Item) => item.type === "view" ? `palette-view-${item.view}` : `palette-node-${item.node.id}`;

export function CommandPalette() {
  const open = useStore((s) => s.paletteOpen);
  return open ? <SearchDialog /> : null;
}

function SearchDialog() {
  const [local, setLocal] = useState(false);
  return local ? <T3Search back={() => setLocal(false)} /> : <Palette onLocal={() => setLocal(true)} />;
}

function Palette({ onLocal }: { onLocal: () => void }) {
  const domains = useStore((s) => s.domains);
  const hidden = useStore((s) => s.hiddenDomains);
  const me = useStore((s) => s.me);
  const nodes = useStore((s) => s.nodes);
  const loading = useStore((s) => s.loading);
  const offline = useStore((s) => s.offline);
  const offlineGraphAvailable = useStore((s) => s.offlineGraphAvailable);
  const graphVersion = useStore((s) => s.graphVersion);
  const hub = useStore(() => services.hub);
  const [q, setQ] = useState("");
  const [activeId, setActiveId] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLUListElement>(null);
  const query = q.trim();
  const terms = useMemo(() => [...new Set(searchWords(query))].slice(0, 32), [query]);
  const scope = useMemo(() => new Set(me?.allowed_domains.filter((id) => !hidden.has(id))), [me, hidden]);
  const cachedMatches = useMemo(() => offline && offlineGraphAvailable && !loading && scope.size
    ? searchCachedNodes(nodes.values(), scope, terms, RESULT_LIMIT) : [],
    [offline, offlineGraphAvailable, loading, scope, nodes, terms]);
  const request = useMemo(() => query && scope.size && !loading && !offline ? { hub, query, scope, graphVersion } : null,
    [hub, query, scope, loading, offline, graphVersion]);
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
      // Read the offline flag from this request alone. Cached hub results may contain source text.
      const reader = new HubClient(request.hub.transport);
      const stillCurrent = () => current && request.hub === services.hub;
      try {
        const results = await reader.search(request.query, { domains: [...request.scope], limit: RESULT_LIMIT });
        if (!stillCurrent()) return;
        if (!reader.offline) {
          setResponse({ request, outcome: { kind: "success", results } });
          return;
        }
        await useStore.getState().reloadGraph(true);
      } catch (error) {
        if (stillCurrent() && error instanceof HubError && (error.code === "offline" || error.status === 403)) {
          await useStore.getState().reloadGraph(true);
        }
      }
      if (stillCurrent()) setResponse({ request, outcome: { kind: "error" } });
    }, 150);
    return () => {
      current = false;
      window.clearTimeout(timer);
    };
  }, [request]);

  const outcome = response?.request === request ? response.outcome : null;
  const pending = !!query && (loading || (!!request && !outcome));
  const items: Item[] = [
    ...(outcome?.kind === "success" ? outcome.results
      .filter(({ node }) => !node.archived && scope.has(node.domain_id))
      .map(({ node, sources }): Item => ({ type: "node", node, sources })) : []),
    ...cachedMatches.map((node): Item => ({ type: "cached-node", node })),
    ...VIEWS.filter((item) => item.title.toLowerCase().includes(query.toLowerCase())),
  ];
  let status: string | undefined;
  if (pending) status = "Searching…";
  else if (outcome?.kind === "error") status = "Couldn’t search this workspace.";
  else if (query && offline && !offlineGraphAvailable) status = "Offline · No cached graph is available to search.";
  else if (query && offline && scope.size) {
    status = cachedMatches.length ? "Offline · Results from the cached graph" : `Offline · Nothing in the cached graph matches “${query}”.`;
  } else if (!items.length) {
    status = scope.size ? `Nothing matches “${query}”.` : "No visible domains to search.";
  }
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
    const { node } = item;
    if (hub !== services.hub || state.graphVersion !== graphVersion || state.loading || state.me !== me ||
        state.offline !== offline || state.hiddenDomains.has(node.domain_id) || !scope.has(node.domain_id)) return;
    if (item.type === "cached-node" && (!state.offlineGraphAvailable || state.nodes.get(node.id) !== node)) return;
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
            else if (e.key === "Tab" && !isTauri()) e.preventDefault();
          }}
        />
        <ul id="palette-list" ref={listRef} role="listbox" aria-label="Search results" aria-busy={pending}>
          {items.map((item, i) => {
            const node = item.type === "view" ? null : item.node;
            const domain = node && domains.find((d) => d.id === node.domain_id);
            const summary = item.type === "cached-node" ? matchingExcerpt(item.node.summary, terms) : null;
            const excerpt = item.type === "node" ? sourceExcerpt(item.sources, terms) :
              summary ? { label: "Summary", text: summary } : null;
            return (
              <li key={optionId(item)} role="presentation">
                <button id={optionId(item)} role="option" aria-selected={i === active} tabIndex={-1}
                  onMouseEnter={() => setActiveId(optionId(item))} onMouseDown={(e) => e.preventDefault()} onClick={() => choose(item)}>
                  <span className="dot" style={node ? { backgroundColor: domainColor(domains, node.domain_id) } : undefined} />
                  <span className="palette-match">
                    <span className="palette-match-title">
                      <span className="title">{item.type === "view" ? item.title : item.node.title}</span>
                      {node && <span className="kind">{kindLabel(node.kind)} in {domain?.display_name ?? node.domain_id}</span>}
                    </span>
                    {excerpt && <span className="palette-excerpt"><span>{excerpt.label}</span> {excerpt.text}</span>}
                  </span>
                </button>
              </li>
            );
          })}
        </ul>
        {status && <div className="empty" role="status">{status}</div>}
        <footer>
          {isTauri() && <button className="btn small" onClick={onLocal}>Search T3 Code</button>}
          <span><span className="kbd">↑↓</span> move</span>
          <span><span className="kbd">Enter</span> open</span>
          <span><span className="kbd">Esc</span> close</span>
        </footer>
      </div>
    </div>
  );
}

function sourceExcerpt(sources: SearchResult["sources"], terms: string[]) {
  for (const source of sources) {
    const text = matchingExcerpt(source.raw_text, terms);
    if (text) return { label: connectorName(source.connector), text };
  }
  return null;
}
