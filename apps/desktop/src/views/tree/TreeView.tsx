import { useState } from "react";
import { useStore } from "../../state/store";
import { useNeighborhood } from "../../components/useNeighborhood";
import { AddLinkButton } from "../../components/LinkPicker";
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
  return <Document key={selectedId} id={selectedId} />;
}

/** Right dock in the Tree view: backlinks, outgoing links and provenance. */
export function TreeDock() {
  const selectedId = useStore((s) => s.selectedId);
  const exists = useStore((s) => (s.selectedId ? s.nodes.has(s.selectedId) : false));
  if (!selectedId || !exists) return <aside className="dock empty"><p>Backlinks and sources appear here.</p></aside>;
  return <SidePane id={selectedId} />;
}

type Field = { kind: "title" | "summary" } | { kind: "property"; key: string; initial: string; type: ReturnType<typeof propertyType> };

function propertyText(value: unknown): string {
  return typeof value === "string" ? value : JSON.stringify(value);
}

function propertyType(value: unknown) {
  if (value === null) return "null";
  return Array.isArray(value) ? "array" : typeof value;
}

function readProperty(draft: string, current: unknown): unknown {
  if (typeof current === "string") return draft;
  const type = propertyType(current);
  try {
    const value: unknown = JSON.parse(draft, (_key, entry: unknown) => {
      if (typeof entry === "number" && !Number.isFinite(entry)) throw new Error("Number out of range");
      return entry;
    });
    if (propertyType(value) === type) return value;
  } catch {
    // The draft stays open so the user can correct it.
  }
  const expected = { array: "a JSON array", object: "a JSON object", number: "a finite number", boolean: "true or false" };
  throw new Error(`Enter ${type === "array" || type === "object" || type === "number" || type === "boolean" ? expected[type] : "a valid value"}.`);
}

function Document({ id }: { id: string }) {
  const node = useStore((s) => s.nodes.get(id))!;
  const domains = useStore((s) => s.domains);
  const manualEdit = useStore((s) => s.manualEdit);
  const saveProperty = useStore((s) => s.saveProperty);
  const setView = useStore((s) => s.setView);
  const setDraftContext = useStore((s) => s.setDraftContext);
  const [editing, setEditing] = useState<Field | null>(null);
  const [draft, setDraft] = useState("");
  const [propertyError, setPropertyError] = useState("");
  const [newKey, setNewKey] = useState("");
  const [newVal, setNewVal] = useState("");

  const begin = (field: Field, value: string) => {
    setEditing(field);
    setDraft(value);
    setPropertyError("");
  };
  const commit = async () => {
    const field = editing;
    if (!field) return;
    if (field.kind === "property") {
      if (draft === field.initial) {
        setEditing(null);
        return;
      }
      const current = node.properties[field.key];
      if (propertyType(current) !== field.type) {
        setPropertyError("This property changed type while you were editing. Press Esc and reopen it.");
        return;
      }
      let value: unknown;
      try {
        value = readProperty(draft, current);
      } catch (error) {
        setPropertyError(error instanceof Error ? error.message : "Enter a valid value.");
        return;
      }
      setEditing(null);
      if (propertyText(value) !== propertyText(current)) {
        await saveProperty(id, field.key, value, `${humanKey(field.key)} saved`);
      }
      return;
    }
    setEditing(null);
    if (field.kind === "title") {
      if (draft.trim() && draft.trim() !== node.title) await manualEdit([{ op: "update_node", id, title: draft.trim() }], "Title saved");
    } else {
      if (draft !== node.summary) await manualEdit([{ op: "update_node", id, summary: draft }], "Summary saved");
    }
  };
  const keys = (e: React.KeyboardEvent, multiline = false) => {
    if (e.nativeEvent.isComposing) return;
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
        {editing?.kind === "title" ? (
          <input className="field" style={{ font: "650 32px var(--display)", marginBottom: 14 }} autoFocus value={draft} onChange={(e) => setDraft(e.target.value)} onBlur={commit} onKeyDown={(e) => keys(e)} aria-label="Title" />
        ) : (
          <h1 className="editable" tabIndex={0} onClick={() => begin({ kind: "title" }, node.title)} onKeyDown={(e) => e.key === "Enter" && begin({ kind: "title" }, node.title)} title="Click to edit">
            {node.title}
          </h1>
        )}
        {editing?.kind === "summary" ? (
          <textarea className="field" rows={5} autoFocus value={draft} onChange={(e) => setDraft(e.target.value)} onBlur={commit} onKeyDown={(e) => keys(e, true)} aria-label="Summary" />
        ) : (
          <p className="summary editable" tabIndex={0} onClick={() => begin({ kind: "summary" }, node.summary)} onKeyDown={(e) => e.key === "Enter" && begin({ kind: "summary" }, node.summary)} title="Click to edit">
            {node.summary || <span className="muted">Add a summary…</span>}
          </p>
        )}
        <h3 className="section-title" style={{ marginTop: 28 }}>Properties</h3>
        <dl className="props">
          {Object.entries(node.properties).filter(([, v]) => v !== null && v !== undefined).map(([k, v]) => (
            <PropRow key={k} k={k} v={v} editing={editing?.kind === "property" && editing.key === k} draft={draft} error={propertyError} setDraft={(value) => { setDraft(value); setPropertyError(""); }} begin={() => {
              const initial = propertyText(v);
              begin({ kind: "property", key: k, initial, type: propertyType(v) }, initial);
            }} commit={commit} keys={keys} />
          ))}
        </dl>
        <form
          className="inline"
          style={{ marginTop: 10 }}
          onSubmit={async (e) => {
            e.preventDefault();
            const key = newKey.trim().toLowerCase().replace(/\s+/g, "_");
            if (!key) return;
            if (await saveProperty(id, key, newVal, `${humanKey(key)} added`)) {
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
          <AddLinkButton node={node} />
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
  error: string;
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
          <>
            <input className="field" autoFocus value={p.draft} onChange={(e) => p.setDraft(e.target.value)} onBlur={p.commit} onKeyDown={p.keys} aria-label={humanKey(p.k)} aria-invalid={!!p.error} aria-describedby={p.error ? "property-edit-error" : undefined} />
            {p.error && <div id="property-edit-error" className="form-error" role="alert">{p.error}</div>}
          </>
        ) : (
          <span className="editable" tabIndex={0} onClick={p.begin} onKeyDown={(e) => e.key === "Enter" && p.begin()} title="Click to edit">
            {propValue(p.v) || <span className="muted">Empty text</span>}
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
        <LinkList key={id} rows={backlinks} />
      </section>
      <section className="dock-section">
        <h3>Links out <span className="count">{outgoing.length}</span></h3>
        <LinkList key={id} rows={outgoing} />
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
