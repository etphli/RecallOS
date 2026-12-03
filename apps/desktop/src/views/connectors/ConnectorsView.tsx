import { localSortOptions } from "../chat/ChatControls";
import { useEffect, useMemo, useRef, useState } from "react";
import type { ConnectorStatus, ConnectorWorker } from "../../api/types";
import { isTauri, openPiViewer, openSourceUrl, piBrowserSignIns, startPiBrowser, watches, type PiBrowserStatus, type SchoolService, type SyncSchedule, type Watcher } from "../../api/native";
import { getChatModels, type ChatCatalog } from "../../api/chat";
import { HubError } from "../../api/transport";
import { errText, services, useStore } from "../../state/store";
import { ago } from "../../lib/format";
import { ConnectorLogo } from "./ConnectorLogo";
import { ImportExportButton } from "./ImportExportButton";
import { ConnectProvider } from "./ConnectProvider";
import {
  CATALOG, COVERAGE, COVERAGE_ORDER, byCategory, categories, coverageCounts, filterCatalog, formatLabel, unknownEntry,
  type Coverage, type Entry,
} from "./catalog";

const initials = (name: string) => name.split(/[\s_-]+/).filter(Boolean).slice(0, 2).map((w) => w[0]).join("").toUpperCase() || "?";
const lowerFirst = (s: string) => (/^[A-Z][a-z]/.test(s) ? s[0].toLowerCase() + s.slice(1) : s);

const STATUS_TEXT = { connected: "Succeeded", needs_reauth: "Authorization needed", error: "Failed" } as const;
const IGNORES = ["**/.git/**", "**/node_modules/**", "**/target/**", "**/build/**", "**/.next/**", "**/.DS_Store", "files over 2 MB"];

type Instance =
  | { kind: "worker"; worker: ConnectorWorker }
  | { kind: "legacy"; status: ConnectorStatus }
  | { kind: "browser" }
  | { kind: "unconfigured" };

const schoolService = (id: string) => id === "outlook" || id === "onenote" ? id : undefined;

const instanceKey = (entry: Entry, instance: Instance) => {
  const id = instance.kind === "worker" ? instance.worker.device
    : instance.kind === "legacy" ? instance.status.domain_id : "";
  return `${entry.id}/${instance.kind}/${id}`;
};

export function ConnectorsView() {
  const mode = useStore((s) => s.mode);
  const offline = useStore((s) => s.offline);
  const overview = useStore((s) => s.connectors);
  const error = useStore((s) => s.connectorsError);
  const connectorFocus = useStore((s) => s.connectorFocus);
  const [open, setOpen] = useState<string | null>(null);
  const [signIn, setSignIn] = useState<Entry | null>(null);
  const workspaceVersion = useStore(s => s.workspaceVersion);
  const [confirmed, setConfirmed] = useState<{ workspace: number; status: PiBrowserStatus } | null>(null);
  const [query, setQuery] = useState(() => CATALOG.find((entry) => entry.id === connectorFocus)?.name ?? "");
  const [focusedConnector, setFocusedConnector] = useState(connectorFocus);
  const [coverage, setCoverage] = useState<Coverage | "all">("all");
  const [category, setCategory] = useState("all");
  const search = useRef<HTMLInputElement>(null);
  const stale = offline || !!error;
  const browserStatus = confirmed?.workspace === workspaceVersion ? confirmed.status : null;
  const confirmedAt = (entry: Entry) => {
    const service = schoolService(entry.id);
    return service ? browserStatus?.signIns[service] : undefined;
  };

  useEffect(() => {
    if (mode !== "live" || !isTauri()) return;
    let active = true;
    void piBrowserSignIns().then(next => {
      if (active) setConfirmed({ workspace: workspaceVersion, status: next });
    }, () => {});
    return () => { active = false; };
  }, [mode, workspaceVersion]);


  // Workers can report connector IDs this build doesn't describe; list them rather than hide them.
  const entries = useMemo(() => {
    const known = new Set(CATALOG.map((entry) => entry.id));
    const reported = [...(overview?.workers ?? []).map((w) => w.connector), ...(overview?.connectors ?? []).map((c) => c.connector)];
    const extra = [...new Set(reported)].filter((id) => !known.has(id)).map(unknownEntry);
    return [...CATALOG, ...extra];
  }, [overview]);
  const instances = (entry: Entry): Instance[] => {
    const workers = (overview?.workers ?? []).filter((worker) => worker.connector === entry.id);
    const legacy = (overview?.connectors ?? []).filter((status) => status.connector === entry.id);
    if (workers.length > 0) return workers.map((worker) => ({ kind: "worker", worker }));
    if (legacy.length > 0) return legacy.map((status) => ({ kind: "legacy", status }));
    if (confirmedAt(entry)) return [{ kind: "browser" }];
    return [{ kind: "unconfigured" }];
  };
  const inUse = (entry: Entry) => instances(entry)[0].kind !== "unconfigured";

  const filter = { query, coverage, category };
  const shown = filterCatalog(entries, filter);
  const active = shown.filter(inUse);
  const available = shown.filter((entry) => !inUse(entry));
  const scoped = filterCatalog(entries, { query, coverage: "all", category });
  const counts = coverageCounts(scoped);
  const filtered = !!query.trim() || coverage !== "all" || category !== "all";
  const availableNote = overview ? "Sources ready to set up." : stale ? "Worker status unavailable." : "Checking for workers…";
  const clear = () => {
    setQuery("");
    setCoverage("all");
    setCategory("all");
    setFocusedConnector(null);
    search.current?.focus();
  };

  // "/" jumps to search from anywhere in the view, as in most catalogs.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "/" || e.metaKey || e.ctrlKey || e.altKey) return;
      const t = e.target as HTMLElement | null;
      if (t && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName))) return;
      if (document.querySelector(".modal, .palette")) return;
      e.preventDefault();
      search.current?.focus();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const rows = (list: Entry[]) => list.flatMap((entry) => instances(entry).map((instance) => {
    const key = instanceKey(entry, instance);
    const expanded = open === key || entry.id === focusedConnector;
    return (
      <ConnectorRow
        key={key} entry={entry} instance={instance}
        readOnly={stale || mode !== "live"} open={expanded}
        confirmedAt={confirmedAt(entry)}
        onToggle={() => { setFocusedConnector(null); setOpen(expanded ? null : key); }}
        onSignIn={() => setSignIn(entry)}
      />
    );
  }));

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

        <div className="catalog-bar" role="search">
          <div className="catalog-search">
            <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true"><circle cx="7" cy="7" r="4.6" fill="none" stroke="currentColor" strokeWidth="1.5" /><path d="m10.5 10.5 3.5 3.5" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" /></svg>
            <input
              ref={search} type="search" className="field" value={query} placeholder={`Search ${entries.length} sources`}
              aria-label="Search connectors" aria-controls="connector-results" autoComplete="off" spellCheck={false}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => { if (e.key === "Escape" && query) { e.preventDefault(); setQuery(""); } }}
            />
            {!query && <kbd aria-hidden="true">/</kbd>}
          </div>
          <select className="field catalog-category" value={category} onChange={(e) => setCategory(e.target.value)} aria-label="Category">
            <option value="all">All categories</option>
            {categories(entries).map((c) => <option key={c} value={c}>{c}</option>)}
          </select>
        </div>
        <div className="coverage-key" role="group" aria-label="How data arrives">
          {(["all", ...COVERAGE_ORDER] as const).map((c) => (
            <button key={c} type="button" className="coverage-opt" data-c={c} aria-pressed={coverage === c} aria-describedby={`coverage-${c}`}
              onClick={() => setCoverage(coverage === c && c !== "all" ? "all" : c)}>
              <span className="coverage-opt-head">
                {c !== "all" && <CoverageMark c={c} />}
                <span className="coverage-opt-label">{c === "all" ? "Every source" : COVERAGE[c].label}</span>
                <span className="coverage-opt-count">{counts[c]}</span>
              </span>
              <span className="coverage-opt-explain" id={`coverage-${c}`}>{c === "all" ? "Live sync, file imports and folders." : COVERAGE[c].explain}</span>
            </button>
          ))}
        </div>

        <div id="connector-results" aria-live="polite">
          <p className="sr-only">{shown.length === 1 ? "1 source" : `${shown.length} sources`} shown</p>
          {shown.length === 0 && (
            <div className="catalog-empty">
              <p>No sources match{query.trim() ? <> “{query.trim()}”</> : " these filters"}.</p>
              <p className="muted">Try a provider name, a category, or a file type such as CSV or Markdown.</p>
              <button className="btn" onClick={clear}>Clear search and filters</button>
            </div>
          )}
          {active.length > 0 && (
            <section>
              <div className="group-title"><h2>In use</h2><span>{active.length}</span></div>
              <div className="conn-list">{rows(active)}</div>
            </section>
          )}
          {available.length > 0 && (
            <section>
              <div className="group-title">
                <h2>Available</h2><span>{available.length}</span>
                <span className="group-note">{availableNote}</span>
                {filtered && <button className="btn ghost small group-clear" onClick={clear}>Clear filters</button>}
              </div>
              {byCategory(available).map((group) => (
                <div className="catalog-group" key={group.category}>
                  <h3 className="catalog-cat">{group.category}</h3>
                  <div className="conn-list">{rows(group.entries)}</div>
                </div>
              ))}
            </section>
          )}
        </div>
      </div>
      {signIn && <SignInModal entry={signIn} onClose={() => setSignIn(null)}
        confirmedAt={confirmedAt(signIn)}
        onConfirmation={mode === "live" && browserStatus ? async (service, value) => {
          const next = await piBrowserSignIns({ pairingId: browserStatus.pairingId, service, confirmed: value });
          if (useStore.getState().workspaceVersion === workspaceVersion) {
            setConfirmed({ workspace: workspaceVersion, status: next });
          }
        } : undefined}
      />}
    </div>
  );
}

/** Shape, not colour, carries coverage: a loop for live sync, a page for a file, a folder for watched folders. */
function CoverageMark({ c }: { c: Coverage }) {
  return (
    <svg className="cov-mark" width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
      {c === "sync" && <><path d="M2.2 5.2A4 4 0 0 1 9.4 3.4" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" /><path d="M9.8 1.4v2.4H7.4" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round" /><path d="M9.8 6.8A4 4 0 0 1 2.6 8.6" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" /><path d="M2.2 10.6V8.2h2.4" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round" /></>}
      {c === "export" && <><path d="M3 1.2h4l2.4 2.4v7.2H3z" fill="none" stroke="currentColor" strokeWidth="1.2" strokeLinejoin="round" /><path d="M6.2 5v3.6M4.7 7.2l1.5 1.5 1.5-1.5" fill="none" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" strokeLinejoin="round" /></>}
      {c === "folder" && <path d="M1.4 3h3.2l1 1.2h5v5.6H1.4z" fill="none" stroke="currentColor" strokeWidth="1.2" strokeLinejoin="round" />}
    </svg>
  );
}

function CoverageTags({ entry }: { entry: Entry }) {
  if (!entry.coverage.length) return null;
  return (
    <span className="cov-tags">
      {entry.coverage.map((c) => (
        <span key={c} className="cov" data-c={c} title={COVERAGE[c].explain}><CoverageMark c={c} />{COVERAGE[c].label}</span>
      ))}
    </span>
  );
}

function ConnectorRow({ entry, instance, readOnly, open, confirmedAt, onToggle, onSignIn }: {
  entry: Entry;
  instance: Instance;
  readOnly: boolean;
  open: boolean;
  confirmedAt?: number;
  onToggle: () => void;
  onSignIn: () => void;
}) {
  const domains = useStore((s) => s.domains);
  const toast = useStore((s) => s.toast);
  const paired = useStore((s) => s.mode === "live");
  const [busy, setBusy] = useState(false);
  const worker = instance.kind === "worker" ? instance.worker : undefined;
  const legacy = instance.kind === "legacy" ? instance.status : undefined;
  const last = worker?.last_run;
  const state = last?.status ?? legacy?.status;
  const domainName = (id: string) => domains.find((domain) => domain.id === id)?.display_name ?? id;
  const canManage = !!worker?.available_domains.length && !readOnly;
  const queuedOrRunning = worker?.activity === "queued" || worker?.activity === "running";
  const action = open ? "Hide" : entry.id === "local_fs" ? "Watch folders" : instance.kind !== "unconfigured" ? "Details"
    : entry.coverage.includes("sync") ? "Connect" : entry.coverage.includes("export") ? "Import" : "Details";
  const actionLabel = action === "Details" ? "Details for" : action === "Import" ? "Import from" : action;
  const activity = worker && !worker.worker_authorized ? "Worker permissions needed"
    : worker?.activity === "running" ? "Running"
    : worker?.activity === "queued" ? "Queued"
    : worker?.activity === "expired" ? "Sync request expired"
    : worker?.continuous ? worker.online ? state === "connected" ? "Connected"
      : state === "needs_reauth" ? "Sign-in needed"
      : state === "error" ? last?.message?.startsWith("Provider rate limit reached") ? "Rate limited" : "Sync failed"
      : "Ready to sync"
      : "Worker offline"
    : worker ? "One-time import" : "Status report";
  const tone = worker?.continuous && !worker.online ? "none" : state ?? "none";

  const update = async (domain?: string) => {
    if (!worker || busy) return;
    const hub = services.hub;
    const workspace = useStore.getState().workspaceVersion;
    const current = () => useStore.getState().workspaceVersion === workspace;
    setBusy(true);
    try {
      if (domain !== undefined) {
        await hub.setConnectorDomain(worker, domain);
        if (current()) toast(`Default for new items saved to ${domainName(domain)}`, "success");
      } else {
        await hub.requestConnectorSync(worker);
        if (current()) toast(`Sync queued for ${worker.device}`);
      }
    } catch (e) {
      if (current()) toast(errText(e), "error");
    } finally {
      if (current()) await useStore.getState().refreshConnectors(true);
      setBusy(false);
    }
  };

  return (
    <>
      <div className="conn-row" data-kind={instance.kind}>
        <div className="conn-glyph" aria-hidden="true">
          <ConnectorLogo id={entry.id} name={entry.name} />
          <span className="conn-initials">{initials(entry.name)}</span>
        </div>
        <div className="conn-id">
          <div className="conn-name">{entry.name}</div>
          <div className="conn-desc">{worker?.device ?? entry.desc}</div>
          <CoverageTags entry={entry} />
        </div>
        <div>
          {instance.kind === "unconfigured" ? (
            <div className="conn-how">
              {entry.id === "local_fs" ? "Choose which folders to sync." : entry.preset
                ? <span className="muted">{paired ? "Import once from this desktop, or set up a worker to re-import it." : "Not set up"}</span>
                : <><span className="muted">Needs </span>{lowerFirst(entry.auth)}</>}
            </div>
          ) : instance.kind === "browser" ? (
            <span className="status" data-s="connected"><span className="dot" />Pi browser sign-in confirmed</span>
          ) : <span className="status" data-s={tone}><span className="dot" />{activity}</span>}
          {confirmedAt && <div className="conn-msg">Last confirmed {ago(new Date(confirmedAt * 1000).toISOString())}. Export import.</div>}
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
          <button className={action === "Connect" || action === "Import" ? "btn" : "btn ghost"}
            onClick={onToggle} aria-expanded={open} aria-label={`${actionLabel} ${entry.name}`}>
            {action}
          </button>
        </div>
      </div>
      {open && <ConnectorDetail entry={entry} instance={instance} readOnly={readOnly} onSignIn={onSignIn} />}
    </>
  );
}

const BUILT_IN_EXPORTS: Record<string, { format: string; instruction: string }> = {
  outlook: { format: "EML or ICS", instruction: "Choose a saved Outlook message or calendar export." },
  onenote: { format: "OneNote export", instruction: "Choose a PDF or document exported from OneNote." },
  claude: { format: "Claude export", instruction: "Choose conversations.json from your Claude export." },
  breezer: { format: "bookmarks HTML", instruction: "Export your bookmarks as HTML from Breezer’s Bookmark Manager." },
  canva: { format: "PDF", instruction: "In Canva, open your design, choose Share, then Download and PDF Standard. Leave Flatten PDF off so RecallOS can read the text." },
};

function ConnectorDetail({ entry, instance, readOnly, onSignIn }: {
  entry: Entry; instance: Instance; readOnly: boolean; onSignIn: () => void;
}) {
  const worker = instance.kind === "worker" ? instance.worker : undefined;
  const connection = useStore((s) => s.connectors?.managed?.find((item) => item.connector === entry.id));
  const exported = BUILT_IN_EXPORTS[entry.id];
  const showConnect = entry.coverage.includes("sync") && (!connection || !worker || connection.device === worker.device);
  const showAdvanced = entry.where === "pi" && !entry.unknown && instance.kind === "unconfigured" && !connection;
  const schoolMicrosoft = entry.reauth === "microsoft";
  return (
    <div className="conn-detail">
      {schoolMicrosoft && <section className="connector-quick">
        <h3>Sign in on your Pi</h3>
        <p>Open your school account in the Pi’s browser, then import the files you choose to export.</p>
        <button className="btn primary" onClick={onSignIn}>Sign in to {entry.name}</button>
      </section>}
      {showConnect && !schoolMicrosoft && <section className="connector-quick">
        <h3>{connection ? `Update ${entry.name} credential` : `Connect ${entry.name}`}</h3>
        {worker && !connection && <p>Starts a separate connection alongside {worker.device}.</p>}
        <ConnectProvider entry={entry} connection={connection} readOnly={readOnly} />
      </section>}
      {showConnect && schoolMicrosoft && <details className="connector-advanced">
        <summary>Use approved Microsoft Graph access for scheduled sync</summary>
        <ConnectProvider entry={entry} connection={connection} readOnly={readOnly} />
      </details>}
      {exported && <section className="connector-quick">
        <h3>Import a file</h3>
        <p>{exported.instruction}</p>
        {entry.docsUrl && <p><DocsLink entry={entry} url={entry.docsUrl} /></p>}
        <div className="export-import"><ImportExportButton provider={entry.id} format={exported.format} /></div>
      </section>}
      <div className="grid">
        {!showConnect && !exported && !entry.preset && <div>
          <h4>How it connects</h4>
          <CoverageExplain entry={entry} />
          {!(entry.preset && instance.kind === "unconfigured") && (
            <p style={{ margin: 0 }}>{entry.preset ? "" : `${entry.auth}. `}{instance.kind === "unconfigured" && entry.where === "pi" ? "" : entry.where === "pi"
              ? "For encrypted hub and provider credentials, set credential_key_file in the worker config and import or migrate the credential files."
              : "Files are read by the device that runs the watcher and uploaded to your hub."}</p>
          )}
          {entry.reauth === "microsoft" && <p className="muted">The Pi browser keeps its session in an encrypted vault when locked.</p>}
          {instance.kind === "legacy" && <p className="muted">This report has no worker ID. Upgrade the worker to manage it here.</p>}
          {entry.unknown && <p className="muted">This desktop build has no description for the {entry.id} connector. Its settings live in the worker's config.</p>}
          {worker && !worker.available_domains.length && <p className="muted">Changing settings and requesting a sync require a hub administrator with write access and matching domain grants.</p>}
          {worker && !worker.worker_authorized && <p className="muted">Check the worker token’s write permission and domain grants.</p>}
          {worker?.continuous && !worker.online && <p className="muted">Start the worker or restore its hub connection to use Sync now.</p>}
          {worker && !worker.continuous && <p className="muted">Run the worker again to import an updated file.</p>}
        </div>}
        {entry.preset ? <ExportHelp entry={entry} preset={entry.preset} /> : entry.id === "local_fs" ? <Watchers /> : showConnect || exported || instance.kind === "unconfigured" ? null : (
          <div>
            <h4>What it reads</h4>
            <p style={{ margin: 0 }}>{entry.desc}</p>
            {entry.id === "gdrive" && <p className="muted">Drive folder rules take priority over the default domain for new items.</p>}
            {entry.docsUrl && <p><DocsLink entry={entry} url={entry.docsUrl} /></p>}
          </div>
        )}
      </div>
      {worker && (showConnect || exported) && <section>
        {!worker.worker_authorized && <p>Check this worker’s token, write permission and domain grants.</p>}
        {worker.continuous && !worker.online && <p>Start the worker or restore its hub connection to use Sync now.</p>}
        {!worker.continuous && <p>Run the worker again to import an updated file.</p>}
        {worker.device !== connection?.device && <details className="connector-advanced">
          <summary>Existing worker settings</summary>
          <p>To encrypt credentials for this worker, set <code>credential_key_file</code> in its config and import or migrate its credential files.</p>
        </details>}
      </section>}
      {showAdvanced && <details className="connector-advanced">
        <summary>Advanced worker setup</summary>
        <SetupGuide entry={entry} />
      </details>}
    </div>
  );
}

/** Says plainly whether new data arrives on its own or only when a new export is dropped in. */
function CoverageExplain({ entry }: { entry: Entry }) {
  const paired = useStore((s) => s.mode === "live");
  const has = (c: Coverage) => entry.coverage.includes(c);
  const text = has("sync") && has("export")
    ? "Syncs through the provider's API when your school approves access. Otherwise, import exported files; those only update when you export again."
    : has("sync") ? "Syncs through the provider's API. New and changed items arrive on each run without exporting anything."
    : has("export") && entry.preset && paired ? `No live sync. Download an export from ${entry.name}, then import it once from this desktop, or set up a worker that imports it again whenever you replace the export.`
    : has("export") ? `No live sync. Download an export from ${entry.name}; the worker imports it and updates only when you replace the export.`
    : has("folder") ? "Watches folders on this device. Changes upload as you save files."
    : null;
  return text ? <p className="cov-explain">{text}</p> : null;
}

function DocsLink({ entry, url }: { entry: Entry; url: string }) {
  return (
    <a href={url} target="_blank" rel="noreferrer" onClick={(event) => {
      if (!isTauri()) return;
      event.preventDefault();
      void openSourceUrl(url).catch(() => useStore.getState().toast("Couldn’t open the link in your browser.", "error"));
    }}>{entry.name} export help</a>
  );
}

function ExportHelp({ entry, preset }: { entry: Entry; preset: NonNullable<Entry["preset"]> }) {
  const steps = preset.instructions.split(/\n+/).map((step) => step.trim()).filter(Boolean);
  return (
    <div>
      <h4>Export from {entry.name}</h4>
      {steps.length > 1
        ? <ol className="export-steps">{steps.map((step, i) => <li key={i}>{step.replace(/^\d+[.)]\s*/, "")}</li>)}</ol>
        : <p style={{ margin: 0 }}>{steps[0] ?? `Download your data from ${entry.name}.`}</p>}
      {preset.format && <p className="muted">Expected: {lowerFirst(formatLabel(preset.format))}</p>}
      {preset.format === "opml" && <p>Anyone with read access to the destination domain can see complete feed URLs. Remove private subscription links from the export before sharing it.</p>}
      {entry.docsUrl && <p><DocsLink entry={entry} url={entry.docsUrl} /></p>}
      <div className="export-import"><ImportExportButton provider={entry.id} format={preset.format} /></div>
    </div>
  );
}

const BRIDGE = "/usr/local/lib/recallos/recallos-pi-browser-bridge";

/** The `source` block for a first config, following docs/connectors.md#source-settings. Credentials live in the worker's state directory. */
function sourceConfig(entry: Entry, state: string): { source: Record<string, unknown>; secrets: string[]; oauth: boolean } {
  const { id } = entry;
  if (entry.preset) {
    // Preset paths are relative to the worker's state directory; the service needs an absolute path.
    const example = entry.preset.examplePath || "inbox/export";
    const path = example.startsWith("/") ? example : `${state}/${example.replace(/^\.?\//, "")}`;
    return { source: { type: "provider_export", provider: id, path }, secrets: [], oauth: false };
  }
  const oauth = (client: string) => ({ type: "oauth", client_id: client, refresh_token_file: `${state}/refresh-token` });
  switch (id) {
    case "organato": return { source: { type: "organato", base: "https://ORGANATO_HOST/api/v1", token_file: `${state}/organato-token` }, secrets: ["organato-token"], oauth: false };
    case "canvas": return { source: { type: "canvas", base: "https://CANVAS_HOST", token_file: `${state}/canvas-token` }, secrets: ["canvas-token"], oauth: false };
    case "github": return { source: { type: "github", token_file: `${state}/github-token` }, secrets: ["github-token"], oauth: false };
    case "gdrive": return { source: { type: "gdrive", credential: oauth("YOUR_GOOGLE_CLIENT_ID"), folder_domains: {} }, secrets: [], oauth: true };
    case "gmail":
    case "gcal": return { source: { type: id, credential: oauth("YOUR_GOOGLE_CLIENT_ID") }, secrets: [], oauth: true };
    case "outlook": return { source: { type: "outlook_export", path: `${state}/inbox/message.eml` }, secrets: [], oauth: false };
    case "onenote": return { source: { type: "onenote_export", path: `${state}/inbox/section.pdf`, import_id: "notebook-section" }, secrets: [], oauth: false };
    case "canva": return { source: { type: "canva_export", path: `${state}/inbox/design.pdf`, import_id: "canva-design" }, secrets: [], oauth: false };
    case "claude": return { source: { type: "claude", path: `${state}/inbox/conversations.json` }, secrets: [], oauth: false };
    case "breezer": return { source: { type: "breezer", path: `${state}/inbox/bookmarks.html` }, secrets: [], oauth: false };
    default: return { source: { type: id }, secrets: [], oauth: false };
  }
}

const SOURCE_NOTE: Record<string, string> = {
  organato: "Replace ORGANATO_HOST with your Organato address and keep the /api/v1 ending.",
  canvas: "Replace CANVAS_HOST with your school's Canvas address. Create the API key under Account, Settings in Canvas.",
  github: "Use a fine-grained token with read access to the repositories, contents and issues you want. To sync only some repositories, add \"repositories\": [\"owner/repo\"] to source.",
  gdrive: "Register a Google Desktop app OAuth client and replace YOUR_GOOGLE_CLIENT_ID. Add Drive folder IDs to folder_domains to file folders into other domains.",
  gmail: "Register a Google Desktop app OAuth client with the Gmail API enabled and replace YOUR_GOOGLE_CLIENT_ID.",
  gcal: "Register a Google Desktop app OAuth client with the Calendar API enabled and replace YOUR_GOOGLE_CLIENT_ID.",
  outlook: "Copy an EML message or ICS calendar file you're allowed to export into the inbox folder. If your school approves Microsoft Graph, use the outlook_graph source instead.",
  onenote: "Copy a OneNote PDF export into the inbox folder. Give each page or section its own import_id.",
  canva: "Download a PDF with selectable text from Canva, then copy it to the inbox. Replace the PDF to update the tracked design.",
  claude: "Extract conversations.json from your Claude data export and copy it into the inbox folder.",
  breezer: "Export bookmarks from Breezer's Bookmark Manager as HTML and copy the file into the inbox folder.",
};

/** First-time setup for a source that no worker has reported yet, filled in from the connected hub. */
function SetupGuide({ entry }: { entry: Entry }) {
  const domains = useStore((s) => s.domains);
  const url = useStore((s) => s.conn.url);
  const mode = useStore((s) => s.mode);
  const setView = useStore((s) => s.setView);
  const toast = useStore((s) => s.toast);
  const [domain, setDomain] = useState(() => domains.find((d) => d.id === "school")?.id ?? domains[0]?.id ?? "school");
  const instance = entry.id;
  const config = `/etc/recallos/connectors/${instance}.json`;
  const state = `/var/lib/recallos-${instance}`;
  const { source, secrets, oauth } = sourceConfig(entry, state);
  const hub = mode === "live" && url && !/^http:\/\/(?:localhost|127\.0\.0\.1|\[::1\])(?::|\/|$)/i.test(url)
    ? url : "http://127.0.0.1:8765";
  const json = JSON.stringify({
    hub,
    hub_token_file: `${state}/hub-token`,
    credential_key_file: "/etc/recallos/keys/connector.key",
    domain,
    device: `pi-${instance}`,
    state_dir: state,
    interval_seconds: 900,
    source,
  }, null, 2);
  // Create the folders the source path needs inside the state directory: its parent, and the folder itself for Markdown notes.
  const inputPath = typeof source.path === "string" && source.path.startsWith(`${state}/`) ? source.path.slice(state.length + 1) : null;
  const inputDirs = inputPath ? [
    ...inputPath.split("/").slice(0, -1).map((_, i, parts) => parts.slice(0, i + 1).join("/")),
    ...(entry.preset?.format === "markdown" ? [inputPath] : []),
  ].map((dir) => ` "$state/${dir}"`).join("") : "";
  const prepare = [
    `bridge=${BRIDGE}`,
    `config=${config}`,
    `state=${state}`,
    "sudo install -d -m 0755 /etc/recallos/connectors",
    `sudo install -d -o recallos -g recallos -m 0700 /etc/recallos/keys "$state"${inputDirs}`,
    "sudo test -f /etc/recallos/keys/connector.key ||",
    "  sudo -u recallos \"$bridge\" credential-keygen /etc/recallos/keys/connector.key",
  ].join("\n");
  const importLine = (file: string, label: string) =>
    `read -rs -p '${label}: ' t; echo; printf '%s\\n' "$t" | sudo -u recallos "$bridge" credential-import "$config" "$state/${file}"; unset t`;
  const credentials = ["sudo -v", importLine("hub-token", "Hub token"), ...secrets.map((file) => importLine(file, `${entry.name} token`))].join("\n");
  const start = [`sudo -u recallos "$bridge" run "$config" --once`, `sudo systemctl enable --now recallos-connector@${instance}.service`].join("\n");
  const domainName = domains.find((d) => d.id === domain)?.display_name ?? domain;
  const copy = (text: string, what: string) =>
    navigator.clipboard.writeText(text).then(
      () => toast(`${what} copied`, "success"),
      () => toast("Couldn't reach the clipboard. Select the text and copy it.", "error"),
    );
  const Block = ({ text, what }: { text: string; what: string }) => (
    <div className="token-box config-box">
      <pre>{text}</pre>
      <button className="btn small" onClick={() => void copy(text, what)}>Copy</button>
    </div>
  );

  return (
    <div className="setup-guide">
      <div className="setup-head">
        <h4>Set up {entry.name} on your Pi</h4>
        <label className="inline">
          <span className="muted">File new items in</span>
          <select className="field" style={{ width: "auto" }} value={domain} onChange={(e) => setDomain(e.target.value)} aria-label={`Domain for ${entry.name}`}>
            {domains.map((d) => <option key={d.id} value={d.id}>{d.display_name}</option>)}
          </select>
        </label>
      </div>
      {mode !== "live" && <p className="muted">Connect your hub first. The config below then uses its address.</p>}
      <ol className="steps">
        <li>
          Create a token for the worker. In AI & Access, connect a new app named <span className="mono">pi-{instance}</span> that
          can read {domainName}, with Edit with undo. Copy the token it shows.
          <div className="inline" style={{ marginTop: 6 }}>
            <button className="btn small" onClick={() => setView("access")}>Open AI & Access</button>
          </div>
        </li>
        <li>
          On the Pi, create the worker's folders and the credential key. The key is created once and shared by every worker.
          <Block text={prepare} what="Commands" />
        </li>
        <li>
          Save this as <span className="mono">{config}</span>, for example with <span className="mono">sudoedit {config}</span>.
          {SOURCE_NOTE[entry.id] && <> {SOURCE_NOTE[entry.id]}</>}
          {entry.preset && <> Copy your {entry.name} export to <span className="mono">{String(source.path)}</span>{entry.preset.format === "markdown" ? ", keeping its notes inside that folder" : ""}. The worker imports it on each run, so replace {entry.preset.format === "markdown" ? "the folder's contents" : "the file"} with a newer export to update.</>}
          <Block text={json} what="Config" />
        </li>
        <li>
          Store the hub token{secrets.length ? ` and your ${entry.name} token` : ""} encrypted. Each prompt hides what you paste.
          {oauth && <> Then sign in to Google: run <span className="mono">recallos-pi-browser-bridge authorize</span> with a copy of this config on the computer with your browser, and import the refresh token the same way as <span className="mono">refresh-token</span>.</>}
          <Block text={credentials} what="Commands" />
        </li>
        <li>
          Run one import to check it, then start the worker. It appears in this list after its first check-in.
          <Block text={start} what="Commands" />
        </li>
      </ol>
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
  const me = useStore((s) => s.me);
  const online = useStore((s) => s.conn.status === "online");
  const available = me?.write_policy === "auto_with_undo" ? domains.filter((d) => me.allowed_domains.includes(d.id)) : [];
  const [domain, setDomain] = useState("");
  const [persistent, setPersistent] = useState(true);
  const [picking, setPicking] = useState(false);
  const sortable = ["school", "personal"].every(id => available.some(d => d.id === id));
  const sort = domain === "@sort" && sortable;
  const destination = available.find((d) => d.id === (sort ? "personal" : domain));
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
    if (!destination || !online || picking) return;
    setPicking(true);
    try {
      const w = await watches.start(destination.id, { persistent, sortOptions: sort ? localSortOptions(useStore.getState().conn.url) : undefined });
      if (w) setList((l) => [...l.filter((watch) => watch.id !== w.id), w]);
    } catch (e) {
      toast(errText(e), "error");
    } finally {
      setPicking(false);
    }
  };
  const syncStandard = async () => {
    setPicking(true);
    try {
      const result = await watches.syncStandard(localSortOptions(useStore.getState().conn.url));
      if (result) {
        setList(result);
        toast("Downloads and Desktop are being watched.", "success");
      }
    } catch (error) {
      toast(errText(error), "error");
    } finally {
      setPicking(false);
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
      {native && !online && <p className="muted">Reconnect to your hub to add a folder. Saved watches catch up when it reconnects.</p>}
      {native && online && !available.length && <p className="muted">Watching a folder requires write access to a domain.</p>}
      {list.length === 0 && !watchError && <p className="muted" style={{ margin: "0 0 8px" }}>No folders are being watched.</p>}
      {native && online && sortable && <div className="connector-quick">
        <button className="btn primary" disabled={picking} onClick={syncStandard}>Sync Downloads and Desktop</button>
        <p>Automatically find both folders, sort existing files into School or Personal with AI, and keep syncing after relaunch.</p>
      </div>}
      {list.map((w) => (
        <div key={w.id}>
        <div className="watch-row" key={w.id}>
          <span className="p mono" title={w.path}>{w.path}</span>
          <span className="chip">{w.aiSorted ? "School / Personal · AI" : domains.find((d) => d.id === w.domainId)?.display_name ?? w.domainId}</span>
          <span className="muted">{w.persistent ? "Resumes after relaunch" : "Until quit"}</span>
          <button className="btn small ghost" disabled={!native} onClick={() => stop(w.id)}>Stop</button>
          {w.lastError && <span className="form-error" style={{ margin: 0 }}>{w.lastError}</span>}
        </div>
        {native && <WatchPreferences watch={w} onSave={updated => setList(current => current.map(watch => watch.id === updated.id ? updated : watch))} />}
        </div>
      ))}
      <h4 style={{ marginTop: 14 }}>Add another folder</h4>
      <div className="inline" style={{ marginTop: 10 }}>
        <select className="field" style={{ width: "auto" }} value={sort ? "@sort" : destination?.id ?? ""} disabled={!native || !online || picking} onChange={(e) => setDomain(e.target.value)} aria-label="Domain for new folder">
          <option value="" disabled>Choose a domain</option>
          {sortable && <option value="@sort">Sort School and Personal with AI</option>}
          {available.map((d) => <option key={d.id} value={d.id}>{d.display_name}</option>)}
        </select>
        <button className="btn small" disabled={!native || !online || !destination || picking} onClick={add}>Choose folder…</button>
      </div>
      {native && <label className="inline" style={{ marginTop: 8 }}>
        <input type="checkbox" checked={persistent} disabled={picking} onChange={(e) => setPersistent(e.target.checked)} />
        Sync existing files and continue after relaunch
      </label>}
      <h4 style={{ marginTop: 14 }}>Always skipped</h4>
      <div className="globs">{IGNORES.map((g) => <span className="chip mono" key={g}>{g}</span>)}</div>
    </div>
  );
}

const WATCH_CADENCE: { id: SyncSchedule["cadence"]; label: string }[] = [
  { id: "live", label: "As files change" },
  { id: "quarter_hour", label: "Every 15 minutes" },
  { id: "hourly", label: "Every hour" },
  { id: "daily", label: "Every day" },
];

function WatchPreferences({watch, onSave}: {watch: Watcher; onSave: (watch: Watcher) => void}) {
  const [open, setOpen] = useState(false);
  const [catalog, setCatalog] = useState<ChatCatalog>();
  const [schedule, setSchedule] = useState<SyncSchedule>(watch.schedule ?? { cadence: "live", pluggedInOnly: false });
  const [model, setModel] = useState(watch.sortOptions?.model ?? "");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    if (!open || !watch.aiSorted || catalog) return;
    let current = true;
    void getChatModels("local").then(value => { if (current) setCatalog(value); }, () => {
      if (current) setError("The local Codex model catalog is unavailable. You can still change the schedule.");
    });
    return () => { current = false; };
  }, [open, watch.aiSorted, catalog]);

  return <details className="connector-advanced" onToggle={event => setOpen(event.currentTarget.open)}>
    <summary>Sync settings · {WATCH_CADENCE.find(choice => choice.id === watch.schedule?.cadence)?.label ?? WATCH_CADENCE[0].label}{watch.schedule?.pluggedInOnly ? " · Plugged in only" : ""}</summary>
    <form className="connector-form" onSubmit={event => {
      event.preventDefault();
      setBusy(true);
      setError("");
      const nextModel = model !== (watch.sortOptions?.model ?? "") ? { model: model || undefined, speed: "standard" as const } : undefined;
      void watches.update(watch.id, schedule, nextModel).then(updated => {
        onSave(updated);
        useStore.getState().toast("Folder sync settings saved.", "success");
      }, failure => setError(errText(failure))).finally(() => setBusy(false));
    }}>
      <label>Sync frequency<select className="field" value={schedule.cadence} disabled={busy}
        onChange={event => {
          const choice = WATCH_CADENCE.find(choice => choice.id === event.target.value);
          if (choice) setSchedule({ ...schedule, cadence: choice.id });
        }}>
        {WATCH_CADENCE.map(choice => <option key={choice.id} value={choice.id}>{choice.label}</option>)}
      </select></label>
      <label className="inline"><input type="checkbox" checked={schedule.pluggedInOnly} disabled={busy}
        onChange={event => setSchedule({ ...schedule, pluggedInOnly: event.target.checked })} /> Sync only when plugged in</label>
      {watch.aiSorted && <label>Folder sorting model<select className="field" value={model} disabled={busy || !catalog}
        onChange={event => setModel(event.target.value)}>
        <option value="">Codex default{catalog ? ` · ${catalog.default_model}` : ""}</option>
        {model && !catalog?.models.some(item => item.id === model) && <option value={model}>{model}</option>}
        {catalog?.models.map(item => <option key={item.id} value={item.id}>{item.label}</option>)}
      </select></label>}
      {error && <p className="form-error" role="status">{error}</p>}
      <button className="btn small" disabled={busy}>{busy ? "Saving…" : "Save sync settings"}</button>
    </form>
  </details>;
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
function SignInModal({ entry, onClose, confirmedAt, onConfirmation }: {
  entry: Entry; onClose: () => void; confirmedAt?: number;
  onConfirmation?: (service: SchoolService, confirmed: boolean) => Promise<void>;
}) {
  const toast = useStore((s) => s.toast);
  const hubUrl = useStore(s => s.conn.url);
  const [user, setUser] = useState(() => remember("piUser"));
  const [host, setHost] = useState(() => {
    const paired = hubUrl ? URL.parse(hubUrl)?.hostname : undefined;
    return remember("piHost") || (paired?.endsWith(".ts.net") ? paired : "");
  });
  const [port, setPort] = useState(() => remember("piLocalPort") || String(PI_PORT));
  const [started, setStarted] = useState(false);
  const [viewerOpened, setViewerOpened] = useState(false);
  const [sessionPort, setSessionPort] = useState<number | null>(null);
  const [saving, setSaving] = useState(false);
  const service = schoolService(entry.id);

  const confirm = async (value: boolean) => {
    if (!service || !onConfirmation) return;
    setSaving(true);
    try {
      await onConfirmation(service, value);
      if (value) onClose();
    } catch (error) {
      toast(errText(error), "error");
    } finally {
      setSaving(false);
    }
  };

  useEffect(() => {
    const k = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", k);
    return () => window.removeEventListener("keydown", k);
  }, [onClose]);

  useEffect(() => {
    if (sessionPort === null || viewerOpened || !isTauri()) return;
    let active = true;
    let retry: ReturnType<typeof setTimeout>;
    const end = Date.now() + 5 * 60_000;
    const check = async () => {
      try {
        await openPiViewer(sessionPort);
        if (active) setViewerOpened(true);
      } catch (failure) {
        if (!active) return;
        if (failure instanceof HubError && failure.code === "pi_viewer_waiting" && Date.now() < end) {
          retry = setTimeout(check, 1500);
        } else if (!(failure instanceof HubError && failure.code === "pi_viewer_waiting")) {
          toast(errText(failure), "error");
        }
      }
    };
    void check();
    return () => { active = false; clearTimeout(retry); };
  }, [sessionPort, toast, viewerOpened]);

  const validPort = /^\d{1,5}$/.test(port) && Number(port) > 0 && Number(port) <= 65535;
  const localPort = validPort ? String(Number(port)) : String(PI_PORT);
  const username = /^[a-zA-Z0-9_][a-zA-Z0-9_-]*$/.test(user.trim()) ? user.trim() : "";
  const hostname = /^(?:[a-zA-Z0-9][a-zA-Z0-9.-]*|[a-fA-F0-9]*:[a-fA-F0-9:]+)$/.test(host.trim()) ? host.trim() : "";
  const target = `${username ? `${username}@` : ""}${hostname || "PI_TAILSCALE_HOST"}`;
  const command = `ssh -t -o ExitOnForwardFailure=yes -o ServerAliveInterval=15 -o ServerAliveCountMax=3 -L 127.0.0.1:${localPort}:127.0.0.1:${PI_PORT} -- ${target} '~/.local/bin/recallos-pi-interactive open'`;
  const viewer = `http://127.0.0.1:${localPort}/vnc.html`;
  const ready = (!user.trim() || !!username) && !!hostname && validPort;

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
      await openPiViewer(Number(localPort));
      setViewerOpened(true);
    } catch (e) {
      toast(errText(e), "error");
    }
  };

  const startSession = async () => {
    try {
      await startPiBrowser(hostname, username || undefined, Number(localPort));
      setStarted(true);
      setViewerOpened(false);
      setSessionPort(Number(localPort));
    } catch (e) {
      toast(errText(e), "error");
    }
  };

  return (
    <div className="scrim" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal wide" role="dialog" aria-modal="true" aria-labelledby="signin-title">
        <h2 id="signin-title">Sign in to {entry.name}</h2>
        <p className="muted" style={{ margin: 0 }}>
          Use the browser workspace on your Pi. Your Microsoft password and verification codes go in Microsoft’s sign-in page.
        </p>
        <div className="inline" style={{ marginTop: 16 }}>
          <div className="form-row" style={{ flex: 1, minWidth: 140, margin: 0 }}>
            <label htmlFor="pi-user">SSH username</label>
            <input id="pi-user" className="field mono" placeholder="Optional for an SSH alias" value={user} onChange={(e) => setUser(remember("piUser", e.target.value))} />
          </div>
          <div className="form-row" style={{ flex: 2, minWidth: 200, margin: 0 }}>
            <label htmlFor="pi-host">Pi host or SSH alias</label>
            <input id="pi-host" className="field mono" placeholder="recallos-pi.tailnet.ts.net" value={host} onChange={(e) => setHost(remember("piHost", e.target.value))} />
          </div>
          <div className="form-row" style={{ width: 96, margin: 0 }}>
            <label htmlFor="pi-port">Local port</label>
            <input id="pi-port" className="field mono" inputMode="numeric" value={port} onChange={(e) => setPort(remember("piLocalPort", e.target.value))} />
          </div>
        </div>
        <ol className="steps">
          <li>
            Open a session and follow the vault prompt in Terminal. On first use, create a private passphrase and save the recovery key.
            <div className="inline" style={{ marginTop: 8 }}>
              <button className="btn primary" disabled={!ready || !isTauri()} onClick={startSession}>Start Pi session</button>
              <button className="btn small ghost" disabled={!ready} onClick={() => copy(command, "SSH command")}>Copy SSH command</button>
            </div>
            <details className="connector-advanced">
              <summary>Show SSH command</summary>
              <div className="token-box"><code>{command}</code></div>
            </details>
            {started && <p role="status">{viewerOpened ? "The Pi sign-in window is open. Use the code from Terminal to connect." : "Unlock the vault in Terminal. RecallOS will open the Pi sign-in window when it is ready."}</p>}
          </li>
          <li>
            When Terminal says the workspace is ready, open the Pi viewer and enter the temporary code from Terminal.
            <div className="inline" style={{ marginTop: 8 }}>
              <button className="btn" disabled={!ready} onClick={openViewer}>Open Pi viewer</button>
              <span className="mono muted" style={{ fontSize: 12.5 }}>{viewer}</span>
            </div>
          </li>
          <li>Sign in and finish MFA. Download {entry.id === "outlook" ? "an approved EML message or ICS calendar file" : "an approved OneNote export, such as a PDF or scanned image"} to the workspace’s Downloads folder.</li>
          <li>
            Follow the Pi export guide to import a file while the vault is open. Press Ctrl+C in Terminal when you’re done to lock it.
            <p><DocsLink entry={entry} url="https://github.com/etphli/RecallOS/blob/main/docs/pi-interactive.md#import-an-approved-export" /></p>
          </li>
        </ol>
        <p className="muted" style={{ fontSize: 13 }}>
          Use the same steps when Microsoft asks you to sign in again. If port {PI_PORT} is busy on this computer, change the local port and open
          the new viewer address in your browser.
        </p>
        <div className="actions">
          {onConfirmation && service && <>
            {confirmedAt && <button type="button" className="btn ghost" disabled={saving} onClick={() => void confirm(false)}>Clear confirmation</button>}
            <button type="button" className="btn primary" disabled={saving} onClick={() => void confirm(true)}>
              {confirmedAt ? "Confirm again" : "I’m signed in"}
            </button>
          </>}
          <button className="btn ghost" onClick={onClose}>Close</button>
        </div>
      </div>
    </div>
  );
}
