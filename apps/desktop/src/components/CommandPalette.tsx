import { useEffect, useMemo, useRef, useState } from "react";
import { domainColor, useStore, type View } from "../state/store";
import { kindLabel } from "../lib/format";

type Item = { type: "node"; id: string; title: string; sub: string; color: string } | { type: "view"; view: View; title: string };

const VIEWS: { view: View; title: string }[] = [
  { view: "web", title: "Go to Web" },
  { view: "tree", title: "Go to Tree" },
  { view: "chat", title: "Go to Chat" },
  { view: "connectors", title: "Go to Connectors" },
  { view: "access", title: "Go to AI & Access" },
];

export function CommandPalette() {
  const open = useStore((s) => s.paletteOpen);
  const setOpen = useStore((s) => s.setPalette);
  const nodes = useStore((s) => s.nodes);
  const domains = useStore((s) => s.domains);
  const view = useStore((s) => s.view);
  const select = useStore((s) => s.select);
  const setView = useStore((s) => s.setView);
  const [q, setQ] = useState("");
  const [active, setActive] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (open) {
      setQ("");
      setActive(0);
      requestAnimationFrame(() => inputRef.current?.focus());
    }
  }, [open]);

  const items = useMemo<Item[]>(() => {
    const query = q.trim().toLowerCase();
    const views = VIEWS.filter((v) => !query || v.title.toLowerCase().includes(query)).map((v) => ({ type: "view" as const, ...v }));
    if (!query) return [...views];
    const terms = query.split(/\s+/);
    const scored: [number, Item][] = [];
    for (const n of nodes.values()) {
      const t = n.title.toLowerCase();
      let score = 0;
      for (const term of terms) {
        const i = t.indexOf(term);
        if (i < 0) {
          if (n.kind.includes(term) || n.summary.toLowerCase().includes(term)) score += 0.5;
          else {
            score = -1;
            break;
          }
        } else score += i === 0 ? 3 : 2 - Math.min(1, i / 40);
      }
      if (score > 0) scored.push([score - t.length / 400, { type: "node", id: n.id, title: n.title, sub: `${kindLabel(n.kind)} in ${domains.find((d) => d.id === n.domain_id)?.display_name ?? n.domain_id}`, color: domainColor(domains, n.domain_id) }]);
    }
    scored.sort((a, b) => b[0] - a[0]);
    return [...scored.slice(0, 40).map((s) => s[1]), ...views];
  }, [q, nodes, domains]);

  if (!open) return null;

  const choose = (item: Item | undefined) => {
    if (!item) return;
    setOpen(false);
    if (item.type === "view") setView(item.view);
    else select(item.id, { focus: true, view: view === "web" || view === "tree" ? view : "web" });
  };

  return (
    <div className="scrim" onMouseDown={(e) => e.target === e.currentTarget && setOpen(false)}>
      <div className="palette" role="dialog" aria-label="Search">
        <input
          ref={inputRef}
          value={q}
          placeholder="Search nodes, or jump to a view"
          aria-label="Search"
          role="combobox"
          aria-expanded="true"
          aria-controls="palette-list"
          onChange={(e) => {
            setQ(e.target.value);
            setActive(0);
          }}
          onKeyDown={(e) => {
            if (e.key === "ArrowDown") (e.preventDefault(), setActive((a) => Math.min(items.length - 1, a + 1)));
            else if (e.key === "ArrowUp") (e.preventDefault(), setActive((a) => Math.max(0, a - 1)));
            else if (e.key === "Enter") choose(items[active]);
            else if (e.key === "Escape") setOpen(false);
          }}
        />
        <ul id="palette-list" role="listbox">
          {items.length === 0 && <li className="empty">Nothing matches “{q}”.</li>}
          {items.map((it, i) => (
            <li key={it.type === "node" ? it.id : it.view}>
              <button role="option" aria-selected={i === active} onMouseEnter={() => setActive(i)} onClick={() => choose(it)}>
                {it.type === "node" ? <span className="dot" style={{ "--c": it.color } as React.CSSProperties} /> : <span className="dot" />}
                <span className="title">{it.title}</span>
                {it.type === "node" && <span className="kind">{it.sub}</span>}
              </button>
            </li>
          ))}
        </ul>
        <footer>
          <span><span className="kbd">↑↓</span> move</span>
          <span><span className="kbd">Enter</span> open</span>
          <span><span className="kbd">Esc</span> close</span>
        </footer>
      </div>
    </div>
  );
}
