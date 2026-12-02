import { useEffect, useRef, useState } from "react";
import { useStore, type Toast } from "../state/store";

/** How long each toast stays. One with an action, such as Undo, stays longer. */
const lifetime = (t: Toast) => (t.action ? 12000 : t.tone === "error" ? 6500 : 3800);

/**
 * Toasts sit at the bottom of the centre column, clear of the explorer, the inspector and the import question.
 * Hovering or focusing a toast pauses its timer so its action stays reachable.
 */
export function Toasts() {
  const toasts = useStore((s) => s.toasts);
  return (
    <div className="toasts" role="status" aria-live="polite">
      {toasts.map((t) => <ToastItem key={t.id} toast={t} />)}
    </div>
  );
}

function ToastItem({ toast }: { toast: Toast }) {
  const dismiss = useStore((s) => s.dismissToast);
  const [paused, setPaused] = useState(false);
  const left = useRef(lifetime(toast));

  useEffect(() => {
    if (paused) return;
    const started = Date.now();
    const timer = setTimeout(() => dismiss(toast.id), left.current);
    return () => {
      clearTimeout(timer);
      left.current = Math.max(1500, left.current - (Date.now() - started));
    };
  }, [paused, dismiss, toast.id]);

  return (
    <div
      className="toast"
      data-tone={toast.tone}
      onMouseEnter={() => setPaused(true)}
      onMouseLeave={() => setPaused(false)}
      onFocus={() => setPaused(true)}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget)) setPaused(false);
      }}
    >
      <span className="toast-text">{toast.text}</span>
      {toast.action && (
        <>
          <button
            className="btn small toast-action"
            onClick={() => {
              dismiss(toast.id);
              toast.action!.run();
            }}
          >
            {toast.action.label}
          </button>
          <button className="icon-btn toast-close" aria-label="Dismiss" title="Dismiss" onClick={() => dismiss(toast.id)}>
            <svg width="10" height="10" viewBox="0 0 12 12" aria-hidden="true"><path d="M2 2l8 8M10 2l-8 8" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" /></svg>
          </button>
        </>
      )}
    </div>
  );
}
