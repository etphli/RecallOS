import { describe, expect, it } from "vitest";
import presetData from "./import-presets.json";
import {
  BUILT_IN, CATALOG, PRESETS, buildCatalog, byCategory, categories, coverageCounts, filterCatalog, matches, parsePresets,
  unknownEntry, type Preset,
} from "./catalog";

const preset = (over: Partial<Preset> = {}): Preset => ({
  id: "notion", name: "Notion", category: "Notes", format: "ZIP of Markdown and CSV",
  instructions: "Settings, Export, Markdown & CSV.", docsUrl: "https://www.notion.so/help/export-your-content",
  examplePath: "/var/lib/recallos-notion/inbox/notion.zip", ...over,
});
const all = { query: "", coverage: "all", category: "all" } as const;

describe("parsePresets", () => {
  it("drops malformed rows and duplicate IDs", () => {
    const parsed = parsePresets([preset(), { ...preset(), name: "Second Notion" }, { id: "x" }, null, 4, { name: "No ID" }]);
    expect(parsed.map((p) => p.name)).toEqual(["Notion"]);
  });
  it("tolerates a non-array file", () => {
    expect(parsePresets({ presets: [] })).toEqual([]);
  });
  it("defaults a missing category to Other", () => {
    expect(parsePresets([{ ...preset(), category: "" }])[0].category).toBe("Other");
  });
});

describe("buildCatalog", () => {
  it("keeps Notion exports available alongside browser sign-in", () => {
    const entry = buildCatalog([preset()]).find((e) => e.id === "notion")!;
    expect(entry.coverage).toEqual(["sync", "export"]);
    expect(entry.preset?.examplePath).toBe("/var/lib/recallos-notion/inbox/notion.zip");
    expect(entry.docsUrl).toBe("https://www.notion.so/help/export-your-content");
  });
  it("describes presets by what their category brings in", () => {
    const [tasks] = buildCatalog([preset({ id: "jira", name: "Jira", category: "Tasks", format: "csv" })]).filter((e) => e.id === "jira");
    expect(tasks.desc).toBe("Issue and task rows from a CSV export.");
    const [odd] = buildCatalog([preset({ id: "x", name: "X", category: "Misc", format: "opml" })]).filter((e) => e.id === "x");
    expect(odd.desc).toBe("Imports an OPML feed list.");
  });
  it("keeps a built-in source when a preset shares its ID", () => {
    const entry = buildCatalog([preset({ id: "claude", name: "Claude export" })]).find((e) => e.id === "claude")!;
    expect(entry.name).toBe("Claude");
    expect(entry.preset).toBeUndefined();
    expect(entry.docsUrl).toBe("https://www.notion.so/help/export-your-content");
  });
  it("rejects unsafe help links", () => {
    expect(buildCatalog([preset({ docsUrl: "javascript:alert(1)" })]).find((e) => e.id === "notion")!.docsUrl).toBeUndefined();
  });
  it("keeps API sync and exported-file coverage explicit for built-ins", () => {
    const cov = Object.fromEntries(BUILT_IN.map((e) => [e.id, e.coverage]));
    expect(cov.canvas).toEqual(["sync"]);
    expect(cov.outlook).toEqual(["sync", "export"]);
    expect(cov.breezer).toEqual(["export"]);
    expect(cov.local_fs).toEqual(["folder"]);
  });
});

describe("search and filters", () => {
  const entries = buildCatalog([preset(), preset({ id: "obsidian", name: "Obsidian", category: "Notes", format: "Vault folder of Markdown" })]);
  it("matches name, category, format and coverage, ignoring case and accents", () => {
    expect(matches(entries.find((e) => e.id === "notion")!, "NOTÍON")).toBe(true);
    expect(filterCatalog(entries, { ...all, query: "markdown" }).map((e) => e.id)).toEqual(["notion", "obsidian"]);
    expect(filterCatalog(entries, { ...all, query: "api sync google" }).map((e) => e.id)).toEqual(["gdrive", "gmail", "gcal"]);
  });
  it("requires every word to match", () => {
    expect(filterCatalog(entries, { ...all, query: "notion csv" }).map((e) => e.id)).toEqual(["notion"]);
    expect(filterCatalog(entries, { ...all, query: "notion github" })).toEqual([]);
  });
  it("ranks name matches first", () => {
    const ids = filterCatalog(entries, { ...all, query: "files" }).map((e) => e.id);
    expect(ids[0]).toBe("local_fs");
  });
  it("filters by coverage and category", () => {
    expect(filterCatalog(entries, { ...all, coverage: "folder" }).map((e) => e.id)).toEqual(["local_fs"]);
    const exports = filterCatalog(entries, { ...all, coverage: "export" }).map((e) => e.id);
    expect(exports).toEqual(expect.arrayContaining(["outlook", "onenote", "claude", "breezer", "notion", "obsidian"]));
    expect(exports).not.toContain("canvas");
    expect(filterCatalog(entries, { ...all, category: "Notes" }).every((e) => e.category === "Notes")).toBe(true);
  });
  it("counts sources that offer both sync and export in each", () => {
    const counts = coverageCounts(entries);
    expect(counts.all).toBe(entries.length);
    expect(counts.sync + counts.export + counts.folder).toBe(entries.length + 3);
  });
  it("groups by category with Other last", () => {
    const groups = byCategory([...entries, unknownEntry("mystery")]);
    expect(groups.at(-1)).toMatchObject({ category: "Other", entries: [{ id: "mystery", unknown: true }] });
  });
});

describe("delivered import-presets.json", () => {
  it("is an array the parser keeps in full", () => {
    expect(Array.isArray(presetData)).toBe(true);
    expect(PRESETS.length).toBe((presetData as unknown[]).length);
  });
  it("gives every preset the fields the setup guide needs", () => {
    for (const p of PRESETS) {
      expect(p.id, p.name).toMatch(/^[a-z0-9_]+$/);
      expect(p.examplePath, p.id).not.toBe("");
      expect(p.instructions, p.id).not.toBe("");
      expect(p.format, p.id).not.toBe("");
      expect(p.docsUrl, p.id).toMatch(/^https:\/\//);
    }
  });
  it("produces a catalog with unique IDs and explicit coverage", () => {
    const ids = CATALOG.map((e) => e.id);
    expect(new Set(ids).size).toBe(ids.length);
    expect(CATALOG.every((e) => e.coverage.length > 0)).toBe(true);
    expect(CATALOG.length).toBeGreaterThan(BUILT_IN.length);
    expect(categories(CATALOG)).not.toContain("");
  });
  it("finds each preset by its own name", () => {
    for (const p of PRESETS) {
      const hits = filterCatalog(CATALOG, { ...all, query: p.name });
      expect(hits.some((e) => e.id === p.id || BUILT_IN.some((b) => b.id === p.id)), p.name).toBe(true);
    }
  });
});
