import type { Change, Domain } from "../../api/types";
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

type FieldChange = [label: string, before: unknown, after: unknown];
type NodeTitle = (id: unknown) => string;

const show = (value: unknown) => {
  if (typeof value === "string") return value || '""';
  if (value === undefined) return "—";
  if (value === null) return "null";
  return propValue(value);
};
const lock = (value: unknown) => typeof value === "boolean" ? (value ? "Locked" : "Unlocked") : undefined;
const properties = (value: unknown): [string, unknown][] =>
  value && typeof value === "object" && !Array.isArray(value) ? Object.entries(value) : [];

function namedField(label: string, before: unknown, after: unknown, name: (id: unknown) => unknown): FieldChange {
  const oldName = name(before);
  const newName = name(after);
  if (before !== after && oldName === newName) {
    return [label, `${show(oldName)} (${show(before)})`, `${show(newName)} (${show(after)})`];
  }
  return [label, oldName, newName];
}

function FieldDiff({ fields }: { fields: FieldChange[] }) {
  const changed = fields.filter(([, before, after]) => JSON.stringify(before) !== JSON.stringify(after));
  if (!changed.length) return null;
  return (
    <div className="field-diff">
      {changed.map(([label, before, after], i) => (
        <Row key={i} label={label} before={before} after={after} />
      ))}
    </div>
  );
}

function Row({ label, before, after }: { label: string; before: unknown; after: unknown }) {
  return (
    <>
      <span className="k" style={{ overflowWrap: "anywhere" }}>{label}</span>
      <span style={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>
        {before !== undefined && <><del>{show(before)}</del> → </>}
        {after === undefined ? "—" : <ins>{show(after)}</ins>}
      </span>
    </>
  );
}

function NodeChange({ ch, domains }: { ch: Change; domains: Domain[] }) {
  const { before, after } = ch;
  const node = after ?? before;
  if (!node) return null;
  const domain = (id: unknown) => domains.find((d) => d.id === id)?.display_name ?? id;
  const fields: FieldChange[] = [];
  let verb = "Edit";
  let tone = "mod";

  if (!before) {
    verb = "New";
    tone = "add";
  } else if (!after) {
    verb = "Removed";
    tone = "del";
  } else if (before.archived !== after.archived) {
    verb = after.archived ? "Archive" : "Restore";
    tone = after.archived ? "del" : "add";
  } else if (before.domain_id !== after.domain_id) {
    verb = "Move";
  }

  if (before && after) {
    fields.push(
      ["Title", before.title, after.title],
      namedField("Domain", before.domain_id, after.domain_id, domain),
      ["Kind", before.kind, after.kind],
    );
  }
  fields.push(
    ["Summary", before?.summary || undefined, after?.summary || undefined],
    ["Confidence", before?.confidence, after?.confidence],
    ["Sync lock", lock(before?.user_locked), lock(after?.user_locked)],
  );
  const previous = new Map(properties(before?.properties));
  const next = new Map(properties(after?.properties));
  for (const key of new Set([...previous.keys(), ...next.keys()])) {
    fields.push([humanKey(key), previous.get(key), next.get(key)]);
  }

  return (
    <li className="change">
      <div className="what">
        <span className={`verb ${tone}`}>{verb}</span>
        <strong>{show(before?.title ?? node.title)}</strong>
        {(!before || !after) && (
          <span className="muted">{humanKey(show(node.kind))} in {show(domain(node.domain_id))}</span>
        )}
      </div>
      <FieldDiff fields={fields} />
    </li>
  );
}

function EdgeChange({ ch, title }: { ch: Change; title: NodeTitle }) {
  const { before, after } = ch;
  const edge = after ?? before;
  if (!edge) return null;
  const relation = (value: unknown) => typeof value === "string" ? value.toLowerCase().replace(/_/g, " ") : undefined;
  const fields: FieldChange[] = [
    ["Weight", before?.weight, after?.weight],
    ["Sync lock", lock(before?.user_locked), lock(after?.user_locked)],
    ["Evidence", before?.source_id ?? undefined, after?.source_id ?? undefined],
  ];
  if (before && after) {
    fields.unshift(
      namedField("From", before.from_node_id, after.from_node_id, title),
      ["Relation", before.relation, after.relation],
      namedField("To", before.to_node_id, after.to_node_id, title),
    );
  }
  return (
    <li className="change">
      <div className="what">
        {!before ? <span className="verb add">Link</span> : !after ? <span className="verb del">Unlink</span> : <span className="verb mod">Re-link</span>}
        {title(edge.from_node_id)} <span className="muted">{relation(edge.relation)}</span> {title(edge.to_node_id)}
      </div>
      <FieldDiff fields={fields} />
    </li>
  );
}

function EvidenceChange({ ch, title }: { ch: Change; title: NodeTitle }) {
  const { before, after } = ch;
  const attachment = after ?? before;
  if (!attachment) return null;
  return (
    <li className="change">
      <div className="what">
        {after ? <span className="verb add">Attach evidence</span> : <span className="verb del">Detach evidence</span>}
        <strong>{title(attachment.node_id)}</strong>
        <span className="muted">{show(attachment.source_id)}</span>
      </div>
    </li>
  );
}

export function ChangeList({ changes }: { changes: Change[] }) {
  const nodes = useStore((s) => s.nodes);
  const domains = useStore((s) => s.domains);
  const titles = new Map<string, string>();
  const nodeChanges = changes.filter((ch) => ch.entity === "node");
  for (const ch of nodeChanges) {
    const name = (ch.after ?? ch.before)?.title;
    if (typeof name === "string") titles.set(ch.id, name);
  }
  const title = (id: unknown) => typeof id === "string" ? titles.get(id) ?? nodes.get(id)?.title ?? id : "—";
  const links = changes.filter((ch) => ch.entity === "edge" || ch.entity === "node_source").map((ch, i) =>
    ch.entity === "edge"
      ? <EdgeChange key={i} ch={ch} title={title} />
      : <EvidenceChange key={i} ch={ch} title={title} />
  );
  const visibleLinks = 8;
  return (
    <ul className="changes">
      {nodeChanges.map((ch, i) => <NodeChange key={i} ch={ch} domains={domains} />)}
      {links.slice(0, visibleLinks)}
      {links.length > visibleLinks && (
        <li className="change">
          <details>
            <summary>{links.length - visibleLinks} more link changes</summary>
            <ul className="changes">{links.slice(visibleLinks)}</ul>
          </details>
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
      {card.error && (card.state === "applied" || card.state === "failed") && <p className="err">{card.error}</p>}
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
