import { useEffect, useState } from "react";
import type { ConnectorStatus } from "../../api/types";
import { isTauri, openExternal, watches, type Watcher } from "../../api/native";
import { errText, services, useStore } from "../../state/store";
import { ago } from "../../lib/format";

type Where = "pi" | "device";
type Entry = { id: string; name: string; glyph: string; color: string; where: Where; desc: string; auth: string; reauth?: "microsoft" | "key" | "oauth" | "folder" };

const CATALOG: Entry[] = [
  { id: "organato", name: "Organato", glyph: "Or", color: "#4b6bdc", where: "pi", desc: "Subjects, assignments and attached task briefs.", auth: "API key", reauth: "key" },
  { id: "canvas", name: "Canvas", glyph: "Ca", color: "#c8463d", where: "pi", desc: "Courses, teachers, modules, assignments and grades.", auth: "API key", reauth: "key" },
  { id: "outlook", name: "School Outlook", glyph: "Ol", color: "#1f6fc9", where: "pi", desc: "Mail, teachers' messages, calendar and attachments.", auth: "Browser session on the Pi", reauth: "microsoft" },
  { id: "onenote", name: "School OneNote", glyph: "On", color: "#7b3fb8", where: "pi", desc: "Notebooks, sections and pages, including printouts.", auth: "Browser session on the Pi", reauth: "microsoft" },
  { id: "gdrive", name: "Google Drive", glyph: "Dr", color: "#2f9e5b", where: "pi", desc: "Docs, Sheets, Slides and PDFs with folder rules.", auth: "Google sign-in", reauth: "oauth" },
  { id: "gmail", name: "Gmail", glyph: "Gm", color: "#d3473b", where: "pi", desc: "Personal threads unless a rule says otherwise.", auth: "Google sign-in", reauth: "oauth" },
  { id: "gcal", name: "Google Calendar", glyph: "Ca", color: "#3b7bea", where: "pi", desc: "Events and the family calendar.", auth: "Google sign-in", reauth: "oauth" },
  { id: "github", name: "GitHub", glyph: "Gh", color: "#3a3f55", where: "pi", desc: "Repositories, READMEs, releases, issues and PRs.", auth: "Token", reauth: "key" },
  { id: "claude", name: "Claude", glyph: "Cl", color: "#8a6a4a", where: "pi", desc: "Conversation exports turned into project notes.", auth: "Export folder", reauth: "folder" },
  { id: "breezer", name: "Breezer", glyph: "Br", color: "#2c4ea8", where: "pi", desc: "Bookmarks and saved research pages.", auth: "Opt-in from Breezer" },
  { id: "local_fs", name: "Files on this device", glyph: "Fi", color: "#46506f", where: "device", desc: "Watched folders on your Mac or Windows PC.", auth: "Folder access", reauth: "folder" },
];

const STATUS_TEXT = { connected: "Syncing", needs_reauth: "Sign in again", error: "Error", none: "Not set up" } as const;
const IGNORES = ["**/.git/**", "**/node_modules/**", "**/target/**", "**/build/**", "**/.next/**", "**/.DS_Store", "files over 2 MB"];

export function ConnectorsView() {
  const domains = useStore((s) => s.domains);
  const mode = useStore((s) => s.mode);
  const toast = useStore((s) => s.toast);
  const [statuses, setStatuses] = useState<ConnectorStatus[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<string | null>(null);
  const [signIn, setSignIn] = useState<Entry | null>(null);

  const load = () =>
    services.hub.connectors().then(
      (c) => {
        setStatuses(c);
        setError(null);
      },
      (e) => setError(errText(e)),
    );
  useEffect(() => {
    void load();
    const t = setInterval(load, 20000);
    return () => clearInterval(t);
  }, [mode]);

  const byId = new Map((statuses ?? []).map((s) => [s.connector, s]));
  const setDomain = async (entry: Entry, st: ConnectorStatus, domain_id: string) => {
    try {
      const next = await services.hub.putConnector(entry.id, { domain_id, status: st.status, message: st.message });
      setStatuses((ss) => (ss ?? []).map((s) => (s.connector === entry.id ? next : s)));
      toast(`${entry.name} now files new items under ${domains.find((d) => d.id === domain_id)?.display_name}`, "success");
    } catch (e) {
      toast(errText(e), "error");
    }
  };

  const groups: { where: Where; title: string; sub: string }[] = [
    { where: "pi", title: "Runs on your Pi hub", sub: "Always on, even when your laptop is closed." },
    { where: "device", title: "Runs on this device", sub: "Only while RecallOS is open or in the menu bar." },
  ];
  const attention = (statuses ?? []).filter((s) => s.status !== "connected").length;

  return (
    <div className="view">
      <div className="page">
        <div className="page-head">
          <div className="grow">
            <h1>Connectors</h1>
            <p>
              Where RecallOS learns from. Each source files new items into a default domain; edits you make in Chat or Tree stay locked when the
              source syncs again.
            </p>
          </div>
          <span className="muted">{statuses ? (attention ? `${attention} need${attention === 1 ? "s" : ""} attention` : "All sources healthy") : ""}</span>
        </div>
        {error && <p className="form-error">Couldn't load connector status: {error}</p>}
        {groups.map((g) => (
          <section key={g.where}>
            <div className="group-title">
              <h2>{g.title}</h2>
              <span>{g.sub}</span>
            </div>
            <div className="conn-list">
              {CATALOG.filter((c) => c.where === g.where).map((entry) => {
                const st = byId.get(entry.id);
                const s = st?.status ?? "none";
                const isOpen = open === entry.id;
                return (
                  <ConnectorRow key={entry.id} entry={entry} st={st} s={s} open={isOpen} onToggle={() => setOpen(isOpen ? null : entry.id)} onSignIn={() => setSignIn(entry)} onDomain={(d) => st && setDomain(entry, st, d)} />
                );
              })}
            </div>
          </section>
        ))}
      </div>
      {signIn && <SignInModal entry={signIn} status={byId.get(signIn.id)} onClose={() => setSignIn(null)} onDone={load} />}
    </div>
  );
}

function ConnectorRow(p: { entry: Entry; st?: ConnectorStatus; s: keyof typeof STATUS_TEXT; open: boolean; onToggle: () => void; onSignIn: () => void; onDomain: (d: string) => void }) {
  const domains = useStore((s) => s.domains);
  const { entry, st, s } = p;
  return (
    <>
      <div className="conn-row">
        <div className="conn-glyph" style={{ "--g": entry.color } as React.CSSProperties} aria-hidden="true">{entry.glyph}</div>
        <div>
          <div className="conn-name">{entry.name}</div>
          <div className="conn-desc">{entry.desc}</div>
        </div>
        <div>
          <span className="status" data-s={s}><span className="dot" />{STATUS_TEXT[s]}</span>
          {st && <div className="conn-msg">{st.message ? `${st.message}. ` : ""}Updated {ago(st.updated_at)}</div>}
          {!st && <div className="conn-msg">{entry.auth}</div>}
        </div>
        <div>
          {st ? (
            <select className="field" value={st.domain_id} onChange={(e) => p.onDomain(e.target.value)} aria-label={`Default domain for ${entry.name}`}>
              {domains.map((d) => <option key={d.id} value={d.id}>Files to {d.display_name}</option>)}
            </select>
          ) : <span className="muted" style={{ fontSize: 13 }}>No domain yet</span>}
        </div>
        <div className="conn-actions">
          {s === "needs_reauth" && entry.reauth === "microsoft" && <button className="btn primary" onClick={p.onSignIn}>Sign in to School Microsoft</button>}
          {s !== "needs_reauth" && entry.reauth === "microsoft" && st && <button className="btn" onClick={p.onSignIn}>Session</button>}
          <button className="btn ghost" onClick={p.onToggle} aria-expanded={p.open}>{p.open ? "Hide" : "Details"}</button>
        </div>
      </div>
      {p.open && <ConnectorDetail entry={entry} st={st} />}
    </>
  );
}

function ConnectorDetail({ entry, st }: { entry: Entry; st?: ConnectorStatus }) {
  return (
    <div className="conn-detail">
      <div className="grid">
        <div>
          <h4>How it connects</h4>
          <p style={{ margin: 0 }}>{entry.auth}. {entry.where === "pi" ? "Credentials are encrypted on the Pi and never sent to this device." : "Files are read here and uploaded to your hub."}</p>
          {st?.status === "error" && <p className="form-error" style={{ marginTop: 8 }}>{st.message ?? "The last sync failed."} Fix this on the hub, then the next sync clears the error.</p>}
          {!st && <p className="muted" style={{ marginTop: 8 }}>Set this source up on your hub. It appears here once it reports a status.</p>}
        </div>
        {entry.id === "local_fs" ? <Watchers /> : (
          <div>
            <h4>What it reads</h4>
            <p style={{ margin: 0 }}>{entry.desc}</p>
          </div>
        )}
      </div>
    </div>
  );
}

function Watchers() {
  const domains = useStore((s) => s.domains);
  const mode = useStore((s) => s.mode);
  const toast = useStore((s) => s.toast);
  const native = isTauri() && mode === "live";
  const [list, setList] = useState<Watcher[]>(() =>
    native ? [] : [
      { id: "w1", path: "~/Documents/School", domainId: "school", maxBytes: 2 << 20, lastError: null },
      { id: "w2", path: "~/code", domainId: "projects", maxBytes: 2 << 20, lastError: null },
    ],
  );
  const [domain, setDomain] = useState(domains[0]?.id ?? "school");

  useEffect(() => {
    if (native) watches.list().then(setList, (e) => toast(errText(e), "error"));
  }, [native, toast]);

  const add = async () => {
    if (!native) return toast("Folder watching runs in the desktop app once a hub is connected.");
    try {
      const w = await watches.start(domain);
      if (w) setList((l) => [...l, w]);
    } catch (e) {
      toast(errText(e), "error");
    }
  };
  const stop = async (id: string) => {
    if (!native) return setList((l) => l.filter((w) => w.id !== id));
    try {
      await watches.stop(id);
      setList((l) => l.filter((w) => w.id !== id));
    } catch (e) {
      toast(errText(e), "error");
    }
  };

  return (
    <div>
      <h4>Watched folders</h4>
      {list.length === 0 && <p className="muted" style={{ margin: "0 0 8px" }}>No folders yet.</p>}
      {list.map((w) => (
        <div className="watch-row" key={w.id}>
          <span className="p mono" title={w.path}>{w.path}</span>
          <span className="chip">{domains.find((d) => d.id === w.domainId)?.display_name ?? w.domainId}</span>
          <button className="btn small ghost" onClick={() => stop(w.id)}>Stop</button>
          {w.lastError && <span className="form-error" style={{ margin: 0 }}>{w.lastError}</span>}
        </div>
      ))}
      <div className="inline" style={{ marginTop: 10 }}>
        <select className="field" style={{ width: "auto" }} value={domain} onChange={(e) => setDomain(e.target.value)} aria-label="Domain for new folder">
          {domains.map((d) => <option key={d.id} value={d.id}>{d.display_name}</option>)}
        </select>
        <button className="btn small" onClick={add}>Choose folder…</button>
      </div>
      <h4 style={{ marginTop: 14 }}>Always skipped</h4>
      <div className="globs">{IGNORES.map((g) => <span className="chip mono" key={g}>{g}</span>)}</div>
    </div>
  );
}

const PI_PORT = 16081;
const remember = (k: string, v?: string) => {
  try {
    if (v === undefined) return localStorage.getItem(`recallos.${k}`) ?? "";
    localStorage.setItem(`recallos.${k}`, v);
  } catch {
    /* storage unavailable */
  }
  return v ?? "";
};

/** docs/pi-interactive.md#desktop-connectors-contract: SSH tunnel + isolated Chromium on the Pi. */
function SignInModal({ entry, status, onClose, onDone }: { entry: Entry; status?: ConnectorStatus; onClose: () => void; onDone: () => void }) {
  const mode = useStore((s) => s.mode);
  const toast = useStore((s) => s.toast);
  const [user, setUser] = useState(() => remember("piUser"));
  const [host, setHost] = useState(() => remember("piHost"));
  const [port, setPort] = useState(() => remember("piLocalPort") || String(PI_PORT));
  const [checking, setChecking] = useState(false);
  const [lastCheck, setLastCheck] = useState<string | null>(null);

  useEffect(() => {
    const k = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", k);
    return () => window.removeEventListener("keydown", k);
  }, [onClose]);

  const localPort = /^\d{2,5}$/.test(port) ? port : String(PI_PORT);
  const command = `ssh -t -o ExitOnForwardFailure=yes -o ServerAliveInterval=15 -o ServerAliveCountMax=3 -L 127.0.0.1:${localPort}:127.0.0.1:${PI_PORT} ${user.trim() || "PI_USER"}@${host.trim() || "PI_TAILSCALE_HOST"} ~/.local/bin/recallos-pi-interactive open`;
  const viewer = `http://127.0.0.1:${localPort}/vnc.html`;
  const ready = !!user.trim() && !!host.trim();

  const copy = (text: string, what: string) =>
    navigator.clipboard.writeText(text).then(
      () => toast(`${what} copied`, "success"),
      () => toast("Couldn't reach the clipboard. Select the text and copy it.", "error"),
    );

  const check = async () => {
    setChecking(true);
    try {
      if (mode === "demo" && status) {
        // Demo only: stands in for the Pi's next successful import reporting back.
        await services.hub.putConnector(entry.id, { domain_id: status.domain_id, status: "connected", message: "Imported after sign-in" });
      }
      const now = (await services.hub.connectors()).find((c) => c.connector === entry.id);
      if (now?.status === "connected") {
        toast(`${entry.name} imported successfully`, "success");
        onDone();
        onClose();
      } else setLastCheck(now?.message ? `Still waiting: ${now.message}` : "No successful import yet. The status changes after the next Outlook or OneNote request works.");
    } catch (e) {
      toast(errText(e), "error");
    } finally {
      setChecking(false);
    }
  };

  return (
    <div className="scrim" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal wide" role="dialog" aria-modal="true" aria-labelledby="signin-title">
        <h2 id="signin-title">Sign in to School Microsoft</h2>
        <p className="muted" style={{ margin: 0 }}>
          Your school blocks third-party apps, so Outlook and OneNote are read by a private browser on your Pi. You sign in there yourself; your
          password and MFA never pass through RecallOS.
        </p>
        <div className="inline" style={{ marginTop: 16 }}>
          <div className="form-row" style={{ flex: 1, minWidth: 140, margin: 0 }}>
            <label htmlFor="pi-user">Pi username</label>
            <input id="pi-user" className="field mono" placeholder="pi" value={user} onChange={(e) => setUser(remember("piUser", e.target.value))} />
          </div>
          <div className="form-row" style={{ flex: 2, minWidth: 200, margin: 0 }}>
            <label htmlFor="pi-host">Tailscale host</label>
            <input id="pi-host" className="field mono" placeholder="recallos-pi.tailnet.ts.net" value={host} onChange={(e) => setHost(remember("piHost", e.target.value))} />
          </div>
          <div className="form-row" style={{ width: 96, margin: 0 }}>
            <label htmlFor="pi-port">Local port</label>
            <input id="pi-port" className="field mono" inputMode="numeric" value={port} onChange={(e) => setPort(remember("piLocalPort", e.target.value))} />
          </div>
        </div>
        <ol className="steps">
          <li>
            Run this in Terminal. It opens a tunnel to the Pi, asks you to unlock the vault, and prints a one-time viewer code.
            <div className="token-box" style={{ borderColor: "var(--line)" }}>
              <code>{command}</code>
              <button className="btn small" disabled={!ready} onClick={() => copy(command, "Command")}>Copy</button>
            </div>
          </li>
          <li>
            With the tunnel running, open the browser workspace and enter the viewer code.
            <div className="inline" style={{ marginTop: 8 }}>
              <button className="btn" disabled={!ready} onClick={() => openExternal(viewer)}>Open browser workspace</button>
              <button className="btn ghost small" onClick={() => copy(viewer, "Address")}>Copy address</button>
              <span className="mono muted" style={{ fontSize: 12.5 }}>{viewer}</span>
            </div>
          </li>
          <li>Sign in with your school account and finish MFA in that browser. Press Ctrl+C in Terminal when you're done to lock the workspace.</li>
        </ol>
        <p className="muted" style={{ fontSize: 13 }}>
          If port {PI_PORT} is busy on this computer, change the local port. The Pi side stays {PI_PORT}. Use the same steps whenever Microsoft
          asks you to sign in again.
        </p>
        {lastCheck && <p className="form-error">{lastCheck}</p>}
        <div className="actions">
          <button className="btn ghost" onClick={onClose}>Close</button>
          <button className="btn primary" onClick={check} disabled={checking}>{checking ? "Checking…" : "Check sync status"}</button>
        </div>
      </div>
    </div>
  );
}
