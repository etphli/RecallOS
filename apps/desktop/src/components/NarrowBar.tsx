import { useStore, type View } from "../state/store";

export type Sheet = "rail" | "dock" | null;

const DOCK_LABEL: Partial<Record<View, string>> = { tree: "Links and sources", chat: "Review", access: "Live access" };

/**
 * Narrow windows have no room for the Explorer rail or the side dock, so this bar
 * opens either one as a sheet over the main pane. CSS keeps it hidden at desktop widths.
 */
export function NarrowBar({ view, rail, dock, sheet, setSheet }: { view: View; rail: boolean; dock: boolean; sheet: Sheet; setSheet: (s: Sheet) => void }) {
  const selected = useStore((s) => (s.selectedId ? s.nodes.get(s.selectedId) : undefined));
  if (!rail && !dock) return null;
  const dockLabel = view === "web" ? selected?.title ?? "Overview" : DOCK_LABEL[view] ?? "Details";
  const toggle = (s: Exclude<Sheet, null>) => setSheet(sheet === s ? null : s);

  return (
    <div className="narrow-bar" data-rail={rail || undefined} data-dock={dock || undefined} role="toolbar" aria-label="Panels">
      {rail && (
        <button className="narrow-rail" aria-pressed={sheet === "rail"} onClick={() => toggle("rail")}>
          <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true"><path d="M2.5 4h11M2.5 8h11M2.5 12h7" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" /></svg>
          Browse
        </button>
      )}
      {dock && (
        <button className="narrow-dock" aria-pressed={sheet === "dock"} onClick={() => toggle("dock")}>
          <span className="narrow-label">{dockLabel}</span>
          <svg width="12" height="12" viewBox="0 0 16 16" aria-hidden="true"><path d={sheet === "dock" ? "m4 10 4-4 4 4" : "m4 6 4 4 4-4"} fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" /></svg>
        </button>
      )}
    </div>
  );
}
