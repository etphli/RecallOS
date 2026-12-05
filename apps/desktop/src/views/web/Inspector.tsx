import { useStore } from "../../state/store";
import { useNeighborhood } from "../../components/useNeighborhood";
import { AddLinkButton } from "../../components/LinkPicker";
import { LinkList, linkRows, NodeMeta, Properties, SourceCard } from "../../components/NodeParts";
import { ago, kindLabel } from "../../lib/format";
import type { GraphNode } from "../../api/types";

/** Right dock in the Web view: what the selected node is, what it links to and where it came from. */
export function Inspector() {
  const id = useStore((s) => s.selectedId);
  const node = useStore((s) => (s.selectedId ? s.nodes.get(s.selectedId) : undefined));
  const domains = useStore((s) => s.domains);
  const select = useStore((s) => s.select);
  const setView = useStore((s) => s.setView);
  const setDraftContext = useStore((s) => s.setDraftContext);
  const { data, error } = useNeighborhood(id);

  if (!id || !node) return <Overview />;
  const rows = data ? linkRows(id, data.edges, data.nodes) : [];

  return (
    <aside className="dock inspector" aria-label={`Details for ${node.title}`}>
      <header className="dock-head">
        <NodeMeta node={node} domains={domains} />
        <button className="icon-btn" onClick={() => select(null)} aria-label="Clear selection" title="Clear selection (Esc)">
          <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true"><path d="M2 2l8 8M10 2l-8 8" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" /></svg>
        </button>
      </header>
      <div className="dock-body">
        <h2 className="node-title">{node.title}</h2>
        {node.summary && <p className="node-summary">{node.summary}</p>}
        <div className="dock-actions">
          <button className="btn" onClick={() => setView("tree")}>Open document</button>
          <button
            className="btn"
            onClick={() => {
              setDraftContext([id]);
              setView("chat");
            }}
          >
            Edit in Chat
          </button>
        </div>
        <section className="dock-section">
          <h3>Properties</h3>
          <Properties node={node} />
          <p className="meta-line">Updated {ago(node.updated_at)}</p>
        </section>
        <section className="dock-section">
          <div className="link-section-head">
            <h3>Links {data && <span className="count">{rows.length}</span>}</h3>
            <AddLinkButton key={id} node={node} />
          </div>
          {data ? <LinkList key={id} rows={rows} limit={16} /> : <p className="muted">{error ?? "Loading"}</p>}
        </section>
        <section className="dock-section">
          <h3>Sources {data && <span className="count">{data.sources.length}</span>}</h3>
          {data?.sources.slice(0, 3).map((s) => <SourceCard key={s.id} source={s} />)}
          {data && !data.sources.length && <p className="muted">Added by hand. No synced source.</p>}
        </section>
      </div>
    </aside>
  );
}

const when = (n: GraphNode) => {
  const p = n.properties;
  const v = p.due_at ?? p.dueAt ?? p.start_at ?? p.date;
  return typeof v === "string" ? Date.parse(v) : NaN;
};

/** With nothing selected: what's coming up and what changed recently. */
function Overview() {
  const nodes = useStore((s) => s.nodes);
  const domains = useStore((s) => s.domains);
  const select = useStore((s) => s.select);
  const all = [...nodes.values()];
  const now = Date.now();
  const upcoming = all.filter((n) => when(n) > now).sort((a, b) => when(a) - when(b)).slice(0, 6);
  const recent = [...all].sort((a, b) => b.updated_at.localeCompare(a.updated_at)).slice(0, 8);
  const color = (id: string) => domains.find((d) => d.id === id)?.color;
  const Row = ({ n, meta }: { n: GraphNode; meta: string }) => (
    <li>
      <button onClick={() => select(n.id, { focus: true })}>
        <span className="dot" style={{ "--c": color(n.domain_id) } as React.CSSProperties} />
        <span className="t">{n.title}</span>
        <span className="rel">{meta}</span>
      </button>
    </li>
  );
  return (
    <aside className="dock inspector" aria-label="Workspace overview">
      <section className="dock-section">
        <h3>Coming up</h3>
        {upcoming.length ? <ul className="link-list">{upcoming.map((n) => <Row key={n.id} n={n} meta={ago(new Date(when(n)).toISOString())} />)}</ul> : <p className="muted">Nothing dated in your graph.</p>}
      </section>
      <section className="dock-section">
        <h3>Recently updated</h3>
        {recent.length ? <ul className="link-list">{recent.map((n) => <Row key={n.id} n={n} meta={kindLabel(n.kind)} />)}</ul> : <p className="muted">Your graph is empty. Set up a source in Connectors.</p>}
      </section>
      <p className="meta-line" style={{ padding: "0 14px" }}>Select a node to see its links and sources. Press F to frame the web.</p>
    </aside>
  );
}
