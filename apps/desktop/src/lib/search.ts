const WORDS = /[\p{L}\p{N}]+/gu;

function fold(word: string) {
  return word.toLowerCase().normalize("NFD").replace(/\p{M}/gu, "");
}

export function searchWords(text: string) {
  return (text.match(WORDS) ?? []).map(fold);
}

export function matchingExcerpt(text: string, terms: string[]) {
  const content = text.trim().replace(/\s+/g, " ");
  const match = Array.from(content.matchAll(WORDS)).find(([word]) => terms.some((term) => fold(word).startsWith(term)));
  if (!match) return null;
  const start = Math.max(0, match.index - 45);
  const end = Math.min(content.length, Math.max(start + 150, match.index + match[0].length));
  return `${start ? "…" : ""}${content.slice(start, end).trim()}${end < content.length ? "…" : ""}`;
}
