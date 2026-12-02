import { useEffect, useState } from "react";
import { useStore } from "../../state/store";
import { useNeighborhood } from "../../components/useNeighborhood";
import { LinkList, linkRows, NodeMeta, SourceCard } from "../../components/NodeParts";
import { ago, humanKey, propValue } from "../../lib/format";

/** Center of the Tree view: the selected node as an editable document. */
export function TreeView() {
  const selectedId = useStore((s) => s.selectedId);
  const exists = useStore((s) => (s.selectedId ? s.nodes.has(s.selectedId) : false));
  if (!selectedId || !exists)
    return (
      <div className="doc-empty">
        <p>Pick something in the explorer.</p>
        <p className="muted">Titles, summaries and properties are editable here. Your edits lock those fields so a later sync won't overwrite them.</p>
      </div>
    );
  return <Document id={selectedId} />;
}

/** Right dock in the Tree view: backlinks, outgoing links and provenance. */
export function TreeDock() {
  const selectedId = useStore((s) => s.selectedId);
  const exists = useStore((s) => (s.selectedId ? s.nodes.has(s.selectedId) : false));
  if (!selectedId || !exists) return <aside className="dock empty"><p>Backlinks and sources appear here.</p></aside>;
  return <SidePane id={selectedId} />;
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
  if (error) return <aside className="dock"><p className="form-error">{error}</p></aside>;
  if (!data) return <aside className="dock"><p className="muted">Loading</p></aside>;
  const rows = linkRows(id, data.edges, data.nodes);
  const outgoing = rows.filter((r) => r.out);
  const backlinks = rows.filter((r) => !r.out);
  const crossDomain = rows.filter((r) => r.other.domain_id !== data.node.domain_id).length;
  return (
    <aside className="dock side-pane">
      <section className="dock-section">
        <h3>Backlinks <span className="count">{backlinks.length}</span></h3>
        <LinkList rows={backlinks} />
      </section>
      <section className="dock-section">
        <h3>Links out <span className="count">{outgoing.length}</span></h3>
        <LinkList rows={outgoing} />
        {crossDomain > 0 && (
          <p className="muted" style={{ fontSize: 12.5, marginTop: 8 }}>
            {crossDomain} link{crossDomain > 1 ? "s" : ""} cross into another domain. AI clients only see links where they can read both ends.
          </p>
        )}
      </section>
      <section className="dock-section">
        <h3>Provenance <span className="count">{data.sources.length}</span></h3>
        {data.sources.length ? data.sources.map((s, i) => <SourceCard key={s.id} source={s} open={i === 0 && data.sources.length === 1} />) : <p className="muted" style={{ fontSize: 13.5 }}>Created by hand. No synced source.</p>}
      </section>
    </aside>
  );
}
