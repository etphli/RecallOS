import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { AccessEvent, Client, ClientInput, WritePolicy } from "../../api/types";
import { domainColor, errText, services, useStore } from "../../state/store";
import { ago, count } from "../../lib/format";

const POLICIES: { id: WritePolicy; label: string; hint: string }[] = [
  { id: "none", label: "Read only", hint: "Can search and read. Write attempts are refused." },
  { id: "propose_only", label: "Propose", hint: "Edits wait in Chat until you approve them." },
  { id: "auto_with_undo", label: "Edit with undo", hint: "Edits apply immediately and can be undone." },
];

/** REST writes, plus MCP tools that write. Search, previews and chat streams only read. */
const READ_POSTS = new Set(["POST /v1/search", "POST /v1/batches/preview", "POST /v1/chat/stream"]);
const isWrite = (endpoint: string) =>
  /^mcp:.*write/.test(endpoint) || (/^(POST|PATCH|PUT|DELETE) /.test(endpoint) && !READ_POSTS.has(endpoint));

/** One line describing what a request did: what it read, what it changed or why it was refused. */
export function outcome(e: AccessEvent) {
  const n = e.returned_node_ids.length;
  if (e.status >= 400) return e.status === 403 ? "Blocked: no grant for this domain" : e.query_summary || "Rejected";
  if (e.status === 202) return n ? `Proposed a change to ${count(n, "node")}, waiting for review` : "Proposed a change, waiting for review";
  if (isWrite(e.tool_or_endpoint)) return n ? `Changed ${count(n, "node")}` : "Change saved";
  return n ? `${count(n, "node")} returned` : e.query_summary;
}

export function AccessView() {
  const domains = useStore((s) => s.domains);
  const me = useStore((s) => s.me);
  const mode = useStore((s) => s.mode);
  const toast = useStore((s) => s.toast);
  const reloadGraph = useStore((s) => s.reloadGraph);
  const [clients, setClients] = useState<Client[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [issued, setIssued] = useState<Issued | null>(null);
  const [rotationTarget, setRotationTarget] = useState<Client | null>(null);

  const load = () =>
    services.hub.clients().then(
      (c) => {
        setClients(c);
        setError(null);
      },
      (e) => setError(errText(e)),
    );
  useEffect(() => {
    void load();
  }, [mode]);

  const save = async (c: Client, patch: Partial<ClientInput>) => {
    const input: ClientInput = { name: c.name, allowed_domains: c.allowed_domains, write_policy: c.write_policy, ...patch };
    setClients((cs) => cs?.map((x) => (x.id === c.id ? { ...x, ...input } : x)) ?? null);
    try {
      const next = await services.hub.updateClient(c.id, input);
      setClients((cs) => cs?.map((x) => (x.id === c.id ? next : x)) ?? null);
    } catch (e) {
      toast(errText(e), "error");
      void load();
    }
  };

  const remove = async (c: Client) => {
    if (!confirm(`Revoke ${c.name}? Its token stops working immediately.`)) return;
    try {
      await services.hub.deleteClient(c.id);
      setClients((cs) => cs?.filter((x) => x.id !== c.id) ?? null);
      toast(`${c.name} revoked`, "success");
    } catch (e) {
      toast(errText(e), "error");
    }
  };

  const mine = new Set(me?.allowed_domains ?? []);
  const sorted = [...(clients ?? [])].sort((a, b) => Number(b.is_admin) - Number(a.is_admin) || a.name.localeCompare(b.name));

  return (
    <div className="view">
      <div className="page" style={{ maxWidth: 1240 }}>
        <div className="page-head">
          <div className="grow">
            <h1>AI & Access</h1>
            <p>
              Which apps can read your graph, which domains each one sees, and whether it may change anything. The hub enforces this on every query,
              so a school-only token can never reach personal notes or follow a link into them.
            </p>
          </div>
        </div>
        {!me?.is_admin && me && <p className="muted">You're signed in as {me.name}, which can't manage other clients. Ask the hub administrator.</p>}
        {error && <p className="form-error">Couldn't load clients: {error}</p>}
        <div className="access-grid">
          <div>
            <table className="matrix" aria-label="Client permissions">
              <thead>
                <tr>
                  <th>Client</th>
                  {domains.map((d) => (
                    <th key={d.id} className="dom" style={{ color: d.color }}>{d.display_name}</th>
                  ))}
                  <th>Writes</th>
                  <th><span className="sr-only">Actions</span></th>
                </tr>
              </thead>
              <tbody>
                {clients === null && !error && (
                  <tr><td colSpan={domains.length + 3} className="muted">Loading…</td></tr>
                )}
                {sorted.map((c) => {
                  const locked = c.is_admin || !me?.is_admin;
                  return (
                    <tr key={c.id}>
                      <td>
                        <div className="client-name">{c.name}{c.id === me?.id ? " (this device)" : ""}</div>
                        <div className="client-sub">{c.is_admin ? "Administrator, managed on the hub" : `Seen ${ago(c.last_seen_at)}`}</div>
                      </td>
                      {domains.map((d) => {
                        const on = c.allowed_domains.includes(d.id);
                        return (
                          <td key={d.id} className="cell">
                            <button
                              className="grant"
                              role="switch"
                              aria-checked={on}
                              aria-label={`${c.name} can read ${d.display_name}`}
                              disabled={locked || (!on && !mine.has(d.id))}
                              style={{ "--c": d.color } as React.CSSProperties}
                              onClick={() => save(c, { allowed_domains: on ? c.allowed_domains.filter((x) => x !== d.id) : [...c.allowed_domains, d.id] })}
                            />
                          </td>
                        );
                      })}
                      <td>
                        <select className="field" value={c.write_policy} disabled={locked} onChange={(e) => save(c, { write_policy: e.target.value as WritePolicy })} aria-label={`Write access for ${c.name}`}>
                          {POLICIES.map((p) => <option key={p.id} value={p.id}>{p.label}</option>)}
                        </select>
                      </td>
                      <td>
                        {!locked && (
                          <div className="client-actions">
                            <button
                              className="btn small ghost"
                              aria-label={`Rotate token for ${c.name}`}
                              onClick={(event) => {
                                event.currentTarget.focus();
                                setRotationTarget(c);
                              }}
                            >Rotate token</button>
                            <button className="btn small ghost danger" onClick={() => remove(c)}>Revoke</button>
                          </div>
                        )}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
            {me?.is_admin && <NewClient onCreated={(client, token) => { setClients((cs) => [...(cs ?? []), client]); setIssued({ client, token }); }} />}
            {issued && <IssuedToken issued={issued} onDone={() => setIssued(null)} />}
            {me?.is_admin && <NewDomain onCreated={() => reloadGraph()} />}
            {rotationTarget && <RotateClient client={rotationTarget} onClose={() => setRotationTarget(null)} />}
          </div>
        </div>
      </div>
    </div>
  );
}

type Issued = { client: Client; token: string };

/** The stdio config every MCP client accepts. The token travels in RECALLOS_MCP_TOKEN, never as an argument. */
export function mcpConfig(hubUrl: string, token: string) {
  return JSON.stringify({
    mcpServers: {
      recallos: { command: "recallos-mcp", args: ["stdio"], env: { RECALLOS_HUB_URL: hubUrl, RECALLOS_MCP_TOKEN: token } },
    },
  }, null, 2);
}

function IssuedToken({ issued, onDone }: { issued: Issued; onDone: () => void }) {
  const domains = useStore((s) => s.domains);
  const url = useStore((s) => s.conn.url);
  const toast = useStore((s) => s.toast);
  const { client, token } = issued;
  const hubUrl = url ?? "https://your-hub.example";
  const config = mcpConfig(hubUrl, token);
  const reads = client.allowed_domains.map((id) => domains.find((d) => d.id === id)?.display_name ?? id);
  const writes = POLICIES.find((p) => p.id === client.write_policy)?.hint ?? "";
  const copy = (text: string, what: string) =>
    navigator.clipboard.writeText(text).then(
      () => toast(`${what} copied`, "success"),
      () => toast("Couldn't reach the clipboard. Select the text and copy it.", "error"),
    );
  return (
    <section className="new-client issued" aria-labelledby="issued-title">
      <h3 id="issued-title">Token for {client.name}</h3>
      <p className="muted">Copy it now. The hub stores only a hash, so it won't be shown again.</p>
      <div className="token-box">
        <code>{token}</code>
        <button className="btn small" onClick={() => copy(token, "Token")}>Copy</button>
      </div>
      <h4>Add RecallOS to {client.name}</h4>
      <p className="muted">
        Paste this into the app's MCP servers config, such as <span className="mono">.mcp.json</span> for Claude Code
        or <span className="mono">claude_desktop_config.json</span>. Extract the MCP ZIP for your platform from the RecallOS release and set <span className="mono">command</span> to the executable’s full path.
      </p>
      <div className="token-box config-box">
        <pre>{config}</pre>
        <button className="btn small" onClick={() => copy(config, "MCP config")}>Copy config</button>
      </div>
      <p className="scope-line">
        This token reads {reads.length ? reads.join(", ") : "no domains"}. {writes}
        {url?.startsWith("http://") && !/^http:\/\/(127\.0\.0\.1|localhost|\[::1\])/.test(url) ? " Remote hubs need an HTTPS address." : ""}
      </p>
      <button className="btn small" onClick={onDone}>I've saved it</button>
    </section>
  );
}

type Rotation =
  | { kind: "confirm"; error?: string }
  | { kind: "rotating" }
  | { kind: "issued"; token: string };

function RotateClient({ client, onClose }: { client: Client; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const copy = useRef<HTMLButtonElement>(null);
  const [rotation, setRotation] = useState<Rotation>({ kind: "confirm" });
  const [copyStatus, setCopyStatus] = useState("");
  const busy = rotation.kind === "rotating";

  useLayoutEffect(() => {
    if (dialog.current && !dialog.current.open) {
      dialog.current.showModal();
      cancel.current?.focus();
    }
  }, []);

  useLayoutEffect(() => {
    if (rotation.kind === "issued") copy.current?.focus();
  }, [rotation.kind]);

  function dismiss() {
    if (busy) return;
    dialog.current?.close();
    onClose();
  }

  async function rotate() {
    if (rotation.kind !== "confirm") return;
    setRotation({ kind: "rotating" });
    try {
      const { token } = await services.hub.rotateClient(client.id);
      setRotation({ kind: "issued", token });
    } catch (error) {
      setRotation({ kind: "confirm", error: errText(error) });
    }
  }

  return (
    <dialog
      ref={dialog}
      className="modal credential-dialog"
      aria-labelledby="rotate-title"
      aria-describedby="rotate-description"
      onCancel={(event) => {
        event.preventDefault();
        dismiss();
      }}
      onKeyDown={(event) => event.stopPropagation()}
    >
      {rotation.kind === "issued" ? (
        <>
          <h2 id="rotate-title">New token for {client.name}</h2>
          <p id="rotate-description">Copy the new hub token before closing. It is shown only once.</p>
          <div className="token-box">
            <code>{rotation.token}</code>
            <button
              ref={copy}
              className="btn small"
              onClick={async () => {
                try {
                  await navigator.clipboard.writeText(rotation.token);
                  setCopyStatus("Token copied");
                } catch {
                  setCopyStatus("Couldn't copy the token. Select it and copy it manually.");
                }
              }}
            >Copy token</button>
          </div>
          {copyStatus && <p role="status">{copyStatus}</p>}
          <ul className="steps">
            <li>
              <strong>Connector worker.</strong> Stop each worker using this token. If the config sets <code>credential_key_file</code>,
              use <code>credential-import</code> with private standard input to replace the credential at <code>hub_token_file</code>.
              Otherwise, update the private token file at that path. Restart the worker and check Connectors for its next check-in.
            </li>
            <li>
              <strong>MCP adapter.</strong> For stdio, update <code>RECALLOS_MCP_TOKEN</code> in the app's MCP config and restart the adapter or its host app.
              For HTTP, update the client's bearer token and restart any process that caches it.
            </li>
          </ul>
          <p>Keep the token out of command arguments and logs.</p>
          <div className="actions">
            <button className="btn primary" onClick={dismiss}>Done</button>
          </div>
        </>
      ) : (
        <>
          <h2 id="rotate-title">Rotate token for {client.name}?</h2>
          <p id="rotate-description">The current token stops working immediately. {client.name} keeps its permissions and access history.</p>
          <ul className="steps">
            <li>
              <strong>Connector worker.</strong> Find <code>hub_token_file</code> in the worker config and make sure you can stop and restart each worker using this token.
            </li>
            <li>
              <strong>MCP adapter.</strong> Find <code>RECALLOS_MCP_TOKEN</code> in the stdio config or the HTTP client's bearer setting.
              Make sure you can restart any process that caches the token.
            </li>
          </ul>
          {rotation.kind === "confirm" && rotation.error && <p className="form-error" role="alert">{rotation.error}</p>}
          <div className="actions">
            <button ref={cancel} className="btn" aria-disabled={busy} onClick={dismiss}>Cancel</button>
            <button className="btn danger" aria-disabled={busy} onClick={rotate}>{busy ? "Rotating…" : "Rotate token"}</button>
          </div>
        </>
      )}
    </dialog>
  );
}

function NewClient({ onCreated }: { onCreated: (c: Client, token: string) => void }) {
  const domains = useStore((s) => s.domains);
  const toast = useStore((s) => s.toast);
  const [name, setName] = useState("");
  const [allowed, setAllowed] = useState<string[]>([]);
  const [policy, setPolicy] = useState<WritePolicy>("none");
  const [busy, setBusy] = useState(false);
  return (
    <form
      className="new-client"
      onSubmit={async (e) => {
        e.preventDefault();
        setBusy(true);
        try {
          const res = await services.hub.createClient({ name: name.trim(), allowed_domains: allowed, write_policy: policy });
          onCreated(res.client, res.token);
          setName("");
          setAllowed([]);
          setPolicy("none");
        } catch (err) {
          toast(errText(err), "error");
        } finally {
          setBusy(false);
        }
      }}
    >
      <h3>Connect a new AI app</h3>
      <div className="form-row">
        <label htmlFor="nc-name">Name</label>
        <input id="nc-name" className="field" placeholder="claude-desktop" value={name} onChange={(e) => setName(e.target.value)} required />
      </div>
      <div className="form-row">
        <label>Can read</label>
        <div className="inline">
          {domains.map((d) => (
            <label key={d.id} className="check">
              <input type="checkbox" checked={allowed.includes(d.id)} onChange={(e) => setAllowed(e.target.checked ? [...allowed, d.id] : allowed.filter((x) => x !== d.id))} />
              <span className="dot" style={{ "--c": d.color } as React.CSSProperties} />
              {d.display_name}
            </label>
          ))}
        </div>
      </div>
      <div className="form-row">
        <label>Can change</label>
        <div className="seg" role="group" aria-label="Write access">
          {POLICIES.map((p) => (
            <button type="button" key={p.id} aria-pressed={policy === p.id} onClick={() => setPolicy(p.id)} title={p.hint}>{p.label}</button>
          ))}
        </div>
        <span className="muted" style={{ fontSize: 12.5 }}>{POLICIES.find((p) => p.id === policy)?.hint}</span>
      </div>
      <button className="btn primary" disabled={busy || !name.trim() || !allowed.length}>{busy ? "Creating…" : "Create token"}</button>
    </form>
  );
}

function NewDomain({ onCreated }: { onCreated: () => void }) {
  const toast = useStore((s) => s.toast);
  const [name, setName] = useState("");
  const [color, setColor] = useState("#9b8cff");
  const [aiReadable, setAiReadable] = useState(false);
  const id = name.trim().toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
  return (
    <form
      className="new-client"
      onSubmit={async (e) => {
        e.preventDefault();
        try {
          await services.hub.createDomain({ id, display_name: name.trim(), color, default_ai_readable: aiReadable });
          toast(`${name.trim()} domain added`, "success");
          setName("");
          onCreated();
        } catch (err) {
          toast(errText(err), "error");
        }
      }}
    >
      <h3>Add a domain</h3>
      <p className="muted" style={{ margin: "0 0 10px", fontSize: 13.5 }}>Domains keep parts of your life apart, like a part-time job or a club.</p>
      <div className="inline">
        <input className="field" style={{ width: 200 }} placeholder="Work" value={name} onChange={(e) => setName(e.target.value)} aria-label="Domain name" />
        <input type="color" value={color} onChange={(e) => setColor(e.target.value)} aria-label="Domain colour" style={{ width: 36, height: 32, border: 0, background: "none" }} />
        <label className="check"><input type="checkbox" checked={aiReadable} onChange={(e) => setAiReadable(e.target.checked)} /> Readable by AI apps by default</label>
        <button className="btn small" disabled={!id}>Add domain</button>
      </div>
    </form>
  );
}

/** Right dock in AI & Access: every request any client makes, as it happens. */
export function AccessDock() {
  const mode = useStore((s) => s.mode);
  const [clients, setClients] = useState<Client[]>([]);
  useEffect(() => {
    services.hub.clients().then(setClients, () => setClients([]));
    const t = setInterval(() => services.hub.clients().then(setClients, () => {}), 15000);
    return () => clearInterval(t);
  }, [mode]);
  return <AccessLog clients={clients} />;
}

function AccessLog({ clients }: { clients: Client[] }) {
  const domains = useStore((s) => s.domains);
  const me = useStore((s) => s.me);
  const mode = useStore((s) => s.mode);
  const [events, setEvents] = useState<AccessEvent[]>([]);
  const [hideSelf, setHideSelf] = useState(true);
  const [paused, setPaused] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const seen = useRef<Set<string>>(new Set());
  const first = useRef(true);
  const [fresh, setFresh] = useState<Set<string>>(new Set());

  useEffect(() => {
    if (paused) return;
    let live = true;
    const tick = async () => {
      try {
        const ev = await services.hub.audit(150);
        if (!live) return;
        const newIds = ev.filter((e) => !seen.current.has(e.id)).map((e) => e.id);
        ev.forEach((e) => seen.current.add(e.id));
        setFresh(first.current ? new Set() : new Set(newIds));
        first.current = false;
        setEvents(ev);
        setError(null);
      } catch (e) {
        if (live) setError(errText(e));
      }
    };
    void tick();
    const t = setInterval(tick, 3000);
    return () => {
      live = false;
      clearInterval(t);
    };
  }, [paused, mode]);

  const names = new Map(clients.map((c) => [c.id, c.name]));
  const shown = events.filter((e) => !(hideSelf && e.client_id === me?.id)).slice(0, 80);
  return (
    <aside className="dock log" aria-label="Live access log">
      <header>
        <h3>Live access</h3>
        <label className="check" style={{ fontSize: 12.5 }}>
          <input type="checkbox" checked={hideSelf} onChange={(e) => setHideSelf(e.target.checked)} /> Hide this device
        </label>
        <button className="btn small ghost" onClick={() => setPaused(!paused)}>{paused ? "Resume" : "Pause"}</button>
      </header>
      {error && <p className="form-error" style={{ padding: "8px 14px", margin: 0 }}>{error}</p>}
      <ol aria-live="polite">
        {shown.length === 0 && <li className="muted">No requests yet. When an AI app queries your graph it shows up here.</li>}
        {shown.map((e) => {
          const denied = e.status >= 400;
          return (
            <li key={e.id} className={`${denied ? "denied" : ""} ${fresh.has(e.id) ? "fresh" : ""}`}>
              <div className="line1">
                <span className="who">{names.get(e.client_id) ?? e.client_id}</span>
                <span className="mono muted">{e.tool_or_endpoint}</span>
                <span className="status-code">{e.status}</span>
                <span className="when">{ago(e.timestamp)}</span>
              </div>
              <div className="inline" style={{ gap: 6 }}>
                {e.domains_accessed.map((d) => (
                  <span key={d} className="chip domain" style={{ "--c": domainColor(domains, d) } as React.CSSProperties}>{domains.find((x) => x.id === d)?.display_name ?? d}</span>
                ))}
                <span className="muted">
                  {outcome(e)}
                </span>
              </div>
            </li>
          );
        })}
      </ol>
    </aside>
  );
}
