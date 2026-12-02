import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import type { Change, Edge, GraphNode } from "../../api/types";
import { ChangeList } from "./DiffCards";

const node = {
  id: "field-notes",
  title: "Field notes",
  kind: "note",
  domain_id: "projects",
  summary: "Survey findings",
  properties: { next_step: "Check the north trail" },
  confidence: 0.65,
  archived: false,
  user_locked: false,
  created_at: "",
  updated_at: "",
} satisfies GraphNode;

describe("graph edit previews", () => {
  it("shows the contents of a new node and later confidence and archive changes", () => {
    const changes: Change[] = [
      { entity: "node", id: node.id, before: null, after: node },
      {
        entity: "node",
        id: node.id,
        before: node,
        after: { ...node, summary: "Survey complete", confidence: 0.9, archived: true, user_locked: true },
      },
    ];
    const html = renderToStaticMarkup(createElement(ChangeList, { changes }));
    expect(html).toContain("<ins>Survey findings</ins>");
    expect(html).toContain("<ins>Check the north trail</ins>");
    expect(html).toContain("<ins>0.65</ins>");
    expect(html).toContain("<del>0.65</del>");
    expect(html).toContain("<ins>0.9</ins>");
    expect(html).toContain("<ins>Survey complete</ins>");
    expect(html).toContain("Locked");
  });

  it("includes every link and shows both sides of a re-link", () => {
    const changes: Change[] = Array.from({ length: 10 }, (_, i) => {
      const edge = {
        id: `link-${i}`,
        from_node_id: "old-notes",
        to_node_id: `landmark-${i + 1}`,
        relation: "REFERENCES",
        weight: 0.5,
        user_locked: false,
        source_id: null,
        created_at: "",
      } satisfies Edge;
      return { entity: "edge", id: edge.id, before: edge, after: { ...edge, from_node_id: node.id } };
    });
    const html = renderToStaticMarkup(createElement(ChangeList, { changes }));
    expect(html).toContain("landmark-10");
    expect(html).toContain("<del>old-notes</del>");
    expect(html).toContain("<ins>field-notes</ins>");
  });
});
