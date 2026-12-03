import type { Edge, GraphNode, Neighborhood } from "../api/types";
import { searchWords } from "./search";

const commonWords = new Set([
  "about", "also", "and", "another", "any", "are", "both", "but", "can", "document", "even", "file", "for", "from",
  "had", "has", "have", "how", "into", "item", "latest", "module", "new", "not", "note", "notes", "one", "project",
  "report", "school", "some", "task", "that", "the", "their", "these", "this", "two", "use", "was", "were", "what",
  "will", "with", "you", "your",
]);

const meaningfulWords = (words: string[]) => [...new Set(words.filter((word) => (
  word.length >= 3 && /\p{L}/u.test(word) && !commonWords.has(word)
)))];

function otherEnd(edge: Edge, id: string) {
  if (edge.from_node_id === id) return edge.to_node_id;
  if (edge.to_node_id === id) return edge.from_node_id;
  return undefined;
}

export function unavailableLinkTargets(id: string, edges: Iterable<Edge>) {
  const excluded = new Set([id]);
  for (const edge of edges) {
    const other = otherEnd(edge, id);
    if (other) excluded.add(other);
  }
  return excluded;
}

type Suggestion = { node: GraphNode; reason: string; batchEligible: boolean };

export function suggestLinks({ node, nodes, edges, neighborhood, scope, excluded }: {
  node: GraphNode;
  nodes: ReadonlyMap<string, GraphNode>;
  edges: Iterable<Edge>;
  neighborhood: Neighborhood | undefined;
  scope: ReadonlySet<string>;
  excluded: ReadonlySet<string>;
}): Suggestion[] {
  if (!scope.has(node.domain_id) || node.archived) return [];

  // Link evidence comes only from currently visible nodes, including any fetched neighbors.
  const visible = new Map<string, GraphNode>();
  for (const n of [...(neighborhood?.nodes ?? []), ...nodes.values()]) {
    if (scope.has(n.domain_id) && !n.archived) visible.set(n.id, n);
  }

  const degree = new Map<string, number>();
  const shared = new Map<string, Set<string>>();
  const seen = new Set<string>();
  for (const edge of edges) {
    if (seen.has(edge.id) || !visible.has(edge.from_node_id) || !visible.has(edge.to_node_id)) continue;
    seen.add(edge.id);
    for (const [from, to] of [[edge.from_node_id, edge.to_node_id], [edge.to_node_id, edge.from_node_id]]) {
      degree.set(from, (degree.get(from) ?? 0) + 1);
      if (excluded.has(from) || to === node.id || !excluded.has(to)) continue;
      const via = shared.get(from) ?? new Set<string>();
      via.add(to);
      shared.set(from, via);
    }
  }

  const ownTitle = new Set(meaningfulWords(searchWords(node.title)));
  const ownSummary = new Set(meaningfulWords(searchWords(node.summary.slice(0, 1200))));
  const evidence = [node.summary.slice(0, 1200), ...(neighborhood?.sources ?? [])
    .filter((source) => scope.has(source.domain_hint))
    .slice(0, 3)
    .map((source) => source.raw_text.slice(0, 4000))]
    .map((value) => ` ${searchWords(value).join(" ")} `);

  const ranked: (Suggestion & { score: number })[] = [];
  for (const candidate of visible.values()) {
    if (excluded.has(candidate.id)) continue;
    const title = searchWords(candidate.title);
    const terms = meaningfulWords(title);
    const overlap = terms.filter((term) => ownTitle.has(term));
    const summary = terms.filter((term) => ownSummary.has(term));
    const via = [...shared.get(candidate.id) ?? []].sort((a, b) => (degree.get(a) ?? 0) - (degree.get(b) ?? 0));
    const named = terms.length >= 2 && evidence.some((text) => text.includes(` ${title.join(" ")} `));
    const score = (named ? 8 : 0) + overlap.length * 3 + summary.length + via.slice(0, 3)
      .reduce((sum, id) => sum + 4 / Math.sqrt(Math.max(2, degree.get(id) ?? 0)), 0);
    if (!score) continue;

    const neighbor = via[0] && visible.get(via[0]);
    const reason = named ? "Named in this node’s summary or sources"
      : neighbor ? `Both link to ${neighbor.title}${via.length > 1 ? ` and ${via.length - 1} more` : ""}`
      : overlap.length ? `Both titles include ${overlap.slice(0, 3).join(", ")}`
      : `Shares ${summary.slice(0, 3).join(", ")} with this node’s summary`;
    const batchEligible = candidate.domain_id === node.domain_id && (named || overlap.length >= 2);
    ranked.push({ node: candidate, reason, score, batchEligible });
  }

  return ranked.sort((a, b) => b.score - a.score || a.node.title.localeCompare(b.node.title) || a.node.id.localeCompare(b.node.id))
    .slice(0, 6);
}
