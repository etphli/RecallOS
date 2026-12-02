import { describe, expect, it } from "vitest";
import { lineDiff, parseUnified } from "./diff";

describe("diff", () => {
  it("produces hunks with adds and deletes", () => {
    const d = lineDiff("a\nb\nc\nd", "a\nB\nc\nd\ne");
    expect(d.filter((l) => l.kind === "add").map((l) => l.text)).toEqual(["B", "e"]);
    expect(d.filter((l) => l.kind === "del").map((l) => l.text)).toEqual(["b"]);
    expect(d[0].kind).toBe("hunk");
  });
  it("parses unified diffs from the native preview", () => {
    const d = parseUnified("--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n a\n-b\n+c");
    expect(d.map((l) => l.kind)).toEqual(["hunk", "ctx", "del", "add"]);
  });
});
