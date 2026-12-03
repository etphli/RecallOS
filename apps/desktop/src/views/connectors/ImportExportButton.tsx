import { invoke } from "@tauri-apps/api/core";
import { useState } from "react";
import { isTauri, toHubError } from "../../api/transport";
import { useStore } from "../../state/store";

type Props = { provider: string; format: string };
type Pairing = { clientId: string; hubUrl: string; workspace: number };
type ImportSummary = { confirmed: number };

const FORMAT_LABELS: Readonly<Record<string, string>> = {
  csv: "CSV",
  markdown: "Markdown",
  bookmarks: "bookmarks HTML",
  ics: "ICS",
  opml: "OPML",
};

export function ImportExportButton(props: Props) {
  const mode = useStore((state) => state.mode);
  const conn = useStore((state) => state.conn);
  const clientId = useStore((state) => state.me?.id);
  const workspace = useStore((state) => state.workspaceVersion);

  if (mode === "demo") return <p className="muted">Pair your desktop with your hub to import.</p>;
  if (!isTauri() || !conn.url || conn.status === "disconnected" || !clientId) return null;

  return <ImportControl key={JSON.stringify([workspace, conn.url, clientId, props.provider])}
    {...props} pairing={{ clientId, hubUrl: conn.url, workspace }} online={conn.status === "online"} />;
}

function ImportControl({ provider, format, pairing, online }: Props & { pairing: Pairing; online: boolean }) {
  const domains = useStore((state) => state.domains);
  const me = useStore((state) => state.me);
  const [selected, setSelected] = useState("");
  const [busy, setBusy] = useState(false);

  const available = me?.write_policy === "auto_with_undo"
    ? domains.filter((domain) => me.allowed_domains.includes(domain.id))
    : [];
  const domain = available.find((domain) => domain.id === selected);
  const formatLabel = provider === "simplenote" ? "Markdown or text" : FORMAT_LABELS[format] ?? format;

  const importFile = async () => {
    if (!domain || busy || !online) return;
    const current = () => {
      const state = useStore.getState();
      return state.workspaceVersion === pairing.workspace
        && state.me?.id === pairing.clientId && state.conn.url === pairing.hubUrl;
    };
    setBusy(true);
    let refresh = false;
    try {
      const result = await invoke<ImportSummary | null>("import_provider_export", {
        request: { provider, domainId: domain.id, clientId: pairing.clientId, hubUrl: pairing.hubUrl },
      });
      if (result && current()) {
        refresh = true;
        const count = result.confirmed;
        useStore.getState().toast(`${count} ${count === 1 ? "record" : "records"} confirmed in ${domain.display_name}.`, "success");
      }
    } catch (error) {
      if (current()) {
        refresh = true;
        useStore.getState().toast(toHubError(error).message, "error");
      }
    } finally {
      if (refresh) void useStore.getState().reloadGraph(true);
      setBusy(false);
    }
  };

  if (!online) return <p className="muted">Reconnect to your hub to import an export.</p>;
  if (!available.length) return <p className="muted">Importing requires write access to a domain.</p>;

  return (
    <div className="inline">
      <select className="field" aria-label="Import destination domain" value={domain?.id ?? ""}
        disabled={busy} onChange={(event) => setSelected(event.target.value)}>
        <option value="" disabled>Choose a domain</option>
        {available.map(({ id, display_name }) => <option key={id} value={id}>{display_name}</option>)}
      </select>
      <button className="btn" type="button" disabled={!domain || busy} onClick={() => void importFile()}>
        {busy ? "Import in progress…" : `Choose ${formatLabel} file`}
      </button>
    </div>
  );
}
