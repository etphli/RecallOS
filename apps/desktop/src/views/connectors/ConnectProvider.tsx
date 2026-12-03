import { useEffect, useState } from "react";
import type { ManagedConnector } from "../../api/types";
import { errText, services, useStore } from "../../state/store";
import type { Entry } from "./catalog";
import { connectGoogle, connectNotion, googleClientSetup, isTauri, openSourceUrl } from "../../api/native";

const ORGANATO_API = "https://organato.etphli.workers.dev/api/v1";

export function ConnectProvider({ entry, connection, readOnly }: {
  entry: Entry;
  connection?: ManagedConnector;
  readOnly: boolean;
}) {
  const mode = useStore((s) => s.mode);
  const me = useStore((s) => s.me);
  const domains = useStore((s) => s.domains);
  const quickSetup = useStore((s) => s.connectors?.quick_setup);
  const [base, setBase] = useState<string | null>(null);
  const [selected, setSelected] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [pasteToken, setPasteToken] = useState(false);
  const [googleReady, setGoogleReady] = useState<boolean | null>(null);
  const credentialLabel = entry.reauth === "key" && entry.id !== "github" ? "API key" : "Access token";
  const needsAddress = entry.id === "organato" || entry.id === "canvas";
  const savedAddress = connection?.base_url ?? (entry.id === "organato" && !connection ? ORGANATO_API : "");
  const reconnect = connection?.needs_reconnect === true;
  const google = ["gdrive", "gmail", "gcal"].includes(entry.id);
  const notion = entry.id === "notion";

  useEffect(() => {
    if (!google || !isTauri() || mode !== "live") return;
    let current = true;
    void googleClientSetup().then(value => { if (current) setGoogleReady(value === true); }, failure => {
      if (current) {
        setGoogleReady(false);
        setError(errText(failure));
      }
    });
    return () => { current = false; };
  }, [google, entry.id, mode]);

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

  const canShowSignIn = (google || notion) && isTauri();
  const openHelp = (url: string) => { void openSourceUrl(url).catch(failure => setError(errText(failure))); };
  const configureGoogle = async () => {
    setBusy(true);
    setError(null);
    try {
      if (await googleClientSetup(true)) setGoogleReady(true);
    } catch (failure) {
      setError(errText(failure));
    } finally {
      setBusy(false);
    }
  };
  const startBrowserSignIn = async (form: HTMLFormElement) => {
    if (busy) return;
    const workspace = useStore.getState().workspaceVersion;
    setBusy(true);
    setError(null);
    try {
      const formData = new FormData(form);
      const connected = notion
        ? await connectNotion(domain, reconnect, String(formData.get("notionClient")).trim(), String(formData.get("notionSecret")).trim())
        : await connectGoogle(entry.id, domain, reconnect);
      if (connected && useStore.getState().workspaceVersion === workspace) {
        useStore.getState().toast(`${entry.name} connected. First sync is starting.`, "success");
        await useStore.getState().refreshConnectors(true);
      }
    } catch (failure) {
      if (useStore.getState().workspaceVersion === workspace) setError(errText(failure));
    } finally {
      setBusy(false);
    }
  };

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
      const address = (base ?? savedAddress).trim();
      await services.hub.connectProvider(entry.id, {
        client_id: me.id,
        domain_id: domain,
        credential,
        ...(needsAddress && (!connection || address !== savedAddress) ? { base_url: address } : {}),
        ...(reconnect ? { reconnect: true } : {}),
      });
      input.value = "";
      if (current()) {
        useStore.getState().toast(connection && !reconnect ? `${entry.name} connection updated` : `${entry.name} saved. First sync is starting.`, "success");
        await useStore.getState().refreshConnectors(true);
        if (current()) setBase(null);
      }
    } catch (failure) {
      if (current()) {
        setError(errText(failure));
        await useStore.getState().refreshConnectors(true);
      }
    } finally {
      setBusy(false);
    }
  };

  return (
    <form className="connector-form" onSubmit={(event) => {
      event.preventDefault();
      if (canShowSignIn && !pasteToken) {
        if (google && !googleReady) return;
        void startBrowserSignIn(event.currentTarget);
        return;
      }
      const input = event.currentTarget.elements.namedItem("credential");
      if (input instanceof HTMLInputElement) void connect(input);
    }}>
      {reconnect && <p>This connector lost access to the hub. Reconnect it below.</p>}
      {google && canShowSignIn && <>
        {googleReady ? <p>Google opens in your default browser. Choose your account and approve read access to {entry.name}.</p> : googleReady === false ? <>
          <p>Set up Google sign-in once on this computer for Drive, Gmail and Calendar.</p>
          <ol className="steps">
            <li>Enable the {entry.name} API in your Google Cloud project.</li>
            <li>Create a Desktop app OAuth client and download its JSON.</li>
            <li>Import that JSON here, then click Sign in with Google.</li>
          </ol>
          <div className="inline">
            <button type="button" className="btn small ghost" onClick={() => openHelp("https://console.cloud.google.com/apis/library")}>Open Google API Library</button>
            <button type="button" className="btn small ghost" onClick={() => openHelp("https://console.cloud.google.com/auth/clients")}>Open OAuth clients</button>
          </div>
        </> : <p role="status">Checking Google sign-in setup…</p>}
        {googleReady !== null && !pasteToken && <button type="button" className="btn small" disabled={busy} onClick={configureGoogle}>
          {googleReady ? "Change Google OAuth client" : "Import Google OAuth client JSON"}
        </button>}
        {!connection?.browser_signin && <button type="button" className="btn small ghost"
          disabled={busy} onClick={() => setPasteToken(!pasteToken)}>{pasteToken ? "Use browser sign-in" : "Use an existing access token"}</button>}
      </>}
      {notion && canShowSignIn && <>
        <p>Create a read-only OAuth integration in the Notion developer portal. Register <code>http://127.0.0.1:16427/</code> as the redirect, then paste the integration credentials.</p>
        <button type="button" className="btn small ghost" onClick={() => openHelp("https://www.notion.so/my-integrations")}>Open Notion integrations</button>
        <label><span>OAuth client ID</span><input className="field" name="notionClient" disabled={busy} required autoComplete="off" /></label>
        <label><span>OAuth client secret</span><input className="field" name="notionSecret" disabled={busy} required type="password" autoComplete="new-password" /></label>
      </>}
      {entry.id === "organato" && <p>Copy your Organato API key from your account’s API settings, then paste it below.</p>}
      {entry.id === "canvas" && <p>Enter your school’s Canvas address and an access token your school has approved for this connection.</p>}
      {entry.id === "github" && <p>In GitHub, create a fine-grained token for the repositories to sync. Grant read access to Contents and Issues.
        {" "}<button type="button" className="btn small ghost" onClick={() => openHelp("https://github.com/settings/personal-access-tokens/new")}>Create a GitHub token</button>
      </p>}
      {needsAddress && <label>
        <span>{entry.name} address</span>
        <input className="field" type="url" placeholder={entry.id === "canvas" ? "https://school.instructure.com" : "https://your-organato-server"}
          value={base ?? savedAddress} onChange={(event) => setBase(event.target.value)} disabled={busy}
          autoComplete="off" spellCheck={false} required={!connection || Boolean(savedAddress)} />
      </label>}
      {(!canShowSignIn || pasteToken) && <label>
        <span>{credentialLabel}</span>
        <input className="field" name="credential" type="password" placeholder={`Paste your ${entry.name} ${credentialLabel.toLowerCase()}`}
          disabled={busy} autoComplete="new-password" spellCheck={false} maxLength={16 * 1024} required />
      </label>}
      {((entry.reauth === "oauth" && (!canShowSignIn || pasteToken)) || entry.reauth === "microsoft") ? <p>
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
        {canShowSignIn && !pasteToken
          ? <button className="btn primary" disabled={busy || (google && !googleReady)}>{busy ? "Working…" : notion ? "Sign in with Notion" : "Sign in with Google"}</button>
          : <button className="btn primary" disabled={busy}>{busy ? "Saving…" : reconnect ? "Reconnect and sync" : connection ? "Save connection" : "Connect and sync"}</button>}
      </div>
      {error && <p className="connector-error" role="alert">{error}</p>}
    </form>
  );
}
