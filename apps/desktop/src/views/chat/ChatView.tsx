import { useEffect, useRef, useState } from "react";
import Markdown from "react-markdown";
import remarkGfm from "remark-gfm";
import type { Proposal } from "../../api/types";
import type { ChatConnector } from "../../api/chat";
import { files as nativeFiles, isTauri, openSourceUrl } from "../../api/native";
import { domainColor, errText, services, useStore, type AssistantTurn, type Turn } from "../../state/store";
import { ChangeList, FileDiffCard, GraphDiffCard } from "./DiffCards";
import { ago, count } from "../../lib/format";
import { ChatControls, computerLabel, useChatControls } from "./ChatControls";
import { CATALOG } from "../connectors/catalog";
import { ConnectorLogo } from "../connectors/ConnectorLogo";
import { Toasts } from "../../components/Toasts";

const SUGGESTIONS_DEMO = [
  "merge Mod 6 Prac Report into Module 6 practical report",
  "move Minecraft server backups to projects",
  "set status of Cold War source analysis to started",
  "link Kinematics and projectile notes to Practice exam: Advanced Mechanics",
];
const SUGGESTIONS_LIVE = [
  "What's due this week, and which teacher do I ask about each?",
  "Show me newsletters and no-reply email",
  "What GitHub projects have I synced?",
];
const SUGGESTIONS_LOCAL = ["Help me turn a rough idea into a plan", "Explain a concept I’m studying", "Help me revise an attached draft"];

export function ChatView() {
  const turns = useStore((s) => s.turns);
  const mode = useStore((s) => s.mode);
  const hubUrl = useStore((s) => s.conn.url);
  const hubAvailable = useStore((s) => s.mode === "live" && !s.offline && !!s.me && !s.loadError);
  const sendChat = useStore((s) => s.sendChat);
  const setAttached = useStore((s) => s.setAttached);
  const [localChat, setLocalChat] = useState(() => turns.some((turn) => turn.role === "user" && turn.standalone));
  const native = isTauri();
  const canChooseLocal = native && mode === "demo";
  const codexChat = mode === "live" || (canChooseLocal && localChat);
  const controls = useChatControls(codexChat, hubUrl, hubAvailable, mode === "live" && !!hubUrl);
  const send = (text: string) => {
    if (controls.ready) void sendChat(text, codexChat ? controls.execution : undefined, codexChat && controls.autoApply);
  };
  const switchChat = canChooseLocal ? () => {
    setAttached(null);
    setLocalChat((local) => !local);
  } : undefined;
  const scrollRef = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const last = turns[turns.length - 1];
  const lastLen = last && last.role === "assistant" ? last.text.length + last.progress.length + last.summary.length : 0;

  useEffect(() => {
    const el = scrollRef.current;
    if (el && stick.current) el.scrollTop = el.scrollHeight;
  }, [turns.length, lastLen, last]);

  return (
    <div className="chat-view">
        <div
          className="chat-scroll"
          ref={scrollRef}
          onScroll={(e) => {
            const el = e.currentTarget;
            stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
          }}
        >
          <div className="chat-col">
            {turns.length === 0 && <Intro live={mode === "live"} standalone={codexChat && controls.standalone} send={send} ready={controls.ready} switchChat={switchChat} />}
            {turns.map((t) => (t.role === "user" ? <UserMsg key={t.id} turn={t} /> : <AssistantMsg key={t.id} turn={t} latest={t.id === last?.id} />))}
          </div>
        </div>
      <Toasts />
      <Composer send={send} ready={controls.ready} controls={codexChat ? controls : undefined} />
    </div>
  );
}

type SendProps = { send: (message: string) => void; ready: boolean };

function Intro({ live, standalone, ready, send, switchChat }: SendProps & { live: boolean; standalone: boolean; switchChat?: () => void }) {
  return (
    <div className="chat-intro">
      <h1>{standalone ? "Ask Codex" : live ? "Ask RecallOS" : "Change your graph by asking."}</h1>
      <p>
        {standalone
          ? "Chat through the Codex CLI on this computer. Attach a text file to discuss it or request an edit."
          : live
            ? "Find imported mail, assignments, and projects. Chat can also edit your graph or an attached text file, with Undo for applied edits."
            : "Ask Chat to edit nodes, links, or an attached text file. Applied edits stay in Chat with an Undo button."}
      </p>
      {!live && !standalone && <p className="muted" style={{ fontSize: 13.5 }}>Try one of the sample commands below. In the desktop app, you can choose your Codex model and speed.</p>}
      {switchChat && <button type="button" className="btn small" onClick={switchChat}>{standalone ? "Use sample Chat" : "Use local Codex"}</button>}
      <div className="suggestions">
        {(standalone ? SUGGESTIONS_LOCAL : live ? SUGGESTIONS_LIVE : SUGGESTIONS_DEMO).map((s) => (
          <button key={s} disabled={!ready} onClick={() => send(s)}>
            {s}
          </button>
        ))}
      </div>
    </div>
  );
}

function UserMsg({ turn }: { turn: Extract<Turn, { role: "user" }> }) {
  const nodes = useStore((s) => s.nodes);
  const domains = useStore((s) => s.domains);
  return (
    <div className="msg-user">
      {turn.text}
      {(turn.contextIds.length > 0 || turn.fileName) && (
        <div className="ctx">
          {turn.contextIds.map((id) => {
            const n = nodes.get(id);
            return (
              <span key={id} className="chip domain" style={{ "--c": domainColor(domains, n?.domain_id ?? "") } as React.CSSProperties}>
                {n?.title ?? id}
              </span>
            );
          })}
          {turn.fileName && <span className="chip">File: {turn.fileName}</span>}
        </div>
      )}
    </div>
  );
}

function AssistantMsg({ turn, latest }: { turn: AssistantTurn; latest: boolean }) {
  const cancel = useStore((s) => s.cancelChat);
  const streaming = turn.status === "streaming";
  return (
    <div className="msg-ai" aria-busy={streaming}>
      {turn.execution && <div className="turn-model">{[
        turn.execution.standalone ? `${computerLabel} without hub` : turn.execution.host === "local" ? computerLabel : "Paired hub",
        turn.execution.model ?? "Hub default",
        turn.execution.speed === "fast" ? "Fast" : "Standard",
        turn.execution.effort ? `Reasoning: ${turn.execution.effort}` : "Default reasoning",
      ].join(" · ")}</div>}
      {turn.progress.length > 0 && (
        <ul className="progress" aria-label="Progress">
          {turn.progress.map((p, i) => (
            <li key={i} className={streaming && i === turn.progress.length - 1 && !turn.text ? "active" : ""}>
              {p}
            </li>
          ))}
        </ul>
      )}
      {turn.summary ? (
        <details className="reasoning" open>
          <summary>Reasoning summary</summary>
          <MarkdownReply text={turn.summary} />
        </details>
      ) : turn.status === "done" && turn.execution ? (
        <p className="turn-model">Codex did not provide a reasoning summary for this turn.</p>
      ) : null}
      {(turn.text || streaming) && (
        <div className="text">
          <MarkdownReply text={turn.text} />
          {streaming && <span className="cursor" aria-hidden="true" />}
        </div>
      )}
      {!!turn.connectorContext?.length && (
        <details className="chat-connectors" open={latest}>
          <summary>{turn.connectorContext.map((connector) => connectorName(connector.id)).join(" · ")}</summary>
          {turn.connectorContext.map((connector) => <ChatConnectorAction key={connector.id} connector={connector} />)}
        </details>
      )}
      {turn.graph && <GraphDiffCard turnId={turn.id} card={turn.graph} />}
      {turn.file && <FileDiffCard turnId={turn.id} card={turn.file} />}
      {streaming && (
        <div className="msg-status">
          <span>Working{turn.pendingOps?.length ? `, ${turn.pendingOps.length} edit${turn.pendingOps.length > 1 ? "s" : ""} drafted` : ""}…</span>
          <button className="btn small" onClick={() => cancel(turn.id)}>Stop</button>
        </div>
      )}
      {turn.status === "cancelled" && <div className="msg-status">Stopped. Nothing was changed.</div>}
      {turn.status === "interrupted" && <div className="msg-status error">{turn.error}</div>}
      {turn.status === "error" && <div className="msg-status error">{turn.error}</div>}
    </div>
  );
}

const connectorName = (id: string) => CATALOG.find((entry) => entry.id === id)?.name ?? id;

function ChatConnectorAction({ connector }: { connector: ChatConnector }) {
  const offline = useStore((s) => s.offline);
  const openConnector = useStore((s) => s.openConnector);
  const [status, setStatus] = useState<"idle" | "queuing" | "queued">("idle");
  const name = connectorName(connector.id);
  const detail = {
    offline: "Worker offline", connected: "Connected", sign_in_needed: "Sign-in needed",
    last_sync_failed: "Last sync failed", ready: "Ready to sync",
  }[connector.worker_status ?? "ready"];
  const sync = async () => {
    const hub = services.hub;
    const current = useStore.getState();
    const sameWorkspace = () => useStore.getState().workspaceVersion === current.workspaceVersion;
    setStatus("queuing");
    try {
      const overview = await hub.connectorOverview();
      if (!sameWorkspace()) return;
      const worker = overview.workers.find((candidate) =>
        candidate.connector === connector.id && candidate.device === connector.sync_device
        && candidate.online && candidate.worker_authorized && candidate.available_domains.length
        && !useStore.getState().hiddenDomains.has(candidate.domain_id));
      if (!worker) throw new Error(`${name} is no longer ready to sync. Open Connectors for details.`);
      await hub.requestConnectorSync(worker);
      if (sameWorkspace()) {
        setStatus("queued");
        void useStore.getState().refreshConnectors(true);
      }
    } catch (error) {
      if (sameWorkspace()) {
        setStatus("idle");
        useStore.getState().toast(errText(error), "error");
      }
    }
  };
  return (
    <div className="chat-connector">
      <ConnectorLogo id={connector.id} name={name} />
      <div className="chat-connector-info">
        <strong>{name}</strong>
        <span>{connector.worker_status ? `${detail} · ` : ""}
          {connector.indexed_sources ? count(connector.indexed_sources, "indexed source") : "No imports in the selected domains"}
        </span>
      </div>
      {connector.can_sync && <button type="button" className="btn small" onClick={() => void sync()}
        disabled={offline || status !== "idle"} aria-label={`Sync ${name} now`}>
        {status === "queued" ? "Sync queued" : status === "queuing" ? "Queuing…" : "Sync now"}
      </button>}
      <button type="button" className="btn small ghost" onClick={() => openConnector(connector.id)} aria-label={`Open ${name} in Connectors`}>
        {connector.id === "outlook" && !connector.worker_status ? "Open Outlook import" : "Connector details"}
      </button>
    </div>
  );
}

function MarkdownReply({ text }: { text: string }) {
  return <div className="chat-markdown">
    <Markdown skipHtml disallowedElements={["img"]} remarkPlugins={[remarkGfm]} components={{
      a({ href, children }) {
        if (!href || !/^https?:\/\//i.test(href)) return <span>{children}</span>;
        return <a href={href} target="_blank" rel="noreferrer" onClick={event => {
          if (!isTauri()) return;
          event.preventDefault();
          void openSourceUrl(href).catch(error => useStore.getState().toast(errText(error), "error"));
        }}>{children}</a>;
      },
    }}>{text}</Markdown>
  </div>;
}

function Composer({ send, ready, controls }: SendProps & { controls?: ReturnType<typeof useChatControls> }) {
  const ctx = useStore((s) => s.draftContext);
  const setCtx = useStore((s) => s.setDraftContext);
  const attached = useStore((s) => s.attached);
  const setAttached = useStore((s) => s.setAttached);
  const nodes = useStore((s) => s.nodes);
  const domains = useStore((s) => s.domains);
  const selectedId = useStore((s) => s.selectedId);
  const toast = useStore((s) => s.toast);
  const [text, setText] = useState("");
  const taRef = useRef<HTMLTextAreaElement>(null);
  const fileInput = useRef<HTMLInputElement>(null);
  const native = !!controls && isTauri();
  const standalone = controls?.standalone === true;
  const suggested = selectedId && !ctx.includes(selectedId) ? nodes.get(selectedId) : undefined;

  useEffect(() => {
    taRef.current?.focus();
  }, []);

  const submit = () => {
    if (!text.trim() || !ready) return;
    void send(text);
    setText("");
    setCtx([]);
  };

  const pickFile = async () => {
    if (native) {
      const { workspaceVersion } = useStore.getState();
      try {
        const f = await nativeFiles.pick();
        if (f && workspaceVersion === useStore.getState().workspaceVersion) {
          setAttached({ fileId: f.fileId, path: f.path, name: f.name, text: f.text, demo: false });
        }
      } catch (e) {
        toast(errText(e), "error");
      }
    } else fileInput.current?.click();
  };

  return (
    <div className="composer">
      <div className="composer-inner">
        {attached && (
          <div className="attach-note">
            <span className="grow">
              <strong>{attached.name}</strong> ({attached.text.length.toLocaleString()} characters) will be sent with your next message so Codex can propose an edit.
              {controls?.autoApply ? " Changes will be applied automatically and can be undone." : " Approve the diff to write changes."}
            </span>
            <button className="btn small ghost" onClick={() => setAttached(null)}>Remove</button>
          </div>
        )}
        {!standalone && (ctx.length > 0 || suggested) && (
          <div className="composer-context" aria-label="Message context">
            {ctx.map(id => {
              const node = nodes.get(id);
              return (
                <span key={id} className="chip domain" style={{ "--c": domainColor(domains, node?.domain_id ?? "") } as React.CSSProperties}>
                  <span className="composer-context-name" title={node?.title}>{node?.title ?? id}</span>
                  <button type="button" className="composer-context-remove" onClick={() => setCtx(ctx.filter(value => value !== id))}
                    aria-label={`Remove ${node?.title ?? "node"}`}>×</button>
                </span>
              );
            })}
            {suggested && (
              <button type="button" className="composer-context-suggestion" title={`Add ${suggested.title} to context`}
                onClick={() => setCtx([...ctx, suggested.id])}>
                <span aria-hidden="true">+</span><span className="composer-context-name">{suggested.title}</span>
              </button>
            )}
          </div>
        )}
        <textarea
          ref={taRef}
          value={text}
          rows={1}
          placeholder={attached ? `Ask about ${attached.name} or describe an edit` : standalone ? "Message Codex" : "Ask about your graph or describe an edit"}
          aria-label="Message"
          onChange={(e) => {
            setText(e.target.value);
            e.currentTarget.style.height = "auto";
            e.currentTarget.style.height = `${e.currentTarget.scrollHeight}px`;
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
              e.preventDefault();
              submit();
            }
          }}
        />
        <div className="composer-toolbar">
          <div className="composer-tools">
            <button type="button" className="icon-btn composer-attach" onClick={pickFile}
              aria-label={attached ? "Change attached text file" : "Attach a text file"}
              title={attached ? "Change file" : "Attach a text file"}>
              <svg viewBox="0 0 18 18" fill="none" aria-hidden="true"><path d="M5.2 9.9 10.6 4.5a2.6 2.6 0 0 1 3.7 3.7l-6.5 6.5a3.6 3.6 0 0 1-5.1-5.1l6.1-6.1M5.5 10.4a1.3 1.3 0 0 0 1.8 1.8l5-5" stroke="currentColor" strokeWidth="1.35" strokeLinecap="round" strokeLinejoin="round" /></svg>
            </button>
            {controls && <>
              <ChatControls controls={controls} />
              <label className="chat-auto-apply" title="Automatically apply completed edits. You can undo them.">
                <input type="checkbox" checked={controls.autoApply} disabled={controls.updatingAutoApply} aria-label="Auto-apply edits"
                  onChange={e => controls.setAutoApply(e.target.checked)} />
                <span>{controls.autoApply ? "Auto-apply on" : "Auto-apply"}</span>
              </label>
            </>}
          </div>
          <input
            ref={fileInput}
            type="file"
            hidden
            accept=".md,.txt,.csv,.json,.yaml,.yml,.toml,.ts,.tsx,.js,.rs,.py,.html,.css"
            onChange={async (e) => {
              const f = e.target.files?.[0];
              e.target.value = "";
              if (!f) return;
              if (f.size > 256 * 1024) return toast("Pick a text file under 256 KB.", "error");
              const { workspaceVersion } = useStore.getState();
              const text = await f.text();
              if (workspaceVersion === useStore.getState().workspaceVersion) {
                setAttached({ fileId: `demo-file-${Date.now()}`, path: null, name: f.name, text, demo: true });
              }
            }}
          />
          <button type="button" className="btn primary composer-send" title="Send (Enter)" onClick={submit} disabled={!text.trim() || !ready}>
            <span>Send</span>
            <svg viewBox="0 0 16 16" fill="none" aria-hidden="true"><path d="M8 13V3m-4 4 4-4 4 4" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" /></svg>
          </button>
        </div>
      </div>
    </div>
  );
}

export function ChatSide() {
  const turns = useStore((s) => s.turns);
  const me = useStore((s) => s.me);
  const mode = useStore((s) => s.mode);
  const workspace = useStore((s) => s.workspaceVersion);
  const applyChanges = useStore((s) => s.applyChanges);
  const toast = useStore((s) => s.toast);
  const clear = useStore((s) => s.clearChat);
  const [proposals, setProposals] = useState<Proposal[] | null>(null);
  const [clients, setClients] = useState<Record<string, string>>({});

  const load = () =>
    services.hub.proposals().then(setProposals, () => setProposals([]));

  useEffect(() => {
    void load();
    if (me?.is_admin) services.hub.clients().then((cs) => setClients(Object.fromEntries(cs.map((c) => [c.id, c.name]))), () => {});
    const t = setInterval(load, 15000);
    return () => clearInterval(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [mode, me?.id]);

  const history = turns.filter((t): t is AssistantTurn => t.role === "assistant" && !!t.graph && ["applied", "reverted", "proposed"].includes(t.graph.state));

  return (
    <aside className="dock chat-side">
      <section className="dock-section">
        <h3>Waiting for review {proposals?.length ? `(${proposals.length})` : ""}</h3>
        {proposals === null && <p className="muted">Loading…</p>}
        {proposals?.length === 0 && <p className="muted" style={{ fontSize: 13.5 }}>Nothing pending. Edits from AI clients set to “propose only” appear here.</p>}
        {proposals?.map((p) => (
          <div className="proposal" key={p.id}>
            <div><span className="who">{clients[p.client_id] ?? p.client_id}</span> <span className="muted">{ago(p.created_at)}</span></div>
            <ChangeList changes={p.changes} />
            {me?.is_admin && (
              <div className="actions">
                <button
                  className="btn small primary"
                  onClick={async () => {
                    try {
                      const b = await services.hub.applyProposal(p.id);
                      if (useStore.getState().workspaceVersion !== workspace) return;
                      applyChanges(b.changes);
                      toast("Proposal applied", "success");
                    } catch (e) {
                      if (useStore.getState().workspaceVersion !== workspace) return;
                      toast(errText(e), "error");
                    }
                    void load();
                  }}
                >
                  Apply
                </button>
                <button
                  className="btn small"
                  onClick={async () => {
                    try {
                      await services.hub.rejectProposal(p.id);
                    } catch (e) {
                      if (useStore.getState().workspaceVersion !== workspace) return;
                      toast(errText(e), "error");
                    }
                    if (useStore.getState().workspaceVersion === workspace) void load();
                  }}
                >
                  Reject
                </button>
              </div>
            )}
          </div>
        ))}
      </section>
      <section className="dock-section">
        <h3>This session</h3>
        {history.length === 0 ? (
          <p className="muted" style={{ fontSize: 13.5 }}>Edits you apply from chat are listed here.</p>
        ) : (
          <ul className="history">
            {history.map((t) => (
              <li key={t.id}>
                <span className="state-pill" data-state={t.graph!.state}>{t.graph!.state === "reverted" ? "Undone" : t.graph!.state === "proposed" ? "Proposed" : "Applied"}</span>
                <span>{count((t.graph!.applied ?? t.graph!.preview)?.changes.length ?? 0, "change")}</span>
              </li>
            ))}
          </ul>
        )}
        {turns.length > 0 && (
          <button className="btn small ghost" style={{ marginTop: 10, paddingLeft: 0 }} onClick={clear}>
            Clear conversation
          </button>
        )}
      </section>
    </aside>
  );
}
