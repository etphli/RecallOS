import type { Edge, GraphNode, Neighborhood, SearchResult, Source } from "../api/types";
import { searchWords } from "./search";

const commonWords = new Set([
  "about", "also", "and", "another", "any", "are", "both", "but", "can", "document", "even", "file", "for", "from",
  "had", "has", "have", "how", "into", "item", "latest", "module", "new", "not", "note", "notes", "one", "project",
  "report", "school", "some", "task", "that", "the", "their", "these", "this", "two", "use", "was", "were", "what",
  "will", "with", "you", "your",
]);

const meaningfulWords = (words: string[]) => [...new Set(words.filter((word) => (
  word.length >= 3 && word.length <= 64 && /\p{L}/u.test(word) && !commonWords.has(word)
)))];

export function linkSearchQuery(node: GraphNode) {
  const title = meaningfulWords(searchWords(node.title)).slice(0, 8);
  const summary = meaningfulWords(searchWords(node.summary.slice(0, 480))).slice(0, 6);
  return [...new Set([...title, ...summary])].join(" ");
}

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

function phrase(text: string) {
  return ` ${searchWords(text).join(" ")} `;
}

function visibleEvidence(sources: Source[], scope: ReadonlySet<string>) {
  return sources.filter((source) => scope.has(source.domain_hint));
}

export function linkSourceSearchQuery(sources: Source[], scope: ReadonlySet<string>) {
  const texts = visibleEvidence(sources, scope).slice(0, 4).map((source) => source.raw_text.slice(0, 4000));
  const references = texts.flatMap((text) => [...text.matchAll(/\b(?:see|read|consult|refer to)\s+([^.!?;\n]{1,90})/giu)]
    .flatMap((match) => searchWords(match[1]).slice(0, 8)));
  const fallback = texts.flatMap((text) => meaningfulWords(searchWords(text)).slice(0, 6));
  return meaningfulWords([...references, ...fallback]).slice(0, 24).join(" ");
}

function mentions(title: string, tokens: string[], text: string[]) {
  return meaningfulWords(tokens).length >= 2 && text.some((value) => value.includes(title));
}

export function suggestLinks({ node, nodes, edges, neighborhood, indexed = [], scope, excluded }: {
  node: GraphNode;
  nodes: ReadonlyMap<string, GraphNode>;
  edges: Iterable<Edge>;
  neighborhood: Neighborhood | undefined;
  indexed?: SearchResult[];
  scope: ReadonlySet<string>;
  excluded: ReadonlySet<string>;
}): Suggestion[] {
  if (!scope.has(node.domain_id) || node.archived) return [];

  const visible = new Map<string, GraphNode>();
  for (const n of [...indexed.map((result) => result.node), ...(neighborhood?.nodes ?? []), ...nodes.values()]) {
    if (scope.has(n.domain_id) && !n.archived) visible.set(n.id, n);
    else visible.delete(n.id);
  }
  const indexedById = new Map(indexed.filter(({ node }) => scope.has(node.domain_id) && !node.archived)
    .map((result) => [result.node.id, result]));

  const degree = new Map<string, number>();
  const shared = new Map<string, Set<string>>();
  const groups = new Map<string, Set<string>>();
  const seen = new Set<string>();
  for (const edge of edges) {
    if (seen.has(edge.id) || !visible.has(edge.from_node_id) || !visible.has(edge.to_node_id)) continue;
    seen.add(edge.id);
    if (edge.relation === "BELONGS_TO" || edge.relation === "ATTACHED_TO") {
      const parents = groups.get(edge.from_node_id) ?? new Set();
      parents.add(edge.to_node_id);
      groups.set(edge.from_node_id, parents);
    }
    for (const [from, to] of [[edge.from_node_id, edge.to_node_id], [edge.to_node_id, edge.from_node_id]]) {
      degree.set(from, (degree.get(from) ?? 0) + 1);
      if (excluded.has(from) || to === node.id || !excluded.has(to)) continue;
      const via = shared.get(from) ?? new Set<string>();
      via.add(to);
      shared.set(from, via);
    }
  }

  const ownTitleTokens = searchWords(node.title);
  const ownTitle = new Set(meaningfulWords(ownTitleTokens));
  const topics = new Set([...ownTitle, ...meaningfulWords(searchWords(node.summary.slice(0, 480)))]);
  const frequency = new Map<string, number>();
  const documents = [...visible.values()].map((candidate) => {
    const title = searchWords(candidate.title);
    const terms = meaningfulWords([...title, ...searchWords(candidate.summary.slice(0, 480))]);
    const matches = terms.filter((term) => topics.has(term));
    for (const term of matches) frequency.set(term, (frequency.get(term) ?? 0) + 1);
    return { candidate, title, matches };
  });
  const ownSources = visibleEvidence(neighborhood?.sources ?? [], scope);
  const ownSourceIds = new Set(ownSources.map((source) => source.id));
  const evidence = [node.summary.slice(0, 1200), ...ownSources.map((source) => source.raw_text.slice(0, 4000))].map(phrase);
  const ownPhrase = phrase(node.title);

  const ranked: (Suggestion & { score: number })[] = [];
  for (const { candidate, title, matches } of documents) {
    if (excluded.has(candidate.id)) continue;
    const specific = matches.filter((term) => (frequency.get(term) ?? 0) < Math.max(4, documents.length * 0.22));
    const overlap = meaningfulWords(title).filter((term) => ownTitle.has(term) && specific.includes(term));
    const via = [...shared.get(candidate.id) ?? []].sort((a, b) => (degree.get(a) ?? 0) - (degree.get(b) ?? 0));
    const group = via.find((id) => groups.get(node.id)?.has(id) && groups.get(candidate.id)?.has(id));
    const targetSources = visibleEvidence(indexedById.get(candidate.id)?.sources ?? [], scope);
    const sameSource = targetSources.some((source) => ownSourceIds.has(source.id));
    const candidatePhrase = ` ${title.join(" ")} `;
    const named = candidatePhrase !== ownPhrase && mentions(candidatePhrase, title, evidence);
    const namesCurrent = candidatePhrase !== ownPhrase && mentions(ownPhrase, ownTitleTokens,
      [candidate.summary.slice(0, 1200), ...targetSources.map((source) => source.raw_text)].map(phrase));
    const topicScore = overlap.length * 3 + Math.min(4, specific.length - overlap.length) * 1.5;
    const score = (sameSource ? 12 : 0) + (named || namesCurrent ? 8 : 0) + topicScore + (group ? 2 : 0) + via.slice(0, 3)
      .reduce((sum, id) => sum + 4 / Math.sqrt(Math.max(2, degree.get(id) ?? 0)), 0);
    if (score < 1.5) continue;

    const neighbor = visible.get(group ?? via[0]);
    const topic = specific.slice(0, 3).join(", ");
    let reason = neighbor ? `Both link to ${neighbor.title}` : "";
    if (topic) reason = reason ? `${reason} and share ${topic}` : `Shared topic · ${topic}`;
    if (sameSource) reason = "Shares a source with this node";
    else if (named) reason = "Named in this node’s summary or sources";
    else if (namesCurrent) reason = targetSources.some((source) => phrase(source.raw_text).includes(ownPhrase))
      ? "Names this node in its sources" : "Names this node in its summary";
    const batchEligible = candidate.domain_id === node.domain_id
      && (sameSource || named || namesCurrent || overlap.length >= 2 || (group !== undefined && specific.length >= 2));
    ranked.push({ node: candidate, reason, score, batchEligible });
  }

  return ranked.sort((a, b) => b.score - a.score || a.node.title.localeCompare(b.node.title) || a.node.id.localeCompare(b.node.id))
    .slice(0, 12)
    .map(({ node, reason, batchEligible }) => ({ node, reason, batchEligible }));
}
