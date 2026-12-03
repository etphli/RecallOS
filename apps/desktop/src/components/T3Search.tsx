import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toHubError } from "../api/transport";
import { useStore } from "../state/store";

type Thread = { id: string; title: string; project: string; excerpt: string };
type Project = { id: string; title: string };

export function T3Search({ back }: { back: () => void }) {
  const [query, setQuery] = useState("");
  const [hits, setHits] = useState<Thread[]>([]);
  const [projects, setProjects] = useState<Project[]>([]);
  const [project, setProject] = useState<Project | null>(null);
  const [status, setStatus] = useState("");
  const [selected, select] = useState<Thread | null>(null);
  const close = () => useStore.getState().setPalette(false);
  useEffect(() => {
    let current = true;
    const timer = setTimeout(async () => {
      try {
        const term = query.trim();
        const [matches, rows] = await Promise.all([
          project ? Promise.resolve([]) : invoke<Project[]>("list_t3_projects", { query: term }),
          term.length >= 3 || (project && !term)
            ? invoke<Thread[]>("search_t3_threads", { query: term, projectId: project?.id })
            : Promise.resolve([]),
        ]);
        if (current) {
          setProjects(matches);
          setHits(rows);
          setStatus(matches.length || rows.length ? "" : term && term.length < 3
            ? "Enter three characters to search thread messages." : "No matching projects or threads.");
        }
      } catch (e) { if (current) setStatus(toHubError(e).message); }
    }, 180);
    return () => { current = false; clearTimeout(timer); };
  }, [query, project]);
  const chooseProject = (next: Project | null) => {
    setProject(next); setQuery(""); setProjects([]); setHits([]); select(null); setStatus("Loading…");
  };
  return <div className="scrim" onMouseDown={e => e.target === e.currentTarget && close()}>
    <div className="palette" role="dialog" aria-label="Search local T3 Code history" onKeyDown={e => { if (e.key === "Escape") close(); }}>
      {project && <div className="inline">
        <button className="btn small" onClick={() => chooseProject(null)}>All projects</button><strong>{project.title}</strong>
      </div>}
      <input autoFocus maxLength={250} aria-label="Search T3 Code" placeholder="Search projects, thread titles and messages"
        value={query} onChange={e => { setQuery(e.target.value); setProjects([]); setHits([]); select(null); setStatus("Searching…"); }}
        onKeyDown={e => { if (e.key === "Enter" && hits[0]) select(hits[0]); }} />
      <ul>{projects.map(item => <li key={item.id}>
        <button onClick={() => chooseProject(item)}>{item.title} <span className="kind">Project</span></button>
      </li>)}{hits.map(t => <li key={t.id}><button onClick={() => select(t)}>{t.title} <span className="kind">{t.project}</span></button></li>)}</ul>
      {selected && <div className="t3-excerpt"><strong>{selected.title}</strong><p>{selected.excerpt || "The thread title matches. No indexed message matched this phrase."}</p></div>}
      {status && <div className="empty" role="status">{status}</div>}
      <footer><button className="btn small" onClick={back}>Search RecallOS instead</button></footer>
    </div>
  </div>;
}
