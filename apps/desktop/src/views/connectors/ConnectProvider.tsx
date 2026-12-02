import { useState } from "react";
import type { ManagedConnector } from "../../api/types";
import { errText, services, useStore } from "../../state/store";
import type { Entry } from "./catalog";

export function ConnectProvider({ entry, connection, readOnly }: {
  entry: Entry;
  connection?: ManagedConnector;
  readOnly: boolean;
}) {
  const mode = useStore((s) => s.mode);
  const me = useStore((s) => s.me);
  const domains = useStore((s) => s.domains);
  const quickSetup = useStore((s) => s.connectors?.quick_setup);
  const [base, setBase] = useState("");
  const [selected, setSelected] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const credentialLabel = entry.reauth === "key" && entry.id !== "github" ? "API key" : "Access token";
  const needsAddress = !connection && (entry.id === "organato" || entry.id === "canvas");

  if (mode === "demo") return <p>Pair your hub to connect {entry.name}.</p>;
  if (readOnly) return <p>Reconnect to your hub to set up {entry.name}.</p>;
  if (quickSetup === false || quickSetup === undefined) {
    return <p>Quick setup requires an updated hub with managed connectors enabled.</p>;
  }
  if (!me?.is_admin || me.write_policy !== "auto_with_undo") {
    return <p>Ask a hub administrator to connect {entry.name}.</p>;
  }

  const available = domains.filter((domain) => me.allowed_domains.includes(domain.id));
  const domain = connection?.domain_id || selected
    || available.find((item) => item.id === (entry.category === "School" || entry.reauth === "microsoft" ? "school" : "projects"))?.id
    || available[0]?.id;
  if (!domain) return <p>No writable destination domains are available.</p>;

  const connect = async (input: HTMLInputElement) => {
    const credential = input.value.trim();
    if (!credential || busy) return;
    const snapshot = useStore.getState();
    setBusy(true);
    setError(null);
    const current = () => {
      const state = useStore.getState();
      return state.workspaceVersion === snapshot.workspaceVersion && state.me?.id === me.id;
    };
    try {
      await services.hub.connectProvider(entry.id, {
        client_id: me.id,
        domain_id: domain,
        credential,
        ...(needsAddress ? { base_url: base.trim() } : {}),
      });
      input.value = "";
      if (current()) {
        useStore.getState().toast(connection ? `${entry.name} credential updated` : `${entry.name} saved. First sync is starting.`, "success");
        await useStore.getState().refreshConnectors(true);
      }
    } catch (failure) {
      if (current()) setError(errText(failure));
    } finally {
      setBusy(false);
    }
  };

  return (
    <form className="connector-form" onSubmit={(event) => {
      event.preventDefault();
      const input = event.currentTarget.elements.namedItem("credential");
      if (input instanceof HTMLInputElement) void connect(input);
    }}>
      {needsAddress && <label>
        <span>{entry.name} address</span>
        <input className="field" type="url" placeholder={entry.id === "canvas" ? "https://school.instructure.com" : "https://your-organato-server"}
          value={base} onChange={(event) => setBase(event.target.value)} disabled={busy} autoComplete="off" spellCheck={false} required />
      </label>}
      <label>
        <span>{credentialLabel}</span>
        <input className="field" name="credential" type="password" placeholder={`Paste your ${entry.name} ${credentialLabel.toLowerCase()}`}
          disabled={busy} autoComplete="new-password" spellCheck={false} maxLength={16 * 1024} required />
      </label>
      {entry.reauth === "oauth" || entry.reauth === "microsoft" ? <p>
        Paste a delegated access token with read access. You can replace it here when it expires.
      </p> : null}
      <div className="connector-submit">
        {!connection && <label>
          <span>File in</span>
          <select aria-label={`Destination for ${entry.name}`} className="field" value={domain} disabled={busy}
            onChange={(event) => setSelected(event.target.value)}>
            {available.map((item) => <option key={item.id} value={item.id}>{item.display_name}</option>)}
          </select>
        </label>}
        <button className="btn primary" disabled={busy}>{busy ? "Saving…" : connection ? "Save new credential" : "Connect and sync"}</button>
      </div>
      {error && <p className="connector-error" role="alert">{error}</p>}
    </form>
  );
}
