import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { getChatModels, type ChatCatalog, type ChatExecution, type ChatHost, type ChatSpeed } from "../../api/chat";
import { HubError } from "../../api/transport";
import { files } from "../../api/native";
import { errText, useStore } from "../../state/store";

type Choice = Omit<ChatExecution, "host" | "standalone" | "cachedContext">;
type Preferences = { host: ChatHost; local: Choice; hub: Choice; hubContext: boolean };
const standard: Choice = { speed: "standard" };
export const computerLabel = /Mac/i.test(navigator.platform) ? "This Mac" : "This computer";

function load(key: string): Preferences {
  const defaults: Preferences = { host: computerLabel === "This Mac" ? "local" : "hub", local: standard, hub: standard, hubContext: true };
  try {
    const value = JSON.parse(localStorage.getItem(key) ?? "null");
    if (value?.host !== "local" && value?.host !== "hub") return defaults;
    const choice = (host: ChatHost): Choice => ({
      model: typeof value[host]?.model === "string" ? value[host].model : undefined,
      speed: value[host]?.speed === "fast" ? "fast" : "standard",
      effort: typeof value[host]?.effort === "string" ? value[host].effort : undefined,
    });
    return { host: value.host, local: choice("local"), hub: choice("hub"), hubContext: value.hubContext !== false };
  } catch {
    return defaults;
  }
}

export const localSortOptions = (url: string | null) => {
  const { model, speed } = load("recallos.chat.preferences." + (url ?? "demo")).local;
  return { model, speed };
};

type CatalogState = { host: ChatHost; catalog?: ChatCatalog; error?: string; legacy?: boolean };

export function useChatControls(live: boolean, hubUrl: string | null, hubAvailable = true, hubPaired = hubAvailable) {
  const key = "recallos.chat.preferences." + (hubUrl ?? "demo");
  const [prefs, setPrefs] = useState(() => load(key));
  const [result, setResult] = useState<CatalogState | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [autoApply, setAutoApplyState] = useState(false);
  const [updatingAutoApply, setUpdatingAutoApply] = useState(false);
  const host = hubAvailable ? prefs.host : "local";
  const standalone = host === "local" && (!hubPaired || !prefs.hubContext);

  useEffect(() => {
    if (!live) return;
    let current = true;
    const refresh = () => { void files.autoApply().then(enabled => {
      if (current) setAutoApplyState(enabled);
    }).catch(() => { if (current) setAutoApplyState(false); }); };
    refresh();
    window.addEventListener("recallos-chat-auto-apply", refresh);
    return () => { current = false; window.removeEventListener("recallos-chat-auto-apply", refresh); };
  }, [live]);

  async function setAutoApply(enabled: boolean) {
    setUpdatingAutoApply(true);
    try {
      setAutoApplyState(await files.autoApply(enabled));
      window.dispatchEvent(new Event("recallos-chat-auto-apply"));
    } catch (error) {
      useStore.getState().toast(errText(error), "error");
    } finally {
      setUpdatingAutoApply(false);
    }
  }

  useEffect(() => {
    if (!live) return;
    let current = true;
    setResult(null);
    getChatModels(host).then((catalog) => {
      if (!catalog?.models?.length) throw new Error("Codex did not return any available models.");
      if (current) setResult({ host, catalog });
    }).catch((error) => {
      if (!current) return;
      const legacy = host === "hub" && error instanceof HubError && error.status === 404;
      setResult({ host, legacy, error: legacy ? "Update the hub to choose its model and speed." : error.message || "Could not load Codex models." });
    });
    return () => { current = false; };
  }, [host, live, attempt]);

  useEffect(() => {
    const refresh = () => setPrefs(load(key));
    refresh();
    window.addEventListener("recallos-chat-settings", refresh);
    return () => window.removeEventListener("recallos-chat-settings", refresh);
  }, [key]);

  function save(next: Preferences) {
    setPrefs(next);
    try { localStorage.setItem(key, JSON.stringify(next)); window.dispatchEvent(new Event("recallos-chat-settings")); } catch { /* Keep this session's selection. */ }
  }

  const current = result?.host === host ? result : null;
  const catalog = current?.catalog;
  const selected = prefs[host];
  const model = catalog?.models.find(item => item.id === selected.model)
    ?? catalog?.models.find(item => item.id === catalog.default_model)
    ?? catalog?.models[0];
  const speed = model?.supports_fast ? selected.speed : "standard";
  const efforts = model?.reasoning_efforts ?? [];
  const effort = selected.effort && efforts.includes(selected.effort) ? selected.effort : undefined;
  const execution: ChatExecution = { host, model: model?.id, speed, ...(effort ? { effort } : {}), ...(standalone ? { standalone: true } : {}) };

  return {
    host, catalog, model, speed, effort, efforts, execution, hubAvailable, hubPaired, standalone,
    ready: !live || !!model || !!current?.legacy,
    loading: live && !current,
    error: current?.error,
    setHost: (host: ChatHost) => save({ ...prefs, host }),
    setHubContext: (hubContext: boolean) => save({ ...prefs, hubContext }),
    setModel: (id: string) => {
      const next = catalog?.models.find(item => item.id === id);
      if (next) save({ ...prefs, [host]: { model: id, speed: next.supports_fast ? speed : "standard", effort: next.reasoning_efforts?.includes(effort ?? "") ? effort : undefined } });
    },
    setSpeed: (speed: ChatSpeed) => save({ ...prefs, [host]: { model: model?.id, speed, effort } }),
    setEffort: (effort: string | undefined) => save({ ...prefs, [host]: { model: model?.id, speed, effort } }),
    autoApply, setAutoApply, updatingAutoApply,
    retry: () => { setResult(null); setAttempt(value => value + 1); },
  };
}

type Controls = ReturnType<typeof useChatControls>;
const hosts: { id: ChatHost; label: string }[] = [
  { id: "local", label: computerLabel },
  { id: "hub", label: "Paired hub" },
];

export const effortLabels: Record<string, string> = { none: "None", minimal: "Minimal", low: "Low", medium: "Medium", high: "High", xhigh: "Extra high", max: "Maximum", ultra: "Ultra" };

/** Composer model picker: one trigger, a searchable model list, a host column and the speed switch. */
export function ChatControls({ controls }: { controls: Controls }) {
  const { host, model, speed, catalog, error, loading } = controls;
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const id = useId();
  const hostLabel = hosts.find(item => item.id === host)!.label;
  const terms = query.trim().toLowerCase();
  const models = (catalog?.models ?? []).filter(item =>
    !terms || item.id.toLowerCase().includes(terms) || item.label.toLowerCase().includes(terms));
  const current = models[Math.min(active, models.length - 1)];

  function close(restore: boolean) {
    setOpen(false);
    setQuery("");
    if (restore) trigger.current?.focus();
  }

  // Open on the selected model; re-centre whenever the list for this host arrives or the query changes.
  useEffect(() => {
    if (!open) return;
    const index = models.findIndex(item => item.id === model?.id);
    setActive(terms ? 0 : Math.max(index, 0));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, terms, catalog, host]);
  useEffect(() => { if (open) search.current?.focus(); }, [open]);
  useEffect(() => {
    if (!open) return;
    const away = (event: PointerEvent) => {
      const target = event.target as Node;
      if (!panel.current?.contains(target) && !trigger.current?.contains(target)) close(false);
    };
    document.addEventListener("pointerdown", away);
    return () => document.removeEventListener("pointerdown", away);
  }, [open]);
  useEffect(() => {
    if (current) list.current?.querySelector(`[data-id="${CSS.escape(current.id)}"]`)?.scrollIntoView({ block: "nearest" });
  }, [current?.id]);

  function choose(next: string) {
    controls.setModel(next);
    close(true);
  }

  function onKey(event: KeyboardEvent<HTMLDivElement>) {
    if (event.nativeEvent.isComposing) return;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      close(true);
      return;
    }
    if (event.target !== search.current) return;
    const last = models.length - 1;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      if (last < 0) return;
      const from = Math.min(active, last);
      setActive(event.key === "ArrowDown" ? (from >= last ? 0 : from + 1) : (from <= 0 ? last : from - 1));
    } else if (event.key === "Home" || event.key === "End") {
      event.preventDefault();
      setActive(event.key === "Home" ? 0 : Math.max(last, 0));
    } else if (event.key === "Enter") {
      // Enter belongs to the picker while it is open; it never reaches the composer's send.
      event.preventDefault();
      event.stopPropagation();
      if (current) choose(current.id);
    }
  }

  const status = loading ? "Loading models…" : error ? (controls.catalog ? error : "Unavailable") : model?.label || model?.id || "Default";

  return (
    <>
      <span className="model-picker">
        <button
          ref={trigger}
          type="button"
          className="model-trigger"
          aria-haspopup="dialog"
          aria-expanded={open}
          aria-controls={open ? id + "-panel" : undefined}
          aria-label={`Model: ${status}, ${speed === "fast" ? "Fast" : "Standard"} speed, on ${hostLabel}${controls.standalone ? ", without hub context" : ""}`}
          onClick={() => (open ? close(true) : setOpen(true))}
        >
          <span className="model-trigger-host">{host === "hub" ? "Hub" : hostLabel}</span>
          <span className="model-trigger-name" data-pending={loading || !model || undefined}>{status}</span>
          {speed === "fast" && <span className="model-trigger-fast"><Bolt />Fast</span>}
          <svg className="model-trigger-caret" width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"><path d="M2.5 3.75 5 6.25l2.5-2.5" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round" /></svg>
        </button>
      </span>
      {open && (
        <div
          ref={panel}
          id={id + "-panel"}
          className="model-panel"
          role="dialog"
          aria-label="Choose model and speed"
          onKeyDown={onKey}
          onBlur={event => {
            const next = event.relatedTarget as Node | null;
            if (next && !panel.current?.contains(next) && !trigger.current?.contains(next)) close(false);
          }}
        >
          <div className="model-panel-main">
            <div className="model-search">
              <svg width="13" height="13" viewBox="0 0 16 16" aria-hidden="true"><circle cx="7" cy="7" r="4.75" fill="none" stroke="currentColor" strokeWidth="1.4" /><path d="m10.5 10.5 3 3" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" /></svg>
              <input
                ref={search}
                type="text"
                role="combobox"
                aria-label="Search models"
                aria-expanded={models.length > 0}
                aria-controls={id + "-list"}
                aria-autocomplete="list"
                aria-activedescendant={current ? `${id}-option-${current.id}` : undefined}
                placeholder="Search models…"
                enterKeyHint="go"
                spellCheck={false}
                autoComplete="off"
                value={query}
                onChange={event => setQuery(event.target.value)}
              />
            </div>
            <div ref={list} id={id + "-list"} className="model-list" role="listbox" aria-label={`Models on ${hostLabel}`}>
              {loading && <p className="model-note">Loading models from {hostLabel}…</p>}
              {!loading && error && (
                <div className="model-note" role="status">
                  {error}
                  {!controls.catalog && <button type="button" className="model-note-action" onClick={controls.retry}>Retry</button>}
                </div>
              )}
              {!loading && catalog && models.length === 0 && <p className="model-note">No models match “{query.trim()}”.</p>}
              {models.map(item => {
                const selected = item.id === model?.id;
                return (
                  <div
                    key={item.id}
                    id={`${id}-option-${item.id}`}
                    data-id={item.id}
                    role="option"
                    aria-selected={selected}
                    data-active={item.id === current?.id || undefined}
                    className="model-option"
                    onPointerMove={() => setActive(models.indexOf(item))}
                    onClick={() => choose(item.id)}
                  >
                    <span className="model-option-name">{item.label || item.id}</span>
                    <span className="model-option-meta">
                      {item.label && item.label !== item.id && <span className="model-option-id">{item.id}</span>}
                      {item.supports_fast && <span className="model-option-tag"><Bolt />Fast available</span>}
                      {item.id === catalog?.default_model && <span className="model-option-tag">Default</span>}
                    </span>
                    {selected && <svg className="model-option-check" width="14" height="14" viewBox="0 0 16 16" aria-hidden="true"><path d="m3.5 8.5 3 3 6-7" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" /></svg>}
                  </div>
                );
              })}
            </div>
          </div>
          <div className="model-hosts" role="group" aria-label="Run on">
            <span className="model-panel-label" aria-hidden="true">Run on</span>
            {hosts.map(item => (
              <button key={item.id} type="button" aria-pressed={item.id === host} disabled={item.id === "hub" && !controls.hubAvailable}
                onClick={() => controls.setHost(item.id)}>
                <span className="model-host-dot" data-host={item.id} />
                {item.label}
              </button>
            ))}
            {host === "local" && (controls.hubPaired
              ? <label className="model-hub-context"><input type="checkbox" checked={!controls.standalone}
                  onChange={(event) => controls.setHubContext(event.target.checked)} /> Use hub context</label>
              : <span className="model-hub-context">Chat without a hub</span>)}
          </div>
          <div className="model-speed" role="group" aria-label="Speed">
            <span className="model-panel-label" aria-hidden="true">Speed</span>
            <span className="seg">
              <button type="button" aria-pressed={speed === "standard"} disabled={!model} onClick={() => controls.setSpeed("standard")}>Standard</button>
              <button type="button" aria-pressed={speed === "fast"} disabled={!model?.supports_fast} onClick={() => controls.setSpeed("fast")}><Bolt />Fast</button>
            </span>
            <span className="model-speed-note">
              {!model ? "Choose a model first." : model.supports_fast ? "Fast requests Codex’s priority service tier." : `${model.label || model.id} runs at standard speed only.`}
            </span>
          </div>
          {controls.efforts.length > 0 && <div className="model-speed model-reasoning" role="group" aria-label="Reasoning effort">
            <span className="model-panel-label" aria-hidden="true">Reasoning</span>
            <span className="seg reasoning-options">
              <button type="button" aria-pressed={!controls.effort} onClick={() => controls.setEffort(undefined)}>Default</button>
              {controls.efforts.map(effort => <button key={effort} type="button" aria-pressed={controls.effort === effort}
                onClick={() => controls.setEffort(effort)}>{effortLabels[effort] ?? effort}</button>)}
            </span>
          </div>}
        </div>
      )}
      {error && !open && (
        <div className="chat-catalog-status" role="status">
          {error} <button type="button" onClick={controls.retry}>Retry</button>
        </div>
      )}
    </>
  );
}

function Bolt() {
  return <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"><path d="M5.8.8 1.9 5.6h2.6L4 9.2l3.9-4.8H5.3z" fill="currentColor" /></svg>;
}
