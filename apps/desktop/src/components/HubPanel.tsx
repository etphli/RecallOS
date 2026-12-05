import { useChatControls, computerLabel, effortLabels } from "../views/chat/ChatControls";
import { useEffect, useRef, useState } from "react";
import { errText, services, useStore } from "../state/store";
import { isTauri } from "../api/transport";
import { autostart, openSourceUrl, watches } from "../api/native";
import { getChatModels } from "../api/chat";
import { HubClient } from "../api/hub";
import type { AiModelStatus } from "../api/types";

export function HubPanel() {
  const open = useStore((s) => s.hubPanelOpen);
  const setOpen = useStore((s) => s.setHubPanel);
  const mode = useStore((s) => s.mode);
  const conn = useStore((s) => s.conn);
  const me = useStore((s) => s.me);
  const offline = useStore((s) => s.offline);
  const connect = useStore((s) => s.connect);
  const disconnect = useStore((s) => s.disconnect);
  const reloadGraph = useStore((s) => s.reloadGraph);
  const [url, setUrl] = useState(conn.url ?? "");
  const [token, setToken] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [startAtLogin, setStartAtLogin] = useState<boolean | null>(null);
  const ref = useRef<HTMLDivElement>(null);
  const native = isTauri();

  useEffect(() => {
    setUrl(conn.url ?? "");
    setToken("");
  }, [conn.url]);

  useEffect(() => {
    if (!open) return;
    setError(null);
    if (native) autostart.status().then(setStartAtLogin, () => setStartAtLogin(null));
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && setOpen(false);
    const onDown = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node) && !(e.target as HTMLElement).closest(".conn")) setOpen(false);
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("mousedown", onDown);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("mousedown", onDown);
    };
  }, [open, native, setOpen]);

  if (!open) return null;

  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (err) {
      setError(errText(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="popover" ref={ref} role="dialog" aria-label="Hub connection">
      {mode === "live" ? (
        <>
          <h2>{offline ? "Showing cached data" : "Connected to your hub"}</h2>
          <p>{offline ? "The hub isn't reachable. Reads come from the encrypted cache on this device; edits wait until it's back." : "Reads and edits go to your hub. Domain grants are enforced there."}</p>
          <dl className="kv">
            <dt>Hub</dt>
            <dd className="mono">{conn.url}</dd>
            <dt>Signed in as</dt>
            <dd>{me?.name ?? "…"}{me?.is_admin ? " (administrator)" : ""}</dd>
            <dt>Domains</dt>
            <dd>{me?.allowed_domains.join(", ")}</dd>
            <dt>Writes</dt>
            <dd>{me?.write_policy.replace(/_/g, " ")}</dd>
          </dl>
        </>
      ) : (
        <>
          <h2>{conn.status === "disconnected" ? "Pair your hub again" : "Connect your hub"}</h2>
          <p>
            You're looking at a demo workspace with sample data. Pair this device with your RecallOS hub to see your own graph.
          </p>
          {conn.note && <p className="form-error">{conn.note}</p>}
          {native ? (
            <form onSubmit={(e) => {
              e.preventDefault();
              void run(async () => {
                await connect(url, token);
                setToken("");
              });
            }}>
              <div className="form-row">
                <label htmlFor="hub-url">Hub address</label>
                <input id="hub-url" className="field mono" placeholder="https://recallos.your-tailnet.ts.net" value={url} onChange={(e) => setUrl(e.target.value)} required autoFocus />
              </div>
              <div className="form-row">
                <label htmlFor="hub-token">Device token</label>
                <input id="hub-token" className="field mono" type="password" placeholder="Paste the token from your hub" value={token} onChange={(e) => setToken(e.target.value)} required />
              </div>
              {error && <p className="form-error">{error}</p>}
              <button className="btn primary" disabled={busy || !url || !token} style={{ width: "100%" }}>
                {busy ? "Connecting…" : conn.status === "disconnected" ? "Pair hub" : "Connect hub"}
              </button>
            </form>
          ) : (
            <p>Open the RecallOS desktop app to pair a hub. The browser preview only runs the demo.</p>
          )}
        </>
      )}
      {mode === "live" && native && <AISettings key={conn.url} url={conn.url} />}
      {native && startAtLogin !== null && (
        <label className="check" style={{ marginTop: 14 }}>
          <input
            type="checkbox"
            checked={startAtLogin}
            onChange={(e) => autostart.set(e.target.checked).then(setStartAtLogin, (err) => setError(errText(err)))}
          />
          Start RecallOS in the menu bar at login
        </label>
      )}
      {mode === "live" && (
        <div style={{ display: "flex", gap: 8, marginTop: 14 }}>
          <button className="btn" disabled={busy} onClick={() => void run(() => reloadGraph(true))}>
            Refresh graph
          </button>
          <button className="btn danger" disabled={busy} onClick={() => void run(disconnect)}>
            Disconnect this device
          </button>
        </div>
      )}
      <p className="hub-trailers">
        <a href="https://etphli.github.io/RecallOS/#trailers" target="_blank" rel="noreferrer" onClick={(event) => {
          if (!native) return;
          event.preventDefault();
          void openSourceUrl(event.currentTarget.href).catch(() => useStore.getState().toast("Couldn’t open the trailers in your browser.", "error"));
        }}>Watch the RecallOS trailers</a>
      </p>
      {error && mode === "live" && <p className="form-error" style={{ marginTop: 10 }}>{error}</p>}
    </div>
  );
}

function AISettings({ url }: { url: string | null }) {
  const ai = useChatControls(true, url);
  return <fieldset><legend>AI settings</legend>
    <h4>Chat defaults</h4>
    <p>Saved for future Chat turns on this device. Choose This Mac to use your local Codex login.</p>
    <label className="form-row">Default chat host <select className="field" value={ai.host} onChange={e => ai.setHost(e.target.value === "hub" ? "hub" : "local")}>
      <option value="local">{computerLabel}</option><option value="hub">Paired hub</option>
    </select></label>
    {ai.host === "local" && <label className="form-row"><input type="checkbox" checked={!ai.standalone}
      onChange={event => ai.setHubContext(event.target.checked)} /> Use hub context by default</label>}
    <label className="form-row">Default chat model <select className="field" disabled={!ai.catalog} value={ai.model?.id ?? ""} onChange={e => ai.setModel(e.target.value)}>
      {!ai.catalog && <option value="">{ai.loading ? "Loading models…" : "Unavailable"}</option>}
      {ai.catalog?.models.map(m => <option key={m.id} value={m.id}>{m.label}</option>)}
    </select></label>
    <label className="form-row">Default speed <select className="field" disabled={!ai.model} value={ai.speed} onChange={e => ai.setSpeed(e.target.value === "fast" ? "fast" : "standard")}>
      <option value="standard">Standard</option><option value="fast" disabled={!ai.model?.supports_fast}>Fast</option>
    </select></label>
    <label className="form-row">Default reasoning <select className="field" disabled={!ai.efforts.length} value={ai.effort ?? ""} onChange={e => ai.setEffort(e.target.value || undefined)}>
      <option value="">Model default</option>
      {ai.efforts.map(effort => <option key={effort} value={effort}>{effortLabels[effort] ?? effort}</option>)}
    </select></label>
    {ai.error && <p role="status">{ai.error} <button className="btn small" onClick={ai.retry}>Retry</button></p>}
    <AIModelStatus key={url} />
  </fieldset>;
}

function modelDescription(status: AiModelStatus): string {
  if (status.state === "available") return status.model;
  return status.state === "disabled" ? "Off" : "Model unavailable";
}

function AIModelStatus() {
  const workspaceVersion = useStore(s => s.workspaceVersion);
  const online = useStore(s => s.conn.status === "online");
  const [refresh, setRefresh] = useState(0);
  const [rows, setRows] = useState<{ hubChat: string; background: string; folders: string } | null>(null);
  useEffect(() => {
    let active = true;
    const hubRequest = online ? new HubClient(services.hub.transport).aiStatus() : Promise.reject(new Error("Offline"));
    void Promise.allSettled([hubRequest, watches.list(), getChatModels("local")]).then(([hub, folders, local]) => {
      if (!active) return;
      const hubError = online ? "Status unavailable on this hub" : "Hub offline";
      const localModel = local.status === "fulfilled" ? local.value.default_model : "Codex default";
      const sortingWatches = folders.status === "fulfilled" ? folders.value.filter(watch => watch.aiSorted) : [];
      const folderModels = Array.from(new Set(sortingWatches.map(watch => watch.sortOptions
        ? `${watch.sortOptions.model ?? localModel} (${watch.sortOptions.speed === "fast" ? "Fast" : "Standard"})`
        : "Model unavailable")));
      setRows({
        hubChat: hub.status === "fulfilled" ? modelDescription(hub.value.chat) : hubError,
        background: hub.status === "fulfilled" ? modelDescription(hub.value.background) : hubError,
        folders: folders.status === "rejected" ? "Watch status unavailable" : folderModels.join(", ") || "Off",
      });
    });
    return () => { active = false; };
  }, [online, refresh, workspaceVersion]);
  return <section className="ai-model-status" aria-label="AI model status">
    <div className="inline">
      <h4>AI model status</h4>
      <button className="btn small ghost" onClick={() => { setRows(null); setRefresh(value => value + 1); }}>Refresh</button>
    </div>
    <dl>
      <dt>Chat default on paired hub</dt><dd>{rows?.hubChat ?? "Checking…"}</dd>
      <dt>Background worker on paired hub</dt><dd>{rows?.background ?? "Checking…"}</dd>
      <dt>Folder sorting on this computer</dt><dd>{rows?.folders ?? "Checking…"}</dd>
    </dl>
  </section>;
}
