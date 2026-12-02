import type { Change, Domain, Edge, GraphNode } from "../../api/types";
import { useStore, type FileCard, type GraphCard } from "../../state/store";
import { humanKey, propValue } from "../../lib/format";

const STATE_LABEL: Record<string, string> = {
  previewing: "Checking",
  ready: "Preview",
  applying: "Applying",
  applied: "Applied",
  proposed: "Waiting for review",
  reverting: "Undoing",
  reverted: "Undone",
  discarded: "Discarded",
  stale: "Out of date",
  failed: "Couldn't apply",
};

const show = (v: unknown) => (v === undefined || v === null || v === "" ? "—" : propValue(v));

function NodeChange({ ch, domains, title }: { ch: Change; domains: Domain[]; title: (id: string) => string }) {
  const before = ch.before as GraphNode | null;
  const after = ch.after as GraphNode | null;
  const dn = (id: string) => domains.find((d) => d.id === id)?.display_name ?? id;
  if (!before && after) {
    return (
      <li className="change">
        <div className="what"><span className="verb add">New</span><strong>{after.title}</strong><span className="muted">{humanKey(after.kind)} in {dn(after.domain_id)}</span></div>
      </li>
    );
  }
  if (before && !after) {
    return (
      <li className="change">
        <div className="what"><span className="verb del">Removed</span><strong>{before.title}</strong></div>
      </li>
    );
  }
  if (!before || !after) return null;
  if (after.archived && !before.archived) {
    return (
      <li className="change">
        <div className="what"><span className="verb del">Archive</span><strong>{before.title}</strong></div>
      </li>
    );
  }
  if (!after.archived && before.archived) {
    return (
      <li className="change">
        <div className="what"><span className="verb add">Restore</span><strong>{after.title}</strong></div>
      </li>
    );
  }
  const rows: [string, unknown, unknown][] = [];
  if (before.title !== after.title) rows.push(["Title", before.title, after.title]);
  if (before.summary !== after.summary) rows.push(["Summary", before.summary, after.summary]);
  if (before.domain_id !== after.domain_id) rows.push(["Domain", dn(before.domain_id), dn(after.domain_id)]);
  if (before.kind !== after.kind) rows.push(["Kind", before.kind, after.kind]);
  const keys = new Set([...Object.keys(before.properties ?? {}), ...Object.keys(after.properties ?? {})]);
  for (const k of keys) if (JSON.stringify(before.properties?.[k]) !== JSON.stringify(after.properties?.[k])) rows.push([humanKey(k), before.properties?.[k], after.properties?.[k]]);
  const lockOnly = !rows.length && !before.user_locked && after.user_locked;
  return (
    <li className="change">
      <div className="what">
        <span className="verb mod">{before.domain_id !== after.domain_id && rows.length === 1 ? "Move" : "Edit"}</span>
        <strong>{title(after.id) || after.title}</strong>
        {after.user_locked && !before.user_locked && <span className="muted">locks against sync</span>}
        {lockOnly && <span className="muted">receives merged links</span>}
      </div>
      {rows.length > 0 && (
        <div className="field-diff">
          {rows.map(([k, a, b]) => (
            <Row key={k} k={k} a={show(a)} b={show(b)} />
          ))}
        </div>
      )}
    </li>
  );
}
function Row({ k, a, b }: { k: string; a: string; b: string }) {
  return (
    <>
      <span className="k">{k}</span>
      <span>
        {a !== "—" && <del>{a}</del>} {a !== "—" && "→ "}
        <ins>{b}</ins>
      </span>
    </>
  );
}

function EdgeChange({ ch, title }: { ch: Change; title: (id: string) => string }) {
  const before = ch.before as Edge | null;
  const after = ch.after as Edge | null;
  const rel = (e: Edge) => e.relation.toLowerCase().replace(/_/g, " ");
  if (!before && after)
    return (
      <li className="change">
        <div className="what"><span className="verb add">Link</span>{title(after.from_node_id)} <span className="muted">{rel(after)}</span> {title(after.to_node_id)}</div>
      </li>
    );
  if (before && !after)
    return (
      <li className="change">
        <div className="what"><span className="verb del">Unlink</span>{title(before.from_node_id)} <span className="muted">{rel(before)}</span> {title(before.to_node_id)}</div>
      </li>
    );
  if (!before || !after) return null;
  return (
    <li className="change">
      <div className="what">
        <span className="verb mod">Re-link</span>
        {title(after.from_node_id)} <span className="muted">{rel(after)}</span> {title(after.to_node_id)}
      </div>
    </li>
  );
}

export function ChangeList({ changes }: { changes: Change[] }) {
  const nodes = useStore((s) => s.nodes);
  const domains = useStore((s) => s.domains);
  const titles = new Map<string, string>();
  for (const ch of changes) if (ch.entity === "node") titles.set(ch.id, ((ch.after ?? ch.before) as GraphNode).title);
  const title = (id: string) => titles.get(id) ?? nodes.get(id)?.title ?? id;
  const nodeChanges = changes.filter((c) => c.entity === "node");
  const edgeChanges = changes.filter((c) => c.entity === "edge");
  const sourceMoves = changes.filter((c) => c.entity === "node_source" && c.after).length;
  const MAX_EDGES = 8;
  return (
    <ul className="changes">
      {nodeChanges.map((ch) => <NodeChange key={`n${ch.id}`} ch={ch} domains={domains} title={title} />)}
      {edgeChanges.slice(0, MAX_EDGES).map((ch) => <EdgeChange key={`e${ch.id}`} ch={ch} title={title} />)}
      {edgeChanges.length > MAX_EDGES && <li className="change muted">and {edgeChanges.length - MAX_EDGES} more link changes</li>}
      {sourceMoves > 0 && (
        <li className="change">
          <div className="what"><span className="verb mod">Evidence</span>{sourceMoves} source{sourceMoves > 1 ? "s" : ""} move with the merge</div>
        </li>
      )}
      {!changes.length && <li className="change muted">No changes. The graph already matches.</li>}
    </ul>
  );
}

export function GraphDiffCard({ turnId, card }: { turnId: string; card: GraphCard }) {
  const apply = useStore((s) => s.applyGraph);
  const discard = useStore((s) => s.discardGraph);
  const undo = useStore((s) => s.undoGraph);
  const repreview = useStore((s) => s.repreviewGraph);
  const changes = card.applied?.changes.length ? card.applied.changes : card.preview?.changes ?? [];
  return (
    <section className="diff-card" aria-label="Proposed graph edit">
      <header>
        <h4>Graph edit</h4>
        <span className="state-pill" data-state={card.state}>{STATE_LABEL[card.state]}</span>
      </header>
      {card.state === "previewing" ? <p className="change muted">Checking the edit against your graph…</p> : <ChangeList changes={changes} />}
      {card.error && <p className="err">{card.error}</p>}
      <footer>
        {card.state === "ready" && (
          <>
            <span className="note">Nothing has changed yet.</span>
            <button className="btn ghost" onClick={() => discard(turnId)}>Discard</button>
            <button className="btn primary" onClick={() => apply(turnId)} disabled={!changes.length}>Apply edit</button>
          </>
        )}
        {card.state === "applying" && <span className="note">Applying…</span>}
        {card.state === "applied" && (
          <>
            <span className="note">Applied as one batch. Undo restores the exact previous state.</span>
            <button className="btn" onClick={() => undo(turnId)}>Undo</button>
          </>
        )}
        {card.state === "reverting" && <span className="note">Undoing…</span>}
        {card.state === "reverted" && <span className="note">Undone. The graph is back to how it was.</span>}
        {card.state === "discarded" && <span className="note">Discarded. Nothing was changed.</span>}
        {card.state === "proposed" && <span className="note">Your access lets you propose edits. An administrator reviews them in Chat.</span>}
        {card.state === "stale" && (
          <>
            <span className="note">Something changed since the preview.</span>
            <button className="btn" onClick={() => repreview(turnId)}>Preview again</button>
          </>
        )}
        {card.state === "failed" && (
          <>
            <span className="note">Nothing was changed.</span>
            <button className="btn" onClick={() => repreview(turnId)}>Try again</button>
          </>
        )}
      </footer>
    </section>
  );
}

export function FileDiffCard({ turnId, card }: { turnId: string; card: FileCard }) {
  const apply = useStore((s) => s.applyFile);
  const discard = useStore((s) => s.discardFile);
  const undo = useStore((s) => s.undoFile);
  const adds = card.diff.filter((l) => l.kind === "add").length;
  const dels = card.diff.filter((l) => l.kind === "del").length;
  return (
    <section className="diff-card" aria-label={`Proposed change to ${card.name}`}>
      <header>
        <h4>{card.name}</h4>
        <span className="muted" style={{ fontSize: 12.5 }}>
          <ins style={{ color: "var(--ok)", textDecoration: "none" }}>+{adds}</ins> <del style={{ color: "var(--danger)", textDecoration: "none" }}>−{dels}</del>
        </span>
        <span className="state-pill" data-state={card.state}>{STATE_LABEL[card.state]}</span>
      </header>
      {card.path && <p className="change muted mono" style={{ padding: "6px 14px 0" }}>{card.path}</p>}
      {card.state === "previewing" ? (
        <p className="change muted">Preparing the diff…</p>
      ) : (
        <pre className="unified">
          {card.diff.map((l, i) => (
            <div key={i} className={l.kind}>{l.text || " "}</div>
          ))}
        </pre>
      )}
      {card.error && <p className="err">{card.error}</p>}
      <footer>
        {card.state === "ready" && (
          <>
            <span className="note">{card.demo ? "Demo: writes to an in-memory copy, not your disk." : "You'll confirm the path and diff in a system dialog."}</span>
            <button className="btn ghost" onClick={() => discard(turnId)}>Discard</button>
            <button className="btn primary" onClick={() => apply(turnId)} disabled={!adds && !dels}>Write file</button>
          </>
        )}
        {card.state === "applying" && <span className="note">Waiting for confirmation…</span>}
        {card.state === "applied" && (
          <>
            <span className="note">Written{card.demo ? " to the demo copy" : ""}. Undo restores the previous text.</span>
            <button className="btn" onClick={() => undo(turnId)}>Undo</button>
          </>
        )}
        {card.state === "reverting" && <span className="note">Undoing…</span>}
        {card.state === "reverted" && <span className="note">Undone. The file is back to its previous text.</span>}
        {card.state === "discarded" && <span className="note">Discarded. The file wasn't touched.</span>}
        {card.state === "failed" && <span className="note">The file wasn't touched.</span>}
      </footer>
    </section>
  );
}
