import presetData from "./import-presets.json";

/**
 * How a source's data reaches the hub.
 * - sync: the worker pulls from the provider's API on a schedule.
 * - export: you download a file from the provider and the worker imports it.
 * - folder: the desktop app watches a folder on this device.
 */
export type Coverage = "sync" | "export" | "folder";

/** One provider in import-presets.json. The worker accepts {type:"provider_export", provider:id, path}. */
export type Preset = {
  id: string;
  name: string;
  category: string;
  format: string;
  instructions: string;
  docsUrl: string;
  examplePath: string;
};

export type Entry = {
  id: string;
  name: string;
  category: string;
  /** Where the worker runs: the Pi (network sources and exports) or this device. */
  where: "pi" | "device";
  desc: string;
  auth: string;
  coverage: Coverage[];
  reauth?: "microsoft" | "key" | "oauth" | "folder";
  /** Present for export-only providers that use the generic provider_export source. */
  preset?: Preset;
  docsUrl?: string;
  /** A connector ID a worker reported that this build does not describe. */
  unknown?: boolean;
};

export const COVERAGE: Record<Coverage, { label: string; short: string; explain: string }> = {
  sync: {
    label: "API sync",
    short: "Syncs",
    explain: "The worker signs in to the provider and pulls changes on a schedule.",
  },
  export: {
    label: "Exported file",
    short: "Export",
    explain: "You download an export from the provider. The worker imports the file each time it runs.",
  },
  folder: {
    label: "Folder watch",
    short: "Folder",
    explain: "The desktop app watches a folder on this device and uploads changes.",
  },
};
export const COVERAGE_ORDER: Coverage[] = ["sync", "export", "folder"];

/** Sources with a dedicated worker source type. Exported-file providers come from import-presets.json. */
export const BUILT_IN: Entry[] = [
  { id: "organato", name: "Organato", category: "School", where: "pi", coverage: ["sync"], desc: "Subjects, assignments and attached task briefs.", auth: "API key", reauth: "key" },
  { id: "canvas", name: "Canvas", category: "School", where: "pi", coverage: ["sync"], desc: "Courses, teachers, modules, assignments and grades.", auth: "API key", reauth: "key" },
  { id: "outlook", name: "School Outlook", category: "Email and calendar", where: "pi", coverage: ["sync", "export"], desc: "Mail, teachers' messages, calendar and attachments.", auth: "Approved Microsoft Graph access or an export from the Pi browser", reauth: "microsoft" },
  { id: "onenote", name: "School OneNote", category: "Notes", where: "pi", coverage: ["sync", "export"], desc: "Notebooks, sections and pages, including printouts.", auth: "Approved Microsoft Graph access or an export from the Pi browser", reauth: "microsoft" },
  { id: "gdrive", name: "Google Drive", category: "Files and documents", where: "pi", coverage: ["sync"], desc: "Docs, Sheets, Slides and PDFs with folder rules.", auth: "Google sign-in", reauth: "oauth" },
  { id: "gmail", name: "Gmail", category: "Email and calendar", where: "pi", coverage: ["sync"], desc: "Email threads and message bodies.", auth: "Google sign-in", reauth: "oauth" },
  { id: "gcal", name: "Google Calendar", category: "Email and calendar", where: "pi", coverage: ["sync"], desc: "Events from your primary calendar.", auth: "Google sign-in", reauth: "oauth" },
  { id: "github", name: "GitHub", category: "Developer", where: "pi", coverage: ["sync"], desc: "Repositories, READMEs, releases, issues and PRs.", auth: "Token", reauth: "key" },
  { id: "claude", name: "Claude", category: "AI assistants", where: "pi", coverage: ["export"], desc: "Conversation exports turned into project notes.", auth: "Conversation export", reauth: "folder" },
  { id: "breezer", name: "Breezer", category: "Bookmarks", where: "pi", coverage: ["export"], desc: "Bookmarks from an exported HTML file.", auth: "Bookmark export" },
  { id: "canva", name: "Canva", category: "Files and documents", where: "pi", coverage: ["export"], desc: "Presentation and design text from a Canva PDF.", auth: "PDF Standard export", docsUrl: "https://www.canva.com/help/download-file-types/" },
  { id: "local_fs", name: "Files on this device", category: "Files and documents", where: "device", coverage: ["folder"], desc: "Watched folders on your Mac or Windows PC.", auth: "Folder access", reauth: "folder" },
];

/** Plain names for the format codes in import-presets.json. */
const FORMAT_LABEL: Record<string, string> = {
  bookmarks: "HTML bookmarks file",
  csv: "CSV file",
  ics: "ICS calendar file",
  markdown: "Folder of Markdown notes",
  opml: "OPML feed list",
};
/** What a preset brings in, by category, so rows say more than the file type. */
const PRESET_DESC: Record<string, string> = {
  Bookmarks: "Bookmark titles and web addresses from an HTML export.",
  Notes: "Notes and their links from a folder of Markdown files.",
  Calendars: "Calendar events and recurrence from an ICS file.",
  Feeds: "Feed titles and subscription URLs from an OPML list.",
  Tasks: "Issue and task rows from a CSV export.",
  Tables: "Spreadsheet rows from a CSV file.",
};
export const formatLabel = (format: string) => FORMAT_LABEL[format.toLowerCase()] ?? format;

const text = (value: unknown) => (typeof value === "string" ? value.trim() : "");

/** Keeps well-formed presets only, so one bad row cannot break the view. */
export function parsePresets(data: unknown): Preset[] {
  if (!Array.isArray(data)) return [];
  const seen = new Set<string>();
  const out: Preset[] = [];
  for (const row of data) {
    if (!row || typeof row !== "object") continue;
    const r = row as Record<string, unknown>;
    const preset = {
      id: text(r.id), name: text(r.name), category: text(r.category) || "Other", format: text(r.format),
      instructions: text(r.instructions), docsUrl: text(r.docsUrl), examplePath: text(r.examplePath),
    };
    if (!preset.id || !preset.name || seen.has(preset.id)) continue;
    seen.add(preset.id);
    out.push(preset);
  }
  return out;
}

const safeUrl = (url: string) => (/^https?:\/\/[^\s/@]+\.[^\s]*$/i.test(url) ? url : undefined);

/** Built-in sources first, then each export preset. A preset that shares a built-in ID only adds its help link. */
export function buildCatalog(presets: Preset[]): Entry[] {
  const byId = new Map(BUILT_IN.map((entry) => [entry.id, { ...entry }]));
  for (const preset of presets) {
    const builtIn = byId.get(preset.id);
    if (builtIn) {
      builtIn.docsUrl ??= safeUrl(preset.docsUrl);
      continue;
    }
    byId.set(preset.id, {
      id: preset.id,
      name: preset.name,
      category: preset.category,
      where: "pi",
      coverage: preset.id === "notion" ? ["sync", "export"] : ["export"],
      desc: PRESET_DESC[preset.category]
        ?? (preset.format ? `Imports ${article(lowerFirst(formatLabel(preset.format)))}.` : `Imports a ${preset.name} export.`),
      auth: preset.id === "notion" ? "Notion browser sign-in or a Markdown export" : `A ${preset.name} export`,
      preset,
      docsUrl: safeUrl(preset.docsUrl),
    });
  }
  return [...byId.values()];
}

const lowerFirst = (s: string) => (/^[A-Z][a-z]/.test(s) ? s[0].toLowerCase() + s.slice(1) : s);
const article = (s: string) => `${/^([aeiou]|HTML|ICS|OPML)/i.test(s) ? "an" : "a"} ${s}`;

/** An entry for a worker whose connector ID is not in the catalog, so it still shows up. */
export function unknownEntry(id: string): Entry {
  return { id, name: id, category: "Other", where: "pi", coverage: [], desc: "Reported by a worker.", auth: "Configured on the worker", unknown: true };
}

const fold = (s: string) => s.normalize("NFKD").replace(/[̀-ͯ]/g, "").toLowerCase();

function haystack(entry: Entry): string {
  return fold([
    entry.name, entry.id.replace(/_/g, " "), entry.category, entry.desc, entry.auth, entry.preset?.format ?? "", entry.preset ? formatLabel(entry.preset.format) : "",
    ...entry.coverage.map((c) => COVERAGE[c].label),
  ].join(" "));
}

/** Every word of the query must appear somewhere in the entry. */
export function matches(entry: Entry, query: string): boolean {
  const words = fold(query).split(/\s+/).filter(Boolean);
  if (!words.length) return true;
  const hay = haystack(entry);
  return words.every((word) => hay.includes(word));
}

/** Name matches rank above matches elsewhere; ties keep catalog order. */
export function rank(entry: Entry, query: string): number {
  const q = fold(query.trim());
  if (!q) return 0;
  const name = fold(entry.name);
  if (name === q) return 0;
  if (name.startsWith(q)) return 1;
  if (name.split(/\s+/).some((w) => w.startsWith(q))) return 2;
  return 3;
}

export type Filter = { query: string; coverage: Coverage | "all"; category: string | "all" };

export function filterCatalog(entries: Entry[], filter: Filter): Entry[] {
  const hits = entries.filter((entry) =>
    (filter.coverage === "all" || entry.coverage.includes(filter.coverage))
    && (filter.category === "all" || entry.category === filter.category)
    && matches(entry, filter.query));
  if (!filter.query.trim()) return hits;
  return hits.map((entry, i) => ({ entry, i, r: rank(entry, filter.query) }))
    .sort((a, b) => a.r - b.r || a.i - b.i).map((x) => x.entry);
}

export function categories(entries: Entry[]): string[] {
  return [...new Set(entries.map((entry) => entry.category))].sort((a, b) =>
    a === "Other" ? 1 : b === "Other" ? -1 : a.localeCompare(b));
}

export function coverageCounts(entries: Entry[]): Record<Coverage | "all", number> {
  const counts = { all: entries.length, sync: 0, export: 0, folder: 0 };
  for (const entry of entries) for (const c of entry.coverage) counts[c]++;
  return counts;
}

/** Groups entries by category, in the order categories() gives. */
export function byCategory(entries: Entry[]): { category: string; entries: Entry[] }[] {
  return categories(entries).map((category) => ({ category, entries: entries.filter((e) => e.category === category) }));
}

export const PRESETS = parsePresets(presetData);
export const CATALOG = buildCatalog(PRESETS);
