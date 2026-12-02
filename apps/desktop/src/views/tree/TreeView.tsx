import { useEffect, useMemo, useRef, useState } from "react";
import type { GraphNode } from "../../api/types";
import { useStore } from "../../state/store";
import { useNeighborhood } from "../../components/useNeighborhood";
import { LinkList, linkRows, NodeMeta, SourceCard } from "../../components/NodeParts";
import { ago, humanKey, kindLabel, propValue } from "../../lib/format";

const PAGE = 200;

export function TreeView() {
  const nodes = useStore((s) => s.nodes);
  const domains = useStore((s) => s.domains);
  const version = useStore((s) => s.graphVersion);
  const selectedId = useStore((s) => s.selectedId);
  const select = useStore((s) => s.select);
  const [filter, setFilter] = useState("");
  const [open, setOpen] = useState<Set<string>>(() => new Set(domains.map((d) => d.id)));
  const [shown, setShown] = useState<Record<string, number>>({});
  const selRef = useRef<HTMLButtonElement | null>(null);

  const groups = useMemo(() => {
    const q = filter.trim().toLowerCase();
    const byDomain = new Map<string, Map<string, GraphNode[]>>();
    for (const n of nodes.values()) {
      if (q && !n.title.toLowerCase().includes(q) && !n.kind.includes(q)) continue;
      const kinds = byDomain.get(n.domain_id) ?? new Map<string, GraphNode[]>();
      byDomain.set(n.domain_id, kinds);
      const list = kinds.get(n.kind) ?? [];
      kinds.set(n.kind, list);
      list.push(n);
    }
    for (const kinds of byDomain.values()) for (const list of kinds.values()) list.sort((a, b) => a.title.localeCompare(b.title));
    return byDomain;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [version, filter]);

  // Reveal the selected node's branch.
  useEffect(() => {
    const n = selectedId ? nodes.get(selectedId) : null;
    if (!n) return;
    setOpen((o) => (o.has(n.domain_id) && o.has(`${n.domain_id}/${n.kind}`) ? o : new Set([...o, n.domain_id, `${n.domain_id}/${n.kind}`])));
    const key = `${n.domain_id}/${n.kind}`;
    const list = groups.get(n.domain_id)?.get(n.kind) ?? [];
    const idx = list.findIndex((x) => x.id === n.id);
    if (idx >= (shown[key] ?? PAGE)) setShown((s) => ({ ...s, [key]: idx + 50 }));
    requestAnimationFrame(() => selRef.current?.scrollIntoView({ block: "nearest" }));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectedId]);

  const filtering = filter.trim().length > 0;
  const toggle = (k: string) => setOpen((o) => {
    const n = new Set(o);
    if (n.has(k)) n.delete(k);
    else n.add(k);
    return n;
  });

  return (
    <div className="tree-view">
      <div className="tree-pane">
        <div className="search">
          <input className="field" placeholder="Filter by title or kind" value={filter} onChange={(e) => setFilter(e.target.value)} aria-label="Filter tree" />
        </div>
        <div className="tree" role="tree" aria-label="Knowledge tree">
          <ul>
            {domains.map((d) => {
              const kinds = groups.get(d.id);
              const total = kinds ? [...kinds.values()].reduce((a, l) => a + l.length, 0) : 0;
              if (filtering && !total) return null;
              const dOpen = filtering || open.has(d.id);
              return (
                <li key={d.id} role="treeitem" aria-expanded={dOpen}>
                  <button className="tree-row domain-row" aria-expanded={dOpen} onClick={() => toggle(d.id)}>
                    <span className="caret">▶</span>
                    <span className="dot" style={{ "--c": d.color } as React.CSSProperties} />
                    <span className="label">{d.display_name}</span>
                    <span className="n">{total.toLocaleString()}</span>
                  </button>
                  {dOpen && kinds && (
                    <ul role="group">
                      {[...kinds.entries()].sort((a, b) => a[0].localeCompare(b[0])).map(([kind, list]) => {
                        const key = `${d.id}/${kind}`;
                        const kOpen = filtering || open.has(key);
                        const limit = shown[key] ?? PAGE;
                        return (
                          <li key={kind} role="treeitem" aria-expanded={kOpen}>
                            <button className="tree-row kind-row" aria-expanded={kOpen} onClick={() => toggle(key)}>
                              <span className="caret">▶</span>
                              <span className="label">{kindLabel(kind)}</span>
                              <span className="n">{list.length.toLocaleString()}</span>
                            </button>
                            {kOpen && (
                              <ul role="group">
                                {list.slice(0, limit).map((n) => (
                                  <li key={n.id} role="treeitem" aria-selected={n.id === selectedId}>
                                    <button ref={n.id === selectedId ? selRef : undefined} className="tree-row" aria-selected={n.id === selectedId} onClick={() => select(n.id)}>
                                      <span className="caret" />
                                      <span className="label">{n.title}</span>
                                    </button>
                                  </li>
                                ))}
                                {list.length > limit && (
                                  <li>
                                    <button className="tree-row" onClick={() => setShown((s) => ({ ...s, [key]: limit + PAGE }))}>
                                      <span className="caret" />
                                      <span className="label muted">Show {Math.min(PAGE, list.length - limit)} more</span>
                                    </button>
                                  </li>
                                )}
                              </ul>
                            )}
                          </li>
                        );
                      })}
                    </ul>
                  )}
                </li>
              );
            })}
          </ul>
        </div>
      </div>
      {selectedId && nodes.get(selectedId) ? <Document id={selectedId} /> : (
        <div className="doc-empty">
          <div>
            <p style={{ fontSize: 17, color: "var(--ink-2)" }}>Pick something from the tree.</p>
            <p>You can edit titles, summaries and properties here. Your edits lock those fields so sync won't overwrite them.</p>
          </div>
        </div>
      )}
      {selectedId && nodes.get(selectedId) ? <SidePane id={selectedId} /> : <div className="side-pane" />}
    </div>
  );
}

function Document({ id }: { id: string }) {
  const node = useStore((s) => s.nodes.get(id))!;
  const domains = useStore((s) => s.domains);
  const manualEdit = useStore((s) => s.manualEdit);
  const setView = useStore((s) => s.setView);
  const setDraftContext = useStore((s) => s.setDraftContext);
  const [editing, setEditing] = useState<null | "title" | "summary" | string>(null);
  const [draft, setDraft] = useState("");
  const [newKey, setNewKey] = useState("");
  const [newVal, setNewVal] = useState("");

  useEffect(() => setEditing(null), [id]);

  const begin = (field: string, value: string) => {
    setEditing(field);
    setDraft(value);
  };
  const commit = async () => {
    const field = editing;
    setEditing(null);
    if (!field) return;
    if (field === "title") {
      if (draft.trim() && draft.trim() !== node.title) await manualEdit([{ op: "update_node", id, title: draft.trim() }], "Title saved");
    } else if (field === "summary") {
      if (draft !== node.summary) await manualEdit([{ op: "update_node", id, summary: draft }], "Summary saved");
    } else {
      const key = field.slice(5);
      if (String(node.properties[key] ?? "") !== draft) await manualEdit([{ op: "update_node", id, properties: { [key]: draft === "" ? null : draft } }], `${humanKey(key)} saved`);
    }
  };
  const keys = (e: React.KeyboardEvent, multiline = false) => {
    if (e.key === "Escape") setEditing(null);
    if (e.key === "Enter" && (!multiline || e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      void commit();
    }
  };

  return (
    <article className="doc">
      <div className="doc-inner">
        <NodeMeta node={node} domains={domains} />
        {editing === "title" ? (
          <input className="field" style={{ font: "650 32px var(--display)", marginBottom: 14 }} autoFocus value={draft} onChange={(e) => setDraft(e.target.value)} onBlur={commit} onKeyDown={(e) => keys(e)} aria-label="Title" />
        ) : (
          <h1 className="editable" tabIndex={0} onClick={() => begin("title", node.title)} onKeyDown={(e) => e.key === "Enter" && begin("title", node.title)} title="Click to edit">
            {node.title}
          </h1>
        )}
        {editing === "summary" ? (
          <textarea className="field" rows={5} autoFocus value={draft} onChange={(e) => setDraft(e.target.value)} onBlur={commit} onKeyDown={(e) => keys(e, true)} aria-label="Summary" />
        ) : (
          <p className="summary editable" tabIndex={0} onClick={() => begin("summary", node.summary)} onKeyDown={(e) => e.key === "Enter" && begin("summary", node.summary)} title="Click to edit">
            {node.summary || <span className="muted">Add a summary…</span>}
          </p>
        )}
        <h3 className="section-title" style={{ marginTop: 28 }}>Properties</h3>
        <dl className="props">
          {Object.entries(node.properties).filter(([, v]) => v !== null && v !== undefined).map(([k, v]) => (
            <PropRow key={k} k={k} v={v} editing={editing === `prop:${k}`} draft={draft} setDraft={setDraft} begin={() => begin(`prop:${k}`, typeof v === "string" ? v : JSON.stringify(v))} commit={commit} keys={keys} />
          ))}
        </dl>
        <form
          className="inline"
          style={{ marginTop: 10 }}
          onSubmit={async (e) => {
            e.preventDefault();
            const key = newKey.trim().toLowerCase().replace(/\s+/g, "_");
            if (!key) return;
            if (await manualEdit([{ op: "update_node", id, properties: { [key]: newVal } }], `${humanKey(key)} added`)) {
              setNewKey("");
              setNewVal("");
            }
          }}
        >
          <input className="field" style={{ width: 150 }} placeholder="New property" value={newKey} onChange={(e) => setNewKey(e.target.value)} aria-label="New property name" />
          <input className="field" style={{ width: 220 }} placeholder="Value" value={newVal} onChange={(e) => setNewVal(e.target.value)} aria-label="New property value" />
          <button className="btn small" disabled={!newKey.trim()}>Add</button>
        </form>
        <div className="toolbar">
          <label className="inline" style={{ gap: 8, fontSize: 13.5 }}>
            Domain
            <select
              className="field"
              style={{ width: "auto" }}
              value={node.domain_id}
              onChange={(e) => manualEdit([{ op: "move_node_domain", id, domain_id: e.target.value }], `Moved to ${domains.find((d) => d.id === e.target.value)?.display_name}`)}
            >
              {domains.map((d) => (
                <option key={d.id} value={d.id}>{d.display_name}</option>
              ))}
            </select>
          </label>
          <button
            className="btn"
            onClick={() => {
              setDraftContext([id]);
              setView("chat");
            }}
          >
            Edit in Chat
          </button>
          <button className="btn danger" onClick={() => manualEdit([{ op: "archive_node", id }], "Archived")}>Archive</button>
        </div>
        <p className="muted" style={{ fontSize: 12.5, marginTop: 18 }}>
          Created {ago(node.created_at)}. Updated {ago(node.updated_at)}. <span className="mono">{node.id}</span>
        </p>
      </div>
    </article>
  );
}

function PropRow(p: {
  k: string;
  v: unknown;
  editing: boolean;
  draft: string;
  setDraft: (s: string) => void;
  begin: () => void;
  commit: () => void;
  keys: (e: React.KeyboardEvent) => void;
}) {
  return (
    <>
      <dt>{humanKey(p.k)}</dt>
      <dd>
        {p.editing ? (
          <input className="field" autoFocus value={p.draft} onChange={(e) => p.setDraft(e.target.value)} onBlur={p.commit} onKeyDown={p.keys} aria-label={humanKey(p.k)} />
        ) : (
          <span className="editable" tabIndex={0} onClick={p.begin} onKeyDown={(e) => e.key === "Enter" && p.begin()} title="Click to edit">
            {propValue(p.v)}
          </span>
        )}
      </dd>
    </>
  );
}

function SidePane({ id }: { id: string }) {
  const { data, error } = useNeighborhood(id);
  if (error) return <div className="side-pane"><p className="form-error">{error}</p></div>;
  if (!data) return <div className="side-pane"><p className="muted">Loading…</p></div>;
  const rows = linkRows(id, data.edges, data.nodes);
  const outgoing = rows.filter((r) => r.out);
  const backlinks = rows.filter((r) => !r.out);
  const crossDomain = rows.filter((r) => r.other.domain_id !== data.node.domain_id).length;
  return (
    <aside className="side-pane">
      <section>
        <h3>Backlinks ({backlinks.length})</h3>
        <LinkList rows={backlinks} />
      </section>
      <section>
        <h3>Links out ({outgoing.length})</h3>
        <LinkList rows={outgoing} />
        {crossDomain > 0 && (
          <p className="muted" style={{ fontSize: 12.5, marginTop: 8 }}>
            {crossDomain} link{crossDomain > 1 ? "s" : ""} cross into another domain. AI clients only see links where they can read both ends.
          </p>
        )}
      </section>
      <section>
        <h3>Provenance ({data.sources.length})</h3>
        {data.sources.length ? data.sources.map((s, i) => <SourceCard key={s.id} source={s} open={i === 0 && data.sources.length === 1} />) : <p className="muted" style={{ fontSize: 13.5 }}>Created by hand. No synced source.</p>}
      </section>
    </aside>
  );
}
