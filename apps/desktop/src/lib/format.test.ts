import { describe, expect, it } from "vitest";
import { count, sourceExcerpt } from "./format";

describe("count", () => {
  it("uses the singular only for one", () => {
    expect(count(1, "node")).toBe("1 node");
    expect(count(0, "link")).toBe("0 links");
    expect(count(5000, "node")).toBe(`${(5000).toLocaleString()} nodes`);
  });
});

describe("sourceExcerpt", () => {
  it("drops chat export speaker labels", () => {
    expect(sourceExcerpt("human:\nField survey notes\n\n", { conversation: true })).toBe("Field survey notes");
    expect(sourceExcerpt("human:\nPlan the trip\n\nassistant:\nSure, start with dates", { conversation: true }))
      .toBe("Plan the trip Sure, start with dates");
    expect(sourceExcerpt("**User:** what is entropy?", { conversation: true })).toBe("what is entropy?");
  });

  it("keeps labels in ordinary notes", () => {
    expect(sourceExcerpt("User: research participants")).toBe("User: research participants");
  });

  it("cuts long text at a word", () => {
    const text = "word ".repeat(40);
    const out = sourceExcerpt(text, { max: 30 });
    expect(out.endsWith("word…")).toBe(true);
    expect(out.length).toBeLessThanOrEqual(31);
  });

  it("returns nothing when it would only repeat the title", () => {
    expect(sourceExcerpt("human:\nField survey notes", { conversation: true, title: "Field survey notes" })).toBe("");
  });
});
