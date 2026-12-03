import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toHubError } from "../api/transport";
import { useStore } from "../state/store";

type Thread = { id: string; title: string; project: string; excerpt: string };

export function T3Search({ back }: { back: () => void }) {
  const [query, setQuery] = useState("");
  const [hits, setHits] = useState<Thread[]>([]);
  const [status, setStatus] = useState("");
  const [selected, select] = useState<Thread | null>(null);
  const close = () => useStore.getState().setPalette(false);
  useEffect(() => {
    if (query.trim().length < 3) return;
    let current = true;
    const timer = setTimeout(async () => {
      try {
        const rows = await invoke<Thread[]>("search_t3_threads", { query });
        if (current) { setHits(rows); setStatus(rows.length ? "" : "No matching threads."); }
      } catch (e) { if (current) setStatus(toHubError(e).message); }
    }, 180);
    return () => { current = false; clearTimeout(timer); };
  }, [query]);
  return <div className="scrim" onMouseDown={e => e.target === e.currentTarget && close()}>
    <div className="palette" role="dialog" aria-label="Search local T3 Code history" onKeyDown={e => { if (e.key === "Escape") close(); }}>
      <input autoFocus maxLength={250} aria-label="Search T3 Code" placeholder="Search thread titles and messages on this device"
        value={query} onChange={e => { setQuery(e.target.value); setHits([]); select(null); setStatus("Searching…"); }}
        onKeyDown={e => { if (e.key === "Enter" && hits[0]) select(hits[0]); }} />
      <ul>{hits.map(t => <li key={t.id}><button onClick={() => select(t)}>{t.title} <span className="kind">{t.project}</span></button></li>)}</ul>
      {selected && <div className="t3-excerpt"><strong>{selected.title}</strong><p>{selected.excerpt || "The thread title matches. No indexed message matched this phrase."}</p></div>}
      <div className="empty" role="status">{query.trim().length < 3 ? "Enter at least three characters." : status}</div>
      <footer><button className="btn small" onClick={back}>Search RecallOS instead</button></footer>
    </div>
  </div>;
}
