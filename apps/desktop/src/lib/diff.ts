export type DiffLine = { kind: "ctx" | "add" | "del" | "hunk"; text: string };

/** Line diff (LCS) rendered as unified hunks with `context` lines around changes. */
export function lineDiff(before: string, after: string, context = 3): DiffLine[] {
  const a = before.split("\n");
  const b = after.split("\n");
  const n = a.length;
  const m = b.length;
  if (n * m > 4_000_000) return [{ kind: "hunk", text: "File too large to diff here" }];
  const dp: Uint32Array[] = Array.from({ length: n + 1 }, () => new Uint32Array(m + 1));
  for (let i = n - 1; i >= 0; i--)
    for (let j = m - 1; j >= 0; j--) dp[i][j] = a[i] === b[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
  const ops: { kind: "ctx" | "add" | "del"; text: string; ai: number; bi: number }[] = [];
  let i = 0;
  let j = 0;
  while (i < n || j < m) {
    if (i < n && j < m && a[i] === b[j]) ops.push({ kind: "ctx", text: a[i], ai: i++, bi: j++ });
    else if (j < m && (i >= n || dp[i][j + 1] >= dp[i + 1][j])) ops.push({ kind: "add", text: b[j], ai: i, bi: j++ });
    else ops.push({ kind: "del", text: a[i], ai: i++, bi: j });
  }
  const out: DiffLine[] = [];
  const changed = ops.map((o) => o.kind !== "ctx");
  let k = 0;
  while (k < ops.length) {
    if (!changed[k]) {
      k++;
      continue;
    }
    const start = Math.max(0, k - context);
    let end = k;
    while (end < ops.length) {
      let next = end;
      while (next < ops.length && changed[next]) next++;
      let gap = next;
      while (gap < ops.length && !changed[gap]) gap++;
      if (gap < ops.length && gap - next <= context * 2) end = gap;
      else {
        end = Math.min(ops.length, next + context);
        break;
      }
    }
    const first = ops[start];
    out.push({ kind: "hunk", text: `@@ -${first.ai + 1} +${first.bi + 1} @@` });
    for (let x = start; x < end; x++) out.push({ kind: ops[x].kind, text: ops[x].text });
    k = end;
  }
  return out;
}

/** Parses a unified diff string (as returned by the native preview) into lines. */
export function parseUnified(diff: string): DiffLine[] {
  const lines: DiffLine[] = [];
  let oldRemaining = 0;
  let newRemaining = 0;
  for (const line of diff.split("\n")) {
    const header = /^@@ -\d+(?:,(\d+))? \+\d+(?:,(\d+))? @@/.exec(line);
    if (header) {
      oldRemaining = Number(header[1] ?? 1);
      newRemaining = Number(header[2] ?? 1);
      lines.push({ kind: "hunk", text: line });
    } else if (line === "\\ No newline at end of file" && lines.length) {
      lines.push({ kind: "ctx", text: line });
    } else if (oldRemaining > 0 || newRemaining > 0) {
      const text = line.slice(1);
      switch (line[0]) {
        case "+":
          newRemaining--;
          lines.push({ kind: "add", text });
          break;
        case "-":
          oldRemaining--;
          lines.push({ kind: "del", text });
          break;
        case " ":
          oldRemaining--;
          newRemaining--;
          lines.push({ kind: "ctx", text });
          break;
      }
    }
  }
  return lines;
}
