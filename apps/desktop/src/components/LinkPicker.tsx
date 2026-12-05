import { useEffect, useId, useMemo, useRef, useState } from "react";
import { HubClient } from "../api/hub";
import { HubError } from "../api/transport";
import type { GraphNode, Neighborhood, Operation, SearchResult } from "../api/types";
import { kindLabel } from "../lib/format";
import { linkSearchQuery, linkSourceSearchQuery, suggestLinks, unavailableLinkTargets } from "../lib/linkSuggestions";
import { services, useStore } from "../state/store";
import { DomainChip } from "./NodeParts";

function linkScope(state: ReturnType<typeof useStore.getState>) {
  return state.me?.allowed_domains.filter((domain) => !state.hiddenDomains.has(domain)) ?? [];
}

export function AddLinkButton({ node }: { node: GraphNode }) {
  const editable = useStore((s) => !s.offline && !!s.me && s.me.write_policy !== "none"
    && s.me.allowed_domains.includes(node.domain_id) && !s.hiddenDomains.has(node.domain_id));
  return editable && !node.archived ? <LinkTrigger node={node} /> : null;
}

function LinkTrigger({ node }: { node: GraphNode }) {
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);

  return <>
    <button ref={trigger} className="btn small" onClick={() => setOpen(true)} aria-haspopup="dialog">Add link</button>
    {open && <LinkPicker node={node} close={() => { setOpen(false); trigger.current?.focus(); }} />}
  </>;
}

type Match = { node: GraphNode; reason?: string };

function LinkPicker({ node, close }: { node: GraphNode; close: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const relationship = useRef<HTMLSelectElement>(null);
  const titleId = useId();
  const nodes = useStore((s) => s.nodes);
  const edges = useStore((s) => s.edges);
  const domains = useStore((s) => s.domains);
  const scopeKey = useStore((s) => JSON.stringify(linkScope(s)));
  const me = useStore((s) => s.me);
  const epoch = useStore((s) => s.workspaceVersion);
  const graphVersion = useStore((s) => s.graphVersion);
  const neighborhoodVersion = useStore((s) => s.neighborhoodVersion);
  const evidenceVersion = `${scopeKey}:${graphVersion}:${neighborhoodVersion}`;
  const hub = services.hub;
  const [input, setInput] = useState("");
  const [chosen, setChosen] = useState<string | null>(null);
  const [batch, setBatch] = useState<{ ids: string[]; selection: Map<string, "suggested" | "manual"> } | null>(null);
  const [relation, setRelation] = useState("RELATED_TO");
  const [reverse, setReverse] = useState(false);
  const [saving, setSaving] = useState(false);
  const [saveFailed, setSaveFailed] = useState(false);
  const savingRef = useRef(false);
  const [hood, setHood] = useState<{ version: string; data?: Neighborhood }>();
  const [indexed, setIndexed] = useState<{ version: string; results: SearchResult[] }>();
  const loadHood = hood?.version !== evidenceVersion;
  const neighborhood = loadHood ? undefined : hood?.data;
  const scope = useMemo(() => new Set<string>(linkScope(useStore.getState())), [scopeKey]);
  const query = input.trim();
  const evidenceQuery = linkSearchQuery(node);
  const sourceQuery = linkSourceSearchQuery(neighborhood?.sources ?? [], scope);
  const indexedResults = indexed?.version === evidenceVersion ? indexed.results : undefined;
  const loadingSuggestions = loadHood || (!!(evidenceQuery || sourceQuery) && !indexedResults);
  const [response, setResponse] = useState<{ query: string; scopeKey: string; version: number; results: GraphNode[] | null }>();

  useEffect(() => {
    const modal = dialog.current;
    modal?.showModal();
    search.current?.focus();
    return () => modal?.close();
  }, []);

  useEffect(() => {
    let active = true;
    const reader = new HubClient(hub.transport);
    const finish = (data?: Neighborhood) => {
      if (!active || hub !== services.hub || useStore.getState().workspaceVersion !== epoch) return;
      setHood({ version: evidenceVersion, data });
    };
    void reader.node(node.id, 2).then((data) => finish(reader.offline ? undefined : data), () => finish());
    return () => { active = false; };
  }, [hub, epoch, evidenceVersion, node.id]);

  useEffect(() => {
    if (loadHood || !scope.size) return;
    const queries = [...new Set([evidenceQuery, sourceQuery].filter(Boolean))];
    let active = true;
    const finish = (results: SearchResult[]) => {
      if (!active || hub !== services.hub || useStore.getState().workspaceVersion !== epoch) return;
      setIndexed({ version: evidenceVersion, results });
    };
    void Promise.all(queries.map(async (query) => {
      const searchReader = new HubClient(hub.transport);
      try {
        const results = await searchReader.search(query, { domains: [...scope], limit: 30 });
        return searchReader.offline ? [] : results;
      } catch { return []; }
    })).then((results) => finish([...new Map(results.flat().map((result) => [result.node.id, result])).values()]));
    return () => { active = false; };
  }, [hub, epoch, evidenceQuery, sourceQuery, scope, evidenceVersion, loadHood]);

  useEffect(() => {
    if (!query || !scope.size) return;
    let active = true;
    const timer = window.setTimeout(async () => {
      const reader = new HubClient(hub.transport);
      const current = () => active && hub === services.hub && useStore.getState().workspaceVersion === epoch;
      try {
        const results = await reader.search(query, { domains: [...scope], limit: 60 });
        if (!current()) return;
        setResponse({ query, scopeKey, version: graphVersion, results: reader.offline ? null : results.map((result) => result.node) });
      } catch (error) {
        if (!current()) return;
        setResponse({ query, scopeKey, version: graphVersion, results: null });
        if (error instanceof HubError && (error.status === 401 || error.status === 403 || error.code === "offline")) {
          void useStore.getState().reloadGraph(true);
        }
      }
    }, 150);
    return () => { active = false; window.clearTimeout(timer); };
  }, [hub, epoch, query, scope, scopeKey, graphVersion]);

  const visibleEdges = useMemo(() => [...edges.values(), ...(neighborhood?.edges ?? [])], [edges, neighborhood]);
  const excluded = useMemo(() => unavailableLinkTargets(node.id, visibleEdges), [node.id, visibleEdges]);
  const suggestions = useMemo(() => suggestLinks({ node, nodes, edges: visibleEdges, neighborhood, indexed: indexedResults, scope, excluded }),
    [node, nodes, visibleEdges, neighborhood, indexedResults, scope, excluded]);
  const batchChoices = suggestions.filter((match) => match.node.domain_id === node.domain_id);
  const reviewed = batchChoices.filter((match) => batch?.ids.includes(match.node.id));
  const checked = reviewed.filter((match) => {
    const selected = batch?.selection.get(match.node.id);
    return selected === "manual" || (selected === "suggested" && match.batchEligible);
  });
  const result = response?.query === query && response.scopeKey === scopeKey && response.version === graphVersion ? response.results : undefined;
  const matches: Match[] = query
    ? (result ?? []).filter((candidate) => !candidate.archived && scope.has(candidate.domain_id) && !excluded.has(candidate.id))
        .slice(0, 24).map((candidate) => ({ node: candidate }))
    : suggestions;
  const candidate = matches.find((match) => match.node.id === chosen)?.node;
  const target = candidate && (nodes.get(candidate.id) ?? candidate);
  const ready = target && !target.archived && scope.has(target.domain_id) && !excluded.has(target.id);
  useEffect(() => {
    if (chosen) relationship.current?.focus();
  }, [chosen]);
  let status = "";
  if (query && result === undefined) status = "Searching…";
  else if (query && result === null) status = "Couldn’t search the hub. Try again.";
  else if (query && !matches.length) status = "No unlinked nodes match this search.";
  else if (!matches.length) status = loadingSuggestions ? "Looking for connections…" : "No suggestions yet. Search for a node to link.";

  function dismiss() {
    dialog.current?.close();
    close();
  }

  async function save(targets: GraphNode[]) {
    if (!targets.length || savingRef.current) return;
    const state = useStore.getState();
    const currentSource = state.nodes.get(node.id);
    if (state.workspaceVersion !== epoch || services.hub !== hub || state.offline || state.loading || state.selectedId !== node.id
      || state.graphVersion !== graphVersion || JSON.stringify(linkScope(state)) !== scopeKey
      || (batch !== null && (loadingSuggestions || state.neighborhoodVersion !== neighborhoodVersion))
      || !state.me || state.me.write_policy === "none" || !currentSource || currentSource.archived || !scope.has(currentSource.domain_id)) {
      setSaveFailed(true);
      return;
    }
    if (targets.some((target) => {
      const currentTarget = state.nodes.get(target.id) ?? target;
      return currentTarget.archived || excluded.has(target.id) || !scope.has(currentTarget.domain_id)
        || (batch !== null && currentSource.domain_id !== currentTarget.domain_id);
    })) {
      setSaveFailed(true);
      return;
    }
    savingRef.current = true;
    setSaving(true);
    setSaveFailed(false);
    try {
      const ops = targets.map<Operation>((target) => {
        const [from, to] = !batch && reverse ? [target, node] : [node, target];
        return { op: "link_nodes", from_node_id: from.id, to_node_id: to.id, relation: batch ? "RELATED_TO" : relation };
      });
      if (await state.manualEdit(ops, ops.length === 1 ? "Link added" : `${ops.length} links added`, targets)) dismiss();
      else setSaveFailed(true);
    } finally {
      savingRef.current = false;
      setSaving(false);
    }
  }

  return <dialog className="link-picker" ref={dialog} aria-labelledby={titleId}
    onCancel={(event) => { event.preventDefault(); if (!saving) dismiss(); }}
    onKeyDown={(event) => {
      event.stopPropagation();
      if (event.key !== "Escape" || event.nativeEvent.isComposing) return;
      event.preventDefault();
      if (!saving) dismiss();
    }}>
    <header className="link-picker-head">
      <div><h2 id={titleId}>Add link</h2><p><strong>{node.title}</strong> · <DomainChip domains={domains} id={node.domain_id} /></p></div>
      <button type="button" className="btn small" disabled={saving} onClick={dismiss}>Cancel</button>
    </header>
    {batch ? <>
      <div className="link-picker-options link-picker-batch">
        <h3>Review suggested links</h3>
        <p className="muted">Choose the nodes to link as Related to. Undo removes the whole group.</p>
        {loadingSuggestions && <p role="status">Checking updated sources…</p>}
        {!loadingSuggestions && !reviewed.length && <p role="status">These suggestions changed. Go back to review the current matches.</p>}
        {reviewed.map(({ node: match, reason }, index) => <label className="link-picker-batch-choice" key={match.id}>
          <input type="checkbox" autoFocus={index === 0} disabled={saving || loadingSuggestions} checked={checked.some(({ node }) => node.id === match.id)}
            onChange={(event) => {
              const selection = new Map(batch.selection);
              if (event.target.checked) selection.set(match.id, "manual");
              else selection.delete(match.id);
              setBatch({ ...batch, selection });
            }} />
          <span><strong>{match.title}</strong><small>{reason}</small></span>
        </label>)}
      </div>
      <div className="link-picker-review">
        <div className="link-picker-settings">
          <button type="button" className="btn small" disabled={saving} onClick={() => {
            setBatch(null);
            setSaveFailed(false);
            requestAnimationFrame(() => search.current?.focus());
          }}>Back</button>
          <button type="button" className="btn primary" disabled={saving || loadingSuggestions || !checked.length} onClick={() => void save(checked.map((match) => match.node))}>
            {saving ? "Saving…" : `${me?.write_policy === "propose_only" ? "Propose" : "Create"} ${checked.length} ${checked.length === 1 ? "link" : "links"}`}
          </button>
        </div>
      </div>
    </> : <>
      <input ref={search} className="field" type="search" aria-label="Search nodes to link" placeholder="Search nodes and sources" maxLength={500}
        disabled={saving} value={input} onChange={(event) => { setInput(event.target.value); setChosen(null); setSaveFailed(false); }}
        onKeyDown={(event) => {
          if (event.nativeEvent.isComposing || (event.key !== "ArrowDown" && event.key !== "Enter")) return;
          event.preventDefault();
          list.current?.querySelector("button")?.focus();
        }} />
      <div className="link-picker-options" ref={list}>
        {status ? <p className="muted" role="status">{status}</p> : <>
          <div className="link-section-head">
            <h3>{query ? "Search results" : "Suggested connections"}</h3>
            {!query && batchChoices.length > 0 && <button type="button" className="btn small" disabled={saving || loadingSuggestions} onClick={() => {
              setChosen(null);
              setSaveFailed(false);
              setBatch({ ids: batchChoices.map((match) => match.node.id),
                selection: new Map(batchChoices.filter((match) => match.batchEligible).map((match) => [match.node.id, "suggested"])) });
            }}>Review suggested links ({batchChoices.length})</button>}
          </div>
          <ul>{matches.map(({ node: match, reason }) => <li key={match.id}>
            <button type="button" disabled={saving} aria-pressed={match.id === chosen} onClick={() => { setChosen(match.id); setSaveFailed(false); }}>
              <strong>{match.title}</strong>
              <span><DomainChip domains={domains} id={match.domain_id} /> · {kindLabel(match.kind)}</span>
              {reason && <span className="link-picker-reason">{reason}</span>}
            </button>
          </li>)}</ul>
        </>}
      </div>
      {target && ready && <div className="link-picker-review">
        <div className="link-picker-settings">
          <label>Relationship <select ref={relationship} className="field" disabled={saving} value={relation} onChange={(event) => setRelation(event.target.value)}>
            <option value="RELATED_TO">Related to</option><option value="BELONGS_TO">Belongs to</option><option value="MENTIONS">Mentions</option>
          </select></label>
          <button type="button" className="btn small" disabled={saving} onClick={() => setReverse(!reverse)}>Reverse direction</button>
        </div>
        <p aria-live="polite">{reverse ? target.title : node.title} <strong>{relation.toLowerCase().replaceAll("_", " ")}</strong> {reverse ? node.title : target.title}</p>
        {node.domain_id !== target.domain_id && <p className="muted">This connects two domains. Clients need access to both to see the link.</p>}
        <button type="button" className="btn primary" disabled={saving} onClick={() => void save([target])}>
          {saving ? "Saving…" : me?.write_policy === "propose_only" ? "Propose link" : "Create link"}
        </button>
      </div>}
    </>}
    {saveFailed && <p className="form-error link-picker-error" role="alert">Couldn’t save the links. Refresh the graph if the connection changed.</p>}
  </dialog>;
}
