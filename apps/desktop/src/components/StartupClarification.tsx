import { useCallback, useEffect, useRef, useState } from "react";
import type { HubClient } from "../api/hub";
import { HubError } from "../api/transport";
import type { Clarification, ClarificationDeferral, Domain } from "../api/types";
import { services, useStore } from "../state/store";
import { connectorName } from "./NodeParts";
import { sourceExcerpt } from "../lib/format";
import { useNeighborhood } from "./useNeighborhood";
import "./startupClarification.css";

type Prompt = { hub: HubClient; question: Clarification; domains: Domain[] };
type Answer = { kind: "resolve"; domain: string } | { kind: "defer"; action: ClarificationDeferral };

export function StartupClarification() {
  const ready = useStore((state) =>
    state.booted && !state.loading && !state.loadError && !state.offline
    && state.conn.status !== "disconnected" && state.conn.status !== "offline"
    && state.me?.write_policy === "auto_with_undo",
  );
  return ready ? <ClarificationPrompt hub={services.hub} /> : null;
}

function ClarificationPrompt({ hub }: { hub: HubClient }) {
  const [prompt, setPrompt] = useState<Prompt | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<{ revision: string; text: string } | null>(null);
  const generation = useRef(0);
  const saving = useRef(false);

  const refresh = useCallback(async () => {
    if (saving.current) return;
    const request = ++generation.current;
    try {
      const { clarifications, domains } = await hub.clarifications({ limit: 1 });
      if (generation.current !== request || services.hub !== hub) return;
      const [question] = clarifications;
      setPrompt(question ? { hub, question, domains } : null);
    } catch {
      if (generation.current === request) setPrompt(null);
    }
  }, [hub]);

  useEffect(() => {
    setBusy(false);
    setError(null);
    void refresh();
    const onVisible = () => {
      if (document.visibilityState === "visible") void refresh();
    };
    window.addEventListener("focus", onVisible);
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      ++generation.current;
      saving.current = false;
      window.removeEventListener("focus", onVisible);
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, [refresh]);

  if (!prompt || prompt.hub !== hub) return null;
  const { question, domains } = prompt;

  async function answer(choice: Answer) {
    if (saving.current || services.hub !== hub) return;
    const workspace = useStore.getState().workspaceVersion;
    const paired = () => services.hub === hub && useStore.getState().workspaceVersion === workspace;
    const request = ++generation.current;
    saving.current = true;
    setBusy(true);
    setError(null);
    const current = () => generation.current === request && paired();
    const finish = () => {
      saving.current = false;
      setBusy(false);
    };
    try {
      if (choice.kind === "resolve") {
        const batch = await hub.resolveClarification(question, choice.domain);
        if (!current()) return;
        const { applyChanges, toast } = useStore.getState();
        applyChanges(batch.changes);
        toast("Domain confirmed", "success", {
          label: "Undo",
          run: async () => {
            if (!paired()) return;
            try {
              const result = await hub.revert(batch.batch_id);
              if (!paired()) return;
              useStore.getState().applyChanges(result.changes);
              void refresh();
            } catch {
              if (paired()) toast("Couldn't undo the domain choice", "error");
            }
          },
        });
      } else {
        await hub.deferClarification(question, choice.action);
        if (!current()) return;
      }
      finish();
      setPrompt(null);
    } catch (cause) {
      if (!current()) return;
      finish();
      if (cause instanceof HubError && (cause.code === "not_found" || cause.code === "conflict")) {
        setPrompt(null);
        void useStore.getState().reloadGraph();
      } else if (cause instanceof HubError && cause.code === "unauthorized") {
        setPrompt(null);
      } else if (cause instanceof HubError && cause.code === "forbidden") {
        setError({ revision: question.revision, text: "Choose a different domain or try again later." });
        void refresh();
      } else {
        setError({ revision: question.revision, text: "Couldn't save your choice. Try again." });
      }
    }
  }

  return <QuestionCard
    key={`${question.node_id}/${question.revision}`}
    question={question}
    domains={domains}
    busy={busy}
    error={error?.revision === question.revision ? error.text : ""}
    onAnswer={answer}
  />;
}

function QuestionCard({ question, domains, busy, error, onAnswer }: {
  question: Clarification;
  domains: Domain[];
  busy: boolean;
  error: string;
  onAnswer: (answer: Answer) => Promise<void>;
}) {
  const [domain, setDomain] = useState(question.domain_id);
  const { data } = useNeighborhood(question.node_id);
  const source = data?.sources[0];
  const conversation = source?.connector === "claude";
  const excerpt = sourceExcerpt(source?.raw_text, { conversation });
  const selection = domains.some((choice) => choice.id === domain) ? domain : question.domain_id;

  return (
    <aside className="startup-clarification" aria-labelledby="startup-clarification-heading">
      <div className="clarification-context">
      <h2 id="startup-clarification-heading">Where should this import go?</h2>
      <button
        type="button"
        className="startup-clarification-title"
        aria-label={`Open ${question.title} in Tree`}
        title="View the import and its sources"
        onClick={() => useStore.getState().select(question.node_id, { view: "tree" })}
      >{question.title}</button>
      {source && (
        <p className="clarification-source" title={excerpt || undefined}>
          <span className="clarification-origin">{conversation ? "Claude conversation" : `From ${connectorName(source.connector)}`}</span>
          {excerpt && <q>{excerpt}</q>}
        </p>
      )}
      </div>
      <form onSubmit={(event) => {
        event.preventDefault();
        void onAnswer({ kind: "resolve", domain: selection });
      }}>
        <div className="startup-clarification-choice">
          <select
            aria-label="Domain for this import"
            value={selection}
            onChange={(event) => setDomain(event.target.value)}
            disabled={busy}
          >
            {domains.map((choice) => <option key={choice.id} value={choice.id}>{choice.display_name}</option>)}
          </select>
          <button className="startup-clarification-save" type="submit" disabled={busy}>Save domain</button>
        </div>
        <div className="startup-clarification-defer">
          <button type="button" disabled={busy} onClick={() => void onAnswer({ kind: "defer", action: "snooze" })}>Tomorrow</button>
          <button type="button" disabled={busy} onClick={() => void onAnswer({ kind: "defer", action: "skip" })}>Skip</button>
        </div>
      </form>
      {error && <p role="status" className="startup-clarification-error">{error}</p>}
    </aside>
  );
}
