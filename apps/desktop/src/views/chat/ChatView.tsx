import { useEffect, useRef, useState } from "react";
import type { Proposal } from "../../api/types";
import { files as nativeFiles, isTauri } from "../../api/native";
import { domainColor, errText, services, useStore, type AssistantTurn, type Turn } from "../../state/store";
import { ChangeList, FileDiffCard, GraphDiffCard } from "./DiffCards";
import { ago, count } from "../../lib/format";
import { ChatControls, computerLabel, useChatControls } from "./ChatControls";

const SUGGESTIONS_DEMO = [
  "merge Mod 6 Prac Report into Module 6 practical report",
  "move Minecraft server backups to projects",
  "set status of Cold War source analysis to started",
  "link Kinematics and projectile notes to Practice exam: Advanced Mechanics",
];
const SUGGESTIONS_LIVE = [
  "What's due this week, and which teacher do I ask about each?",
  "Merge any duplicate assignments you can find in school",
  "Link my Software Engineering project notes to the RecallOS repo",
];

export function ChatView() {
  const turns = useStore((s) => s.turns);
  const mode = useStore((s) => s.mode);
  const hubUrl = useStore((s) => s.conn.url);
  const sendChat = useStore((s) => s.sendChat);
  const controls = useChatControls(mode === "live", hubUrl);
  const send = (text: string) => {
    if (controls.ready) void sendChat(text, mode === "live" ? controls.execution : undefined);
  };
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
            {turns.length === 0 && <Intro live={mode === "live"} send={send} ready={controls.ready} />}
            {turns.map((t) => (t.role === "user" ? <UserMsg key={t.id} turn={t} /> : <AssistantMsg key={t.id} turn={t} />))}
          </div>
        </div>
      <Composer send={send} ready={controls.ready} controls={mode === "live" ? controls : undefined} />
    </div>
  );
}

type SendProps = { send: (message: string) => void; ready: boolean };

function Intro({ live, ready, send }: SendProps & { live: boolean }) {
  return (
    <div className="chat-intro">
      <h1>Change your graph by asking.</h1>
      <p>
        Chat proposes edits to nodes, links and domains, and you see exactly what changes before anything is written. Applied edits lock the
        fields you touched and can be undone in one click. Attach a text file to have it edited too.
      </p>
      {!live && <p className="muted" style={{ fontSize: 13.5 }}>Try one of the sample commands below. In the paired desktop app, you can choose your Codex model and speed.</p>}
      <div className="suggestions">
        {(live ? SUGGESTIONS_LIVE : SUGGESTIONS_DEMO).map((s) => (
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

function AssistantMsg({ turn }: { turn: AssistantTurn }) {
  const cancel = useStore((s) => s.cancelChat);
  const streaming = turn.status === "streaming";
  const [open, setOpen] = useState(false);
  return (
    <div className="msg-ai" aria-busy={streaming}>
      {turn.execution && <div className="turn-model">{[
        turn.execution.host === "local" ? computerLabel : "Paired hub",
        turn.execution.model ?? "Hub default",
        turn.execution.speed === "fast" ? "Fast" : "Standard",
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
      {(turn.summary || turn.status === "done") && (
        <details className="reasoning" open={open || (streaming && !turn.text)} onToggle={(e) => setOpen((e.target as HTMLDetailsElement).open)}>
          <summary>Reasoning summary</summary>
          <p>{turn.summary || "The provider finished this turn without a public reasoning summary."}</p>
        </details>
      )}
      {(turn.text || streaming) && (
        <div className="text">
          {turn.text}
          {streaming && <span className="cursor" aria-hidden="true" />}
        </div>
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
  const native = isTauri() && useStore.getState().mode === "live";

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
              Nothing is written until you approve the diff.
            </span>
            <button className="btn small ghost" onClick={() => setAttached(null)}>Remove</button>
          </div>
        )}
        <textarea
          ref={taRef}
          value={text}
          rows={1}
          placeholder={attached ? `Describe the change to ${attached.name}` : "Ask for an edit, like “merge the two chemistry prac reports”"}
          aria-label="Message"
          onChange={(e) => {
            setText(e.target.value);
            e.currentTarget.style.height = "auto";
            e.currentTarget.style.height = `${e.currentTarget.scrollHeight}px`;
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              submit();
            }
          }}
        />
        <div className="row">
          {controls && <ChatControls controls={controls} />}
          {ctx.map((id) => {
            const n = nodes.get(id);
            return (
              <span key={id} className="chip domain" style={{ "--c": domainColor(domains, n?.domain_id ?? "") } as React.CSSProperties}>
                {n?.title ?? id}
                <button className="btn ghost small" style={{ height: 18, padding: "0 2px" }} onClick={() => setCtx(ctx.filter((x) => x !== id))} aria-label={`Remove ${n?.title}`}>
                  ✕
                </button>
              </span>
            );
          })}
          {selectedId && !ctx.includes(selectedId) && nodes.get(selectedId) && (
            <button className="btn small ghost" onClick={() => setCtx([...ctx, selectedId])}>
              Use “{nodes.get(selectedId)!.title.slice(0, 28)}”
            </button>
          )}
          <button className="btn small ghost" onClick={pickFile}>{attached ? "Change file" : "Attach a text file"}</button>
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
          <span className="grow" />
          <span className="muted" style={{ fontSize: 12 }}>Enter to send</span>
          <button className="btn primary" onClick={submit} disabled={!text.trim() || !ready}>Send</button>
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
