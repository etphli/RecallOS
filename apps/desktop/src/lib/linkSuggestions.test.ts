import { expect, test } from "vitest";
import type { Edge, GraphNode, Neighborhood, Source } from "../api/types";
import { suggestLinks, unavailableLinkTargets } from "./linkSuggestions";

function item(id: string, title: string, domain_id = "school", archived = false): GraphNode {
  return { id, title, domain_id, archived, kind: "note", summary: "", properties: {}, confidence: 1,
    user_locked: false, created_at: "", updated_at: "" };
}

function edge(from_node_id: string, to_node_id: string): Edge {
  return { id: `${from_node_id}-${to_node_id}`, from_node_id, to_node_id, relation: "RELATED_TO",
    weight: 1, user_locked: false, source_id: null, created_at: "" };
}

function source(domain_hint: string, raw_text: string): Source {
  return { id: domain_hint, raw_text, domain_hint, connector: "fixture", external_id: domain_hint,
    raw_uri: null, content_hash: "", device_id: null, metadata: {}, synced_at: "" };
}

test("ranks visible references and shared neighbors while leaving unrelated or existing links out", () => {
  const node = item("current", "Motion lab report");
  const full = [node, item("course", "Mechanics"), item("neighbor", "Data appendix"),
    item("named", "Velocity calibrations"), item("similar", "Motion glossary"), item("weak", "Project report"),
    item("private", "Motion diary", "hidden"), item("archived", "Motion draft", "school", true)];
  const edges = [edge("course", "current"), edge("neighbor", "course"), edge("private", "course")];
  const neighborhood: Neighborhood = { node, nodes: full, edges, sources: [source("school", "See Velocity calibrations for the raw data.")] };
  const suggestions = suggestLinks({ node, nodes: new Map(full.map((n) => [n.id, n])), edges: [...edges, ...edges], neighborhood,
    scope: new Set(["school"]), excluded: unavailableLinkTargets(node.id, edges) });
  expect(suggestions.map(({ node: match }) => match.id)).toEqual(["named", "similar", "neighbor"]);
  expect(suggestions.filter((match) => match.batchEligible).map(({ node: match }) => match.id)).toEqual(["named"]);
  expect(suggestions.find(({ node: match }) => match.id === "neighbor")?.reason).toBe("Both link to Mechanics");
});

test("hidden neighbors and source domains do not supply recommendation evidence", () => {
  const node = item("source", "Calendar reminders");
  const full = [node, item("private", "Private folder", "personal"), item("candidate", "Field activity")];
  const edges = [edge("private", "source"), edge("private", "candidate")];
  const neighborhood: Neighborhood = { node, nodes: full, edges, sources: [source("personal", "Read Field activity before Friday.")] };
  expect(suggestLinks({ node, nodes: new Map(full.map((n) => [n.id, n])), edges, neighborhood,
    scope: new Set(["school"]), excluded: unavailableLinkTargets(node.id, edges) })).toEqual([]);
});

test("finds an older node whose indexed source names this node even when the titles have no overlap", () => {
  const node = item("source", "Launch angle calibration");
  const older = item("older", "Field measurements");
  const result = { node: older, score: 1, sources: [source("school", "See Launch angle calibration for our setup.")] };
  const matches = suggestLinks({ node, nodes: new Map([[node.id, node]]), edges: [], neighborhood: undefined,
    indexed: [result], scope: new Set(["school"]), excluded: new Set([node.id]) });
  expect(matches).toEqual([{ node: older, reason: "Names this node in its sources", batchEligible: true }]);
  expect(suggestLinks({ node, nodes: new Map([[node.id, node]]), edges: [], neighborhood: undefined,
    indexed: [{ ...result, sources: [source("personal", result.sources[0].raw_text)] }],
    scope: new Set(["school"]), excluded: new Set([node.id]) })).toEqual([]);
});

test("promotes two distinct notes with the same specific topic in their summaries and the same subject", () => {
  const node = { ...item("source", "Microscopy notes"), summary: "Compare mitochondrial respiration across tissues." };
  const related = { ...item("related", "Revision sheet"), summary: "Diagrams of mitochondrial respiration and cellular energy." };
  const unrelated = { ...item("unrelated", "Field journal"), summary: "Photographs and collection dates." };
  const course = item("course", "Biology");
  const edges = [node, related, unrelated].map((n) => ({ ...edge(n.id, course.id), relation: "BELONGS_TO" }));
  const nodes = new Map([node, related, unrelated, course].map((n) => [n.id, n]));
  const ranked = suggestLinks({ node, nodes, edges, neighborhood: undefined,
    scope: new Set(["school"]), excluded: unavailableLinkTargets(node.id, edges) });
  expect(ranked.map(({ node: n, batchEligible }) => [n.id, batchEligible])).toEqual([[related.id, true], [unrelated.id, false]]);
  expect(ranked[0].reason).toContain("mitochondrial");
});
