import { isTauri, openSourceUrl } from "../api/native";
import { useId, useState } from "react";
import presets from "../views/connectors/import-presets.json";
import type { Domain, Edge, GraphNode, Source } from "../api/types";
import { domainColor, useStore } from "../state/store";
import { ago, humanKey, kindLabel, propValue } from "../lib/format";

export function DomainChip({ domains, id }: { domains: Domain[]; id: string }) {
  const d = domains.find((x) => x.id === id);
  return (
    <span className="chip domain" style={{ "--c": domainColor(domains, id) } as React.CSSProperties}>
      <span className="dot" />
      {d?.display_name ?? id}
    </span>
  );
}

export function NodeMeta({ node, domains }: { node: GraphNode; domains: Domain[] }) {
  return (
    <div className="meta">
      <DomainChip domains={domains} id={node.domain_id} />
      <span className="chip">{kindLabel(node.kind)}</span>
      {node.user_locked && (
        <span className="lock" title="Edited by you. Sync attaches new evidence but won't overwrite these fields.">
          <LockIcon /> Locked
        </span>
      )}
      {node.confidence < 0.8 && <span className="chip" title="Extraction confidence">{Math.round(node.confidence * 100)}% sure</span>}
    </div>
  );
}

export function LockIcon() {
  return (
    <svg width="12" height="12" viewBox="0 0 16 16" aria-hidden="true">
      <path d="M4.5 7V5a3.5 3.5 0 0 1 7 0v2" fill="none" stroke="currentColor" strokeWidth="1.6" />
      <rect x="3" y="7" width="10" height="7" rx="1.6" fill="currentColor" />
    </svg>
  );
}

export function Properties({ node }: { node: GraphNode }) {
  const entries = Object.entries(node.properties).filter(([, v]) => v !== undefined && v !== null && v !== "");
  if (!entries.length) return <p className="muted" style={{ margin: 0, fontSize: 13.5 }}>No properties yet.</p>;
  return (
    <dl className="props">
      {entries.map(([k, v]) => (
        <Frag key={k} k={humanKey(k)} v={propValue(v)} />
      ))}
    </dl>
  );
}
function Frag({ k, v }: { k: string; v: string }) {
  return (
    <>
      <dt>{k}</dt>
      <dd>{v}</dd>
    </>
  );
}

type LinkRow = { edge: Edge; other: GraphNode; out: boolean };

export function linkRows(nodeId: string, edges: Edge[], nodes: GraphNode[]): LinkRow[] {
  const byId = new Map(nodes.map((n) => [n.id, n]));
  return edges
    .filter((e) => e.from_node_id === nodeId || e.to_node_id === nodeId)
    .map((e) => {
      const out = e.from_node_id === nodeId;
      return { edge: e, other: byId.get(out ? e.to_node_id : e.from_node_id)!, out };
    })
    .filter((r) => r.other);
}

export function LinkList({ rows, limit = 50 }: { rows: LinkRow[]; limit?: number }) {
  const domains = useStore((s) => s.domains);
  const [expanded, setExpanded] = useState(false);
  const listId = useId();
  const open = (other: GraphNode, edge: Edge) => {
    const state = useStore.getState();
    if (other.archived || !state.me?.allowed_domains.includes(other.domain_id)) return;
    if (!state.nodes.has(other.id) || !state.edges.has(edge.id)) {
      useStore.setState({
        nodes: state.nodes.has(other.id) ? state.nodes : new Map(state.nodes).set(other.id, other),
        edges: new Map(state.edges).set(edge.id, edge),
        graphVersion: state.graphVersion + 1,
      });
    }
    state.select(other.id, { focus: true });
  };
  if (!rows.length) return <p className="muted" style={{ margin: 0, fontSize: 13.5 }}>Nothing links here yet.</p>;
  return (
    <>
      <ul className="link-list" id={listId}>
        {(expanded ? rows : rows.slice(0, limit)).map(({ edge, other, out }) => (
          <li key={edge.id}>
            <button onClick={() => open(other, edge)} title={`${out ? "This" : other.title} ${edge.relation} ${out ? other.title : "this"}`}>
              <span className="dot" style={{ "--c": domainColor(domains, other.domain_id) } as React.CSSProperties} />
              <span className="t">{other.title}</span>
              <span className="rel">{out ? "" : "← "}{edge.relation.toLowerCase().replace(/_/g, " ")}</span>
            </button>
          </li>
        ))}
      </ul>
      {rows.length > limit && (
        <button type="button" className="btn ghost small" aria-controls={listId} aria-expanded={expanded}
          onClick={() => setExpanded(!expanded)}>
          {expanded ? "Show fewer links" : `Show all ${rows.length} links`}
        </button>
      )}
    </>
  );
}

const CONNECTOR_NAMES: Record<string, string> = {
  ...Object.fromEntries(presets.map(({ id, name }) => [id, name])),
  organato: "Organato", canvas: "Canvas", outlook: "Outlook", onenote: "OneNote", gdrive: "Google Drive", gmail: "Gmail",
  gcal: "Google Calendar", local_fs: "Files", claude: "Claude", breezer: "Breezer", github: "GitHub", manual: "You",
};
export const connectorName = (c: string) => CONNECTOR_NAMES[c] ?? humanKey(c);
const DEVICE: Record<string, string> = { pi: "Pi hub", mac: "Mac", "windows-pc": "Windows PC" };

export function SourceCard({ source, open: initial = false }: { source: Source; open?: boolean }) {
  const [open, setOpen] = useState(initial);
  const link = source.raw_uri && /^https?:/.test(source.raw_uri) ? source.raw_uri : null;
  return (
    <div className="source">
      <div className="head">
        <span>{connectorName(source.connector)}</span>
        {source.device_id && <span className="chip">{DEVICE[source.device_id] ?? source.device_id}</span>}
        <span className="when">{ago(source.synced_at)}</span>
      </div>
      {source.raw_uri && (
        <div className="where mono">{link ? <a href={link} target="_blank" rel="noreferrer" onClick={(event) => {
          if (!isTauri()) return;
          event.preventDefault();
          void openSourceUrl(link).catch(() => useStore.getState().toast("Couldn’t open the source in your browser.", "error"));
        }}>{source.raw_uri}</a> : source.raw_uri.replace(/^device:\/\/[^/]+/, "")}</div>
      )}
      {source.raw_text && (
        <>
          <pre style={open ? undefined : { maxHeight: 64, overflow: "hidden" }}>{source.raw_text}</pre>
          {source.raw_text.length > 120 && (
            <button className="btn ghost small" style={{ marginTop: 4, paddingLeft: 0 }} onClick={() => setOpen(!open)}>
              {open ? "Show less" : "Show full source"}
            </button>
          )}
        </>
      )}
    </div>
  );
}
