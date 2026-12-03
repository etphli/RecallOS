import { useEffect, useMemo, useRef, useState } from "react";
import type { KeyboardEvent } from "react";
import { createPortal } from "react-dom";
import type { GraphNode } from "../api/types";
import { errText, useStore } from "../state/store";
import { kindLabel } from "../lib/format";
import { isTauri, revealWatchedFile } from "../api/native";

const PAGE = 200;
const ROW = ".tree-hit, .kind-row, .leaf-row";

/** Left rail: every domain → kind → node, with per-domain visibility. Shared by Web, Tree and Chat. */
export function Explorer({ onChoose }: { onChoose?: () => void }) {
  const nodes = useStore((s) => s.nodes);
  const domains = useStore((s) => s.domains);
  const version = useStore((s) => s.graphVersion);
  const selectedId = useStore((s) => s.selectedId);
  const view = useStore((s) => s.view);
  const hidden = useStore((s) => s.hiddenDomains);
  const toggleDomain = useStore((s) => s.toggleDomain);
  const select = useStore((s) => s.select);
  const draftContext = useStore((s) => s.draftContext);
  const setDraftContext = useStore((s) => s.setDraftContext);
  const [filter, setFilter] = useState("");
  const [open, setOpen] = useState<Set<string>>(() => new Set(domains.map((d) => d.id)));
  const [shown, setShown] = useState<Record<string, number>>({});
  const [menu, setMenu] = useState<{ nodeId: string; x: number; y: number; anchor: HTMLButtonElement } | null>(null);
  const selRef = useRef<HTMLButtonElement | null>(null);
  const menuRef = useRef<HTMLDivElement | null>(null);
  const workspace = useStore(s => s.workspaceVersion);

  useEffect(() => {
    setMenu(null);
  }, [workspace, view]);
  useEffect(() => {
    if (!menu) return;
    menuRef.current?.querySelector("button")?.focus();
    const dismiss = (event: PointerEvent) => {
      if (event.target instanceof Node && !menuRef.current?.contains(event.target)) setMenu(null);
    };
    const close = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape") {
        event.stopPropagation();
        setMenu(null);
        menu.anchor.focus();
      }
    };
    window.addEventListener("pointerdown", dismiss, true);
    window.addEventListener("keydown", close, true);
    return () => {
      window.removeEventListener("pointerdown", dismiss, true);
      window.removeEventListener("keydown", close, true);
    };
  }, [menu]);

  const groups = useMemo(() => {
    const q = filter.trim().toLowerCase();
    const byDomain = new Map<string, Map<string, GraphNode[]>>();
    for (const n of nodes.values()) {
      if (q && !n.title.toLowerCase().includes(q) && !n.kind.includes(q)) continue;
      const kinds = byDomain.get(n.domain_id) ?? new Map<string, GraphNode[]>();
      byDomain.set(n.domain_id, kinds);
      const list = kinds.get(n.kind) ?? [];
      kinds.set(n.kind, list);
      list.push(n);
    }
    for (const kinds of byDomain.values()) for (const list of kinds.values()) list.sort((a, b) => a.title.localeCompare(b.title));
    return byDomain;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [version, filter]);

  useEffect(() => {
    setOpen((o) => (o.size ? o : new Set(domains.map((d) => d.id))));
  }, [domains]);

  // Reveal the selected node's branch.
  useEffect(() => {
    const n = selectedId ? nodes.get(selectedId) : null;
    if (!n) return;
    const key = `${n.domain_id}/${n.kind}`;
    setOpen((o) => (o.has(n.domain_id) && o.has(key) ? o : new Set([...o, n.domain_id, key])));
    const list = groups.get(n.domain_id)?.get(n.kind) ?? [];
    const idx = list.findIndex((x) => x.id === n.id);
    if (idx >= (shown[key] ?? PAGE)) setShown((s) => ({ ...s, [key]: idx + 50 }));
    requestAnimationFrame(() => selRef.current?.scrollIntoView({ block: "nearest" }));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectedId]);

  const filtering = filter.trim().length > 0;
  const toggle = (k: string) =>
    setOpen((o) => {
      const n = new Set(o);
      if (n.has(k)) n.delete(k);
      else n.add(k);
      return n;
    });
  const choose = (id: string) => {
    if (view === "chat") {
      select(id);
      if (!draftContext.includes(id)) setDraftContext([...draftContext, id]);
    } else select(id, { focus: view === "web" });
    onChoose?.();
  };

  const navigate = (event: KeyboardEvent<HTMLDivElement>) => {
    const { target: row, currentTarget: tree, key } = event;
    if (!(row instanceof HTMLButtonElement) || !row.matches(ROW) ||
        event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;

    let next: HTMLButtonElement | null | undefined;
    const expanded = row.getAttribute("aria-expanded");
    switch (key) {
      case "ArrowUp":
      case "ArrowDown": {
        const rows = Array.from(tree.querySelectorAll<HTMLButtonElement>(ROW));
        next = rows[rows.indexOf(row) + (key === "ArrowDown" ? 1 : -1)];
        break;
      }
      case "Home":
        next = tree.querySelector<HTMLButtonElement>(ROW);
        break;
      case "End":
        next = Array.from(tree.querySelectorAll<HTMLButtonElement>(ROW)).at(-1);
        break;
      case "ArrowLeft":
        if (expanded === "true" && !filtering) row.click();
        else next = row.closest('[role="group"]')?.parentElement?.querySelector<HTMLButtonElement>(ROW);
        break;
      case "ArrowRight":
        if (expanded === "false") row.click();
        else if (expanded === "true") {
          next = row.closest('[role="treeitem"]')?.querySelector(':scope > [role="group"]')?.querySelector<HTMLButtonElement>(ROW);
        }
        break;
      default:
        return;
    }

    event.preventDefault();
    if (next) {
      next.focus({ preventScroll: true });
      next.scrollIntoView({ block: "nearest", inline: "nearest" });
    }
  };

  return (
    <nav className="rail explorer" aria-label="Explorer">
      <div className="rail-head">
        <input className="field rail-filter" placeholder="Filter" value={filter} onChange={(e) => setFilter(e.target.value)} aria-label="Filter nodes" />
      </div>
      {view === "chat" && <p className="rail-hint">Click a node to add it as context.</p>}
      <div className="tree" role="tree" aria-label="Knowledge tree" onKeyDown={navigate}>
        {domains.map((d) => {
          const kinds = groups.get(d.id);
          const total = kinds ? [...kinds.values()].reduce((a, l) => a + l.length, 0) : 0;
          if (filtering && !total) return null;
          const dOpen = filtering || open.has(d.id);
          const expanded = kinds ? dOpen : undefined;
          const isHidden = hidden.has(d.id);
          return (
            <div key={d.id} role="treeitem" aria-label={d.display_name} aria-expanded={expanded} className="tree-domain">
              <div className="tree-row domain-row" data-hidden={isHidden || undefined}>
                <button className="tree-hit" aria-expanded={expanded} onClick={() => toggle(d.id)}>
                  <Caret open={dOpen} />
                  <span className="mark" style={{ "--c": d.color } as React.CSSProperties} />
                  <span className="label">{d.display_name}</span>
                  <span className="n">{total.toLocaleString()}</span>
                </button>
                <button
                  className="eye"
                  aria-pressed={!isHidden}
                  aria-label={`${isHidden ? "Show" : "Hide"} ${d.display_name} in the web`}
                  title={`${isHidden ? "Show" : "Hide"} in the web`}
                  onClick={() => toggleDomain(d.id)}
                >
                  <EyeIcon off={isHidden} />
                </button>
              </div>
              {dOpen && kinds && (
                <div role="group">
                  {[...kinds.entries()].sort((a, b) => a[0].localeCompare(b[0])).map(([kind, list]) => {
                    const key = `${d.id}/${kind}`;
                    const kOpen = filtering || open.has(key);
                    const limit = shown[key] ?? PAGE;
                    return (
                      <div key={kind} role="treeitem" aria-label={kindLabel(kind)} aria-expanded={kOpen}>
                        <button className="tree-row kind-row" aria-expanded={kOpen} onClick={() => toggle(key)}>
                          <Caret open={kOpen} />
                          <span className="label">{kindLabel(kind)}</span>
                          <span className="n">{list.length.toLocaleString()}</span>
                        </button>
                        {kOpen && (
                          <div role="group">
                            {list.slice(0, limit).map((n) => (
                              <button
                                key={n.id}
                                ref={n.id === selectedId ? selRef : undefined}
                                role="treeitem"
                                className="tree-row leaf-row"
                                aria-selected={n.id === selectedId}
                                onClick={() => choose(n.id)}
                                onContextMenu={event => {
                                  if (n.kind !== "file") return;
                                  event.preventDefault();
                                  const anchor = event.currentTarget;
                                  const rect = anchor.getBoundingClientRect();
                                  setMenu({ nodeId: n.id, x: event.clientX || rect.x, y: event.clientY || rect.bottom, anchor });
                                }}
                                onKeyDown={event => {
                                  if (n.kind !== "file" || (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10"))) return;
                                  event.preventDefault();
                                  const rect = event.currentTarget.getBoundingClientRect();
                                  setMenu({ nodeId: n.id, x: rect.x, y: rect.bottom, anchor: event.currentTarget });
                                }}
                                title={n.title}
                              >
                                <span className="label">{n.title}</span>
                                {n.user_locked && <span className="locked-dot" title="Edited by you" />}
                              </button>
                            ))}
                            {list.length > limit && (
                              <button className="tree-row leaf-row more" onClick={() => setShown((s) => ({ ...s, [key]: limit + PAGE }))}>
                                <span className="label">Show {Math.min(PAGE, list.length - limit)} more</span>
                              </button>
                            )}
                          </div>
                        )}
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          );
        })}
      </div>
      {menu && createPortal(
        <div ref={menuRef} className="file-actions-menu" role="group" aria-label="File actions" style={{
          left: Math.max(8, Math.min(menu.x, innerWidth - 208)), top: Math.max(8, Math.min(menu.y, innerHeight - 115)),
        }}>
          {isTauri() && <button className="btn ghost" onClick={() => {
            setMenu(null);
            void revealWatchedFile(menu.nodeId).catch(error => useStore.getState().toast(errText(error), "error"));
          }}>{/Mac/i.test(navigator.platform) ? "Reveal in Finder" : "Show in folder"}</button>}
          <button className="btn ghost" onClick={() => {
            setMenu(null);
            select(menu.nodeId);
            useStore.getState().setView("tree");
          }}>Open in Tree</button>
          <button className="btn danger ghost" onClick={() => {
            setMenu(null);
            void useStore.getState().manualEdit([{ op: "archive_node", id: menu.nodeId }], "File removed from RecallOS");
          }}>Remove from RecallOS</button>
        </div>, document.body)}
    </nav>
  );
}

function Caret({ open }: { open: boolean }) {
  return (
    <svg className="caret" data-open={open} width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
      <path d="M3.5 2 L7 5 L3.5 8" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

function EyeIcon({ off }: { off: boolean }) {
  return (
    <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true">
      <path d="M1.5 8s2.4-4.5 6.5-4.5S14.5 8 14.5 8 12.1 12.5 8 12.5 1.5 8 1.5 8Z" fill="none" stroke="currentColor" strokeWidth="1.2" />
      <circle cx="8" cy="8" r="2" fill="none" stroke="currentColor" strokeWidth="1.2" />
      {off && <path d="M2.5 13.5 13.5 2.5" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />}
    </svg>
  );
}
