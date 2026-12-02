import type { GraphNode } from "../api/types";
import { kindLabel } from "./format";

const WORDS = /[\p{L}\p{N}]+/gu;

function fold(word: string) {
  return word.toLowerCase().normalize("NFD").replace(/\p{M}/gu, "");
}

export function searchWords(text: string) {
  return (text.match(WORDS) ?? []).map(fold);
}

export function searchCachedNodes(
  nodes: Iterable<GraphNode>,
  scope: ReadonlySet<string>,
  terms: string[],
  limit: number,
) {
  if (!terms.length) return [];
  const matches: { node: GraphNode; score: number }[] = [];
  for (const node of nodes) {
    if (node.archived || !scope.has(node.domain_id)) continue;
    const title = searchWords(node.title);
    const kind = searchWords(`${node.kind} ${kindLabel(node.kind)}`);
    const summary = searchWords(node.summary);
    const weights = terms.map<number>((term) => {
      if (title.some((word) => word.startsWith(term))) return 3;
      if (kind.some((word) => word.startsWith(term))) return 2;
      if (summary.some((word) => word.startsWith(term))) return 1;
      return 0;
    });
    if (weights.every(Boolean)) matches.push({ node, score: weights.reduce((sum, weight) => sum + weight, 0) });
  }
  return matches
    .sort((a, b) => b.score - a.score || a.node.title.localeCompare(b.node.title) || a.node.id.localeCompare(b.node.id))
    .slice(0, limit)
    .map(({ node }) => node);
}

export function matchingExcerpt(text: string, terms: string[]) {
  const content = text.trim().replace(/\s+/g, " ");
  const match = Array.from(content.matchAll(WORDS)).find(([word]) => terms.some((term) => fold(word).startsWith(term)));
  if (!match) return null;
  const start = Math.max(0, match.index - 45);
  const end = Math.min(content.length, Math.max(start + 150, match.index + match[0].length));
  return `${start ? "…" : ""}${content.slice(start, end).trim()}${end < content.length ? "…" : ""}`;
}
