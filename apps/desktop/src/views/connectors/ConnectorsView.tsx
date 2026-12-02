import { useCallback, useEffect, useRef, useState } from "react";
import type { ConnectorOverview, ConnectorStatus, ConnectorWorker } from "../../api/types";
import { isTauri, openPiViewer, watches, type Watcher } from "../../api/native";
import { errText, services, useStore } from "../../state/store";
import { ago } from "../../lib/format";

type Where = "pi" | "device";
type Entry = { id: string; name: string; glyph: string; color: string; where: Where; desc: string; auth: string; reauth?: "microsoft" | "key" | "oauth" | "folder" };

const CATALOG: Entry[] = [
  { id: "organato", name: "Organato", glyph: "Or", color: "#4b6bdc", where: "pi", desc: "Subjects, assignments and attached task briefs.", auth: "API key", reauth: "key" },
  { id: "canvas", name: "Canvas", glyph: "Ca", color: "#c8463d", where: "pi", desc: "Courses, teachers, modules, assignments and grades.", auth: "API key", reauth: "key" },
  { id: "outlook", name: "School Outlook", glyph: "Ol", color: "#1f6fc9", where: "pi", desc: "Mail, teachers' messages, calendar and attachments.", auth: "Approved Microsoft Graph access or an export from the Pi browser", reauth: "microsoft" },
  { id: "onenote", name: "School OneNote", glyph: "On", color: "#7b3fb8", where: "pi", desc: "Notebooks, sections and pages, including printouts.", auth: "Approved Microsoft Graph access or an export from the Pi browser", reauth: "microsoft" },
  { id: "gdrive", name: "Google Drive", glyph: "Dr", color: "#2f9e5b", where: "pi", desc: "Docs, Sheets, Slides and PDFs with folder rules.", auth: "Google sign-in", reauth: "oauth" },
  { id: "gmail", name: "Gmail", glyph: "Gm", color: "#d3473b", where: "pi", desc: "Email threads and message bodies.", auth: "Google sign-in", reauth: "oauth" },
  { id: "gcal", name: "Google Calendar", glyph: "Ca", color: "#3b7bea", where: "pi", desc: "Events from your primary calendar.", auth: "Google sign-in", reauth: "oauth" },
  { id: "github", name: "GitHub", glyph: "Gh", color: "#3a3f55", where: "pi", desc: "Repositories, READMEs, releases, issues and PRs.", auth: "Token", reauth: "key" },
  { id: "claude", name: "Claude", glyph: "Cl", color: "#8a6a4a", where: "pi", desc: "Conversation exports turned into project notes.", auth: "Conversation export", reauth: "folder" },
  { id: "breezer", name: "Breezer", glyph: "Br", color: "#2c4ea8", where: "pi", desc: "Bookmarks from an exported HTML file.", auth: "Bookmark export" },
  { id: "local_fs", name: "Files on this device", glyph: "Fi", color: "#46506f", where: "device", desc: "Watched folders on your Mac or Windows PC.", auth: "Folder access", reauth: "folder" },
];

const STATUS_TEXT = { connected: "Succeeded", needs_reauth: "Authorization needed", error: "Failed" } as const;
const IGNORES = ["**/.git/**", "**/node_modules/**", "**/target/**", "**/build/**", "**/.next/**", "**/.DS_Store", "files over 2 MB"];

type Instance =
  | { kind: "worker"; worker: ConnectorWorker }
  | { kind: "legacy"; status: ConnectorStatus }
  | { kind: "unconfigured" };

export function ConnectorsView() {
  const mode = useStore((s) => s.mode);
  const offline = useStore((s) => s.offline);
  const hubUrl = useStore((s) => s.conn.url);
  const clientId = useStore((s) => s.me?.id);
  const [overview, setOverview] = useState<ConnectorOverview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<string | null>(null);
  const [signIn, setSignIn] = useState<Entry | null>(null);
  const requestVersion = useRef(0);

  const load = useCallback(async () => {
    const version = ++requestVersion.current;
    try {
      const next = await services.hub.connectorOverview();
      if (version !== requestVersion.current) return;
      setOverview(next);
      setError(null);
    } catch (e) {
      if (version === requestVersion.current) setError(errText(e));
    }
  }, []);

  useEffect(() => {
    setOverview(null);
    setError(null);
    setOpen(null);
    setSignIn(null);
    void load();
    const timer = setInterval(load, 5000);
    return () => {
      requestVersion.current += 1;
      clearInterval(timer);
    };
  }, [load, mode, hubUrl, clientId]);

  const groups: { where: Where; title: string }[] = [
    { where: "pi", title: "Network sources and exports" },
    { where: "device", title: "Files" },
  ];
  const stale = offline || !!error;
  const instances = (entry: Entry): Instance[] => {
    const workers = (overview?.workers ?? []).filter((worker) => worker.connector === entry.id);
    const legacy = (overview?.connectors ?? []).filter((status) => status.connector === entry.id);
    if (workers.length > 0) return workers.map((worker) => ({ kind: "worker", worker }));
    if (legacy.length > 0) return legacy.map((status) => ({ kind: "legacy", status }));
    return [{ kind: "unconfigured" }];
  };

  return (
    <div className="view">
      <div className="page">
        <div className="page-head">
          <div className="grow">
            <h1>Connectors</h1>
            <p>Choose where each worker files new items. Previously imported items keep their domain.</p>
          </div>
        </div>
        {mode === "demo" && <p className="muted">Sample activity. Connect a hub to manage its workers.</p>}
        {stale && <p className="form-error" role="status">{error ?? "Hub offline. Showing cached connector activity."}</p>}
        {groups.map((g) => (
          <section key={g.where}>
            <div className="group-title"><h2>{g.title}</h2></div>
            <div className="conn-list">
              {CATALOG.filter((entry) => entry.where === g.where).flatMap((entry) => instances(entry).map((instance) => {
                const id = instance.kind === "worker" ? instance.worker.device
                  : instance.kind === "legacy" ? instance.status.domain_id : "";
                const key = `${entry.id}/${instance.kind}/${id}`;
                return (
                  <ConnectorRow
                    key={key} entry={entry} instance={instance}
                    setupState={overview ? "No worker reported" : stale ? "Status unavailable" : "Checking…"}
                    readOnly={stale || mode !== "live"} open={open === key}
                    onToggle={() => setOpen(open === key ? null : key)}
                    onSignIn={() => setSignIn(entry)} refresh={load}
                  />
                );
              }))}
            </div>
          </section>
        ))}
      </div>
      {signIn && <SignInModal entry={signIn} onClose={() => setSignIn(null)} />}
    </div>
  );
}

function ConnectorRow({ entry, instance, setupState, readOnly, open, onToggle, onSignIn, refresh }: {
  entry: Entry;
  instance: Instance;
  setupState: string;
  readOnly: boolean;
  open: boolean;
  onToggle: () => void;
  onSignIn: () => void;
  refresh: () => Promise<void>;
}) {
  const domains = useStore((s) => s.domains);
  const toast = useStore((s) => s.toast);
  const [busy, setBusy] = useState(false);
  const worker = instance.kind === "worker" ? instance.worker : undefined;
  const legacy = instance.kind === "legacy" ? instance.status : undefined;
  const last = worker?.last_run;
  const state = last?.status ?? legacy?.status;
  const domainName = (id: string) => domains.find((domain) => domain.id === id)?.display_name ?? id;
  const canManage = !!worker?.available_domains.length && !readOnly;
  const queuedOrRunning = worker?.activity === "queued" || worker?.activity === "running";
  const activity = worker && !worker.worker_authorized ? "Worker permissions needed"
    : worker?.activity === "running" ? "Running"
    : worker?.activity === "queued" ? "Queued"
    : worker?.activity === "expired" ? "Sync request expired"
    : worker?.continuous ? worker.online ? "Online" : "Worker offline"
    : worker ? "One-time import" : legacy ? "Status report" : setupState;
  const tone = worker?.continuous && !worker.online ? "none" : state ?? "none";

  const update = async (domain?: string) => {
    if (!worker || busy) return;
    setBusy(true);
    try {
      if (domain !== undefined) {
        await services.hub.setConnectorDomain(worker, domain);
        toast(`Default for new items saved to ${domainName(domain)}`, "success");
      } else {
        await services.hub.requestConnectorSync(worker);
        toast(`Sync queued for ${worker.device}`);
      }
    } catch (e) {
      toast(errText(e), "error");
    } finally {
      await refresh();
      setBusy(false);
    }
  };

  return (
    <>
      <div className="conn-row">
        <div className="conn-glyph" style={{ "--g": entry.color } as React.CSSProperties} aria-hidden="true">{entry.glyph}</div>
        <div>
          <div className="conn-name">{entry.name}</div>
          <div className="conn-desc">{worker?.device ?? entry.desc}</div>
        </div>
        <div>
          <span className="status" data-s={tone}><span className="dot" />{activity}</span>
          {last && <div className="conn-msg" title={new Date(last.finished_at).toLocaleString()}>Last run {ago(last.finished_at)}. {STATUS_TEXT[last.status]}.</div>}
          {last?.message && <div className="conn-msg">{last.message}</div>}
          {worker && !last && <div className="conn-msg">No completed run yet</div>}
          {legacy && <div className="conn-msg">{STATUS_TEXT[legacy.status]}. Reported {ago(legacy.updated_at)}.{legacy.message ? ` ${legacy.message}` : ""}</div>}
        </div>
        <div>
          {worker ? (
            <select className="field" value={worker.domain_id} disabled={busy || !canManage || worker.activity === "running"}
              onChange={(e) => void update(e.target.value)} aria-label={`Default domain for ${entry.name}, ${worker.device}`}>
              {[...new Set([worker.domain_id, ...worker.available_domains])].map((domain) => (
                <option key={domain} value={domain} disabled={!worker.available_domains.includes(domain)}>{domainName(domain)}</option>
              ))}
            </select>
          ) : legacy && <span className="muted">{domainName(legacy.domain_id)}</span>}
        </div>
        <div className="conn-actions">
          {worker?.continuous && <button className="btn" disabled={busy || !canManage || !worker.online || queuedOrRunning}
            onClick={() => void update()}>Sync now</button>}
          {entry.reauth === "microsoft" && <button className="btn" onClick={onSignIn}>
            {state === "connected" && worker?.continuous ? "Pi browser" : "Sign in to School Microsoft"}
          </button>}
          <button className="btn ghost" onClick={onToggle} aria-expanded={open}>{open ? "Hide" : "Details"}</button>
        </div>
      </div>
      {open && <ConnectorDetail entry={entry} instance={instance} />}
    </>
  );
}

function ConnectorDetail({ entry, instance }: { entry: Entry; instance: Instance }) {
  const worker = instance.kind === "worker" ? instance.worker : undefined;
  return (
    <div className="conn-detail">
      <div className="grid">
        <div>
          <h4>How it connects</h4>
          <p style={{ margin: 0 }}>{entry.auth}. {entry.reauth === "microsoft"
            ? "The Pi browser keeps its session in an encrypted vault when locked. Graph and hub tokens may be stored in private files."
            : entry.where === "pi"
              ? "Worker credentials may be stored in private token files. Use encrypted storage for protection at rest."
              : "Files are read by the device that runs the watcher and uploaded to your hub."}</p>
          {instance.kind === "legacy" && <p className="muted">This report has no worker ID. Upgrade the worker to manage it here.</p>}
          {worker && !worker.available_domains.length && <p className="muted">Changing settings and requesting a sync require a hub administrator with write access and matching domain grants.</p>}
          {worker && !worker.worker_authorized && <p className="muted">Check the worker token’s write permission and domain grants.</p>}
          {worker?.continuous && !worker.online && <p className="muted">Start the worker or restore its hub connection to use Sync now.</p>}
          {worker && !worker.continuous && <p className="muted">Run the worker again to import an updated file.</p>}
          {instance.kind === "unconfigured" && entry.where === "pi" && <p className="muted">Set up a worker for this source on your Pi or another trusted host. Its device ID appears here after it checks in.</p>}
        </div>
        {entry.id === "local_fs" ? <Watchers /> : (
          <div>
            <h4>What it reads</h4>
            <p style={{ margin: 0 }}>{entry.desc}</p>
            {entry.id === "gdrive" && <p className="muted">Drive folder rules take priority over the default domain for new items.</p>}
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
    mode === "demo" ? [
      { id: "w1", path: "~/Documents/School", domainId: "school", maxBytes: 2 << 20, lastError: null, persistent: false },
      { id: "w2", path: "~/code", domainId: "projects", maxBytes: 2 << 20, lastError: null, persistent: true },
    ] : [],
  );
  const [domain, setDomain] = useState(domains[0]?.id ?? "school");
  const [persistent, setPersistent] = useState(false);
  const [watchError, setWatchError] = useState<string | null>(null);

  useEffect(() => {
    if (!native) return;
    let mounted = true;
    const refresh = () => watches.list().then(
      (next) => {
        if (mounted) {
          setList(next);
          setWatchError(null);
        }
      },
      (e) => { if (mounted) setWatchError(errText(e)); },
    );
    void refresh();
    const timer = setInterval(refresh, 5000);
    return () => {
      mounted = false;
      clearInterval(timer);
    };
  }, [native]);

  const add = async () => {
    try {
      const w = await watches.start(domain, { persistent });
      if (w) setList((l) => [...l.filter((watch) => watch.id !== w.id), w]);
    } catch (e) {
      toast(errText(e), "error");
    }
  };
  const stop = async (id: string) => {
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
      {watchError && <p className="form-error">{watchError}</p>}
      {!native && <p className="muted">Folder watching runs in the connected desktop app.</p>}
      {list.length === 0 && <p className="muted" style={{ margin: "0 0 8px" }}>No folders yet.</p>}
      {list.map((w) => (
        <div className="watch-row" key={w.id}>
          <span className="p mono" title={w.path}>{w.path}</span>
          <span className="chip">{domains.find((d) => d.id === w.domainId)?.display_name ?? w.domainId}</span>
          <span className="muted">{w.persistent ? "Resumes after relaunch" : "Until quit"}</span>
          <button className="btn small ghost" disabled={!native} onClick={() => stop(w.id)}>Stop</button>
          {w.lastError && <span className="form-error" style={{ margin: 0 }}>{w.lastError}</span>}
        </div>
      ))}
      <div className="inline" style={{ marginTop: 10 }}>
        <select className="field" style={{ width: "auto" }} value={domain} onChange={(e) => setDomain(e.target.value)} aria-label="Domain for new folder">
          {domains.map((d) => <option key={d.id} value={d.id}>{d.display_name}</option>)}
        </select>
        <button className="btn small" disabled={!native || !domains.length} onClick={add}>Choose folder…</button>
      </div>
      {native && <label className="inline" style={{ marginTop: 8 }}>
        <input type="checkbox" checked={persistent} onChange={(e) => setPersistent(e.target.checked)} />
        Sync existing files and continue after relaunch
      </label>}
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
function SignInModal({ entry, onClose }: { entry: Entry; onClose: () => void }) {
  const toast = useStore((s) => s.toast);
  const [user, setUser] = useState(() => remember("piUser"));
  const [host, setHost] = useState(() => remember("piHost"));
  const [port, setPort] = useState(() => remember("piLocalPort") || String(PI_PORT));

  useEffect(() => {
    const k = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", k);
    return () => window.removeEventListener("keydown", k);
  }, [onClose]);

  const validPort = /^\d{1,5}$/.test(port) && Number(port) > 0 && Number(port) <= 65535;
  const localPort = validPort ? String(Number(port)) : String(PI_PORT);
  const username = /^[a-zA-Z0-9_][a-zA-Z0-9_-]*$/.test(user.trim()) ? user.trim() : "";
  const hostname = /^(?:[a-zA-Z0-9][a-zA-Z0-9.-]*|[a-fA-F0-9]*:[a-fA-F0-9:]+)$/.test(host.trim()) ? host.trim() : "";
  const command = `ssh -t -o ExitOnForwardFailure=yes -o ServerAliveInterval=15 -o ServerAliveCountMax=3 -L 127.0.0.1:${localPort}:127.0.0.1:${PI_PORT} ${username || "PI_USER"}@${hostname || "PI_TAILSCALE_HOST"} '~/.local/bin/recallos-pi-interactive open'`;
  const viewer = `http://127.0.0.1:${localPort}/vnc.html`;
  const ready = !!username && !!hostname && validPort;

  const copy = (text: string, what: string) =>
    navigator.clipboard.writeText(text).then(
      () => toast(`${what} copied`, "success"),
      () => toast("Couldn't reach the clipboard. Select the text and copy it.", "error"),
    );

  const openViewer = async () => {
    if (!isTauri()) {
      window.open(viewer, "_blank", "noopener");
      return;
    }
    try {
      await openPiViewer();
    } catch (e) {
      toast(errText(e), "error");
    }
  };

  return (
    <div className="scrim" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal wide" role="dialog" aria-modal="true" aria-labelledby="signin-title">
        <h2 id="signin-title">Sign in to School Microsoft</h2>
        <p className="muted" style={{ margin: 0 }}>
          Use the Pi browser to sign in and export files your school permits. Install the optional Pi interactive workspace first.
          If your school approves Microsoft Graph, use the worker’s delegated OAuth setup for scheduled sync.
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
              {localPort === String(PI_PORT) ? (
                <button className="btn" disabled={!ready} onClick={openViewer}>Open browser workspace</button>
              ) : (
                <button className="btn" disabled={!ready} onClick={() => copy(viewer, "Viewer address")}>Copy viewer address</button>
              )}
              <span className="mono muted" style={{ fontSize: 12.5 }}>{viewer}</span>
            </div>
          </li>
          <li>Sign in and finish MFA. Download {entry.id === "outlook" ? "an approved EML message or ICS calendar file" : "an approved OneNote export, such as a searchable PDF"} to the workspace’s Downloads folder.</li>
          <li>
            Keep the tunnel open and run <code>~/.local/bin/recallos-pi-interactive import CONFIG.json 'download filename'</code> in a second
            SSH session. The worker reports the import result here. Press Ctrl+C in the original terminal when you’re done to lock the vault.
          </li>
        </ol>
        <p className="muted" style={{ fontSize: 13 }}>
          Use the same steps when Microsoft asks you to sign in again. If port {PI_PORT} is busy on this computer, change the local port and open
          the new viewer address in your browser.
        </p>
        <div className="actions">
          <button className="btn ghost" onClick={onClose}>Close</button>
        </div>
      </div>
    </div>
  );
}
