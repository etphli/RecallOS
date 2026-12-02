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

  it("keeps header-like content in counted hunks and skips metadata between files", () => {
    const d = parseUnified([
      "diff --git a/x b/x",
      "index abc..def 100644",
      "--- a/x",
      "+++ b/x",
      "@@ -1 +1 @@",
      "---- removed heading",
      "\\ No newline at end of file",
      "++++ added heading",
      "diff --git a/y b/y",
      "index ghi..jkl 100644",
      "--- a/y",
      "+++ b/y",
      "@@ -0,0 +1 @@",
      "+a new line",
      "",
    ].join("\n"));
    expect(d).toEqual([
      { kind: "hunk", text: "@@ -1 +1 @@" },
      { kind: "del", text: "--- removed heading" },
      { kind: "ctx", text: "\\ No newline at end of file" },
      { kind: "add", text: "+++ added heading" },
      { kind: "hunk", text: "@@ -0,0 +1 @@" },
      { kind: "add", text: "a new line" },
    ]);
  });
});
