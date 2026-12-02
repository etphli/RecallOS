import { useStore } from "../../state/store";
import { useNeighborhood } from "../../components/useNeighborhood";
import { LinkList, linkRows, NodeMeta, Properties, SourceCard } from "../../components/NodeParts";
import { ago } from "../../lib/format";

export function Inspector({ id }: { id: string }) {
  const node = useStore((s) => s.nodes.get(id));
  const domains = useStore((s) => s.domains);
  const select = useStore((s) => s.select);
  const setView = useStore((s) => s.setView);
  const setDraftContext = useStore((s) => s.setDraftContext);
  const { data } = useNeighborhood(id);
  if (!node) return null;
  const rows = data ? linkRows(id, data.edges, data.nodes) : [];

  return (
    <aside className="inspector" aria-label={`Details for ${node.title}`}>
      <button className="btn ghost icon-btn close" onClick={() => select(null)} aria-label="Close details">
        ✕
      </button>
      <header>
        <NodeMeta node={node} domains={domains} />
        <h2>{node.title}</h2>
      </header>
      <div className="body">
        {node.summary && <p style={{ margin: "0 0 4px", color: "var(--ink-2)" }}>{node.summary}</p>}
        <p className="muted" style={{ fontSize: 12.5, margin: "4px 0 0" }}>Updated {ago(node.updated_at)}</p>
        <h3 className="section-title">Properties</h3>
        <Properties node={node} />
        <h3 className="section-title">Links {data && `(${rows.length})`}</h3>
        {data ? <LinkList rows={rows} limit={14} /> : <p className="muted">Loading…</p>}
        <h3 className="section-title">Sources {data && `(${data.sources.length})`}</h3>
        {data?.sources.slice(0, 3).map((s) => <SourceCard key={s.id} source={s} />)}
        {data && !data.sources.length && <p className="muted" style={{ fontSize: 13.5 }}>Added by hand; no synced source.</p>}
      </div>
      <footer>
        <button className="btn" onClick={() => setView("tree")}>Open in Tree</button>
        <button
          className="btn"
          onClick={() => {
            setDraftContext([id]);
            setView("chat");
          }}
        >
          Edit in Chat
        </button>
      </footer>
    </aside>
  );
}
