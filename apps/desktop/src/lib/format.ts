export function ago(iso: string | null | undefined, now = Date.now()) {
  if (!iso) return "never";
  const s = Math.round((now - Date.parse(iso)) / 1000);
  if (Number.isNaN(s)) return "";
  const abs = Math.abs(s);
  const fut = s < 0;
  const f = (n: number, u: string) => (fut ? `in ${n}${u}` : `${n}${u} ago`);
  if (abs < 45) return fut ? "soon" : "just now";
  if (abs < 3600) return f(Math.round(abs / 60), "m");
  if (abs < 86400) return f(Math.round(abs / 3600), "h");
  if (abs < 86400 * 30) return f(Math.round(abs / 86400), "d");
  return new Date(iso).toLocaleDateString();
}

export function propValue(v: unknown): string {
  if (v === null || v === undefined) return "";
  if (typeof v === "string") {
    if (/^\d{4}-\d{2}-\d{2}T/.test(v)) {
      const d = new Date(v);
      return `${d.toLocaleDateString(undefined, { weekday: "short", day: "numeric", month: "short" })} (${ago(v)})`;
    }
    return v;
  }
  if (typeof v === "number" || typeof v === "boolean") return String(v);
  return JSON.stringify(v);
}

export const humanKey = (k: string) => k.replace(/([a-z])([A-Z])/g, "$1 $2").replace(/_/g, " ").replace(/^\w/, (c) => c.toUpperCase());
export const kindLabel = (k: string) => humanKey(k === "game_item" ? "game" : k === "profile_digest" ? "digest" : k);
