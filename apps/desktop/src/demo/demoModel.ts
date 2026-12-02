import type { ChatEvent, ChatInput, ChatRequest, ChatStreamer } from "../api/chat";
import { HubError } from "../api/transport";
import type { GraphNode, Operation } from "../api/types";
import type { DemoHub } from "./demoHub";

/**
 * The demo's stand-in for Codex. It understands direct edit commands and streams
 * events in the same shape as /v1/chat/stream so the UI path is identical.
 */

export type Plan = {
  progress: string[];
  summary: string;
  text: string;
  operations?: Operation[];
  file?: { name: string; content: string };
};

const RELATIONS = ["TEACHES", "ENROLLED_IN", "SCORED_ON", "BELONGS_TO", "ATTACHED_TO", "MENTIONS", "RELATED_TO", "PREFERS", "LOCATED_ON"];
const KINDS = ["subject", "teacher", "grade", "assignment", "note", "email", "file", "person", "project", "preference", "event", "game_item"];

const strip = (s: string) => s.trim().replace(/^["'“”‘’]+|["'“”‘’.?!]+$/g, "").trim();

export function planFor(hub: DemoHub, req: ChatRequest): Plan {
  const msg = req.message.trim();
  const ctx = (req.node_ids ?? []).map((id) => hub.nodes.get(id)).filter(Boolean) as GraphNode[];
  const domainIds = hub.domains.map((d) => d.id);
  const progress = ["Reading your message", ctx.length ? `Reading ${ctx.length} selected node${ctx.length > 1 ? "s" : ""}` : "Searching the graph"];

  const resolve = (raw: string): GraphNode | string => {
    const name = strip(raw);
    if (/^(this|it|that|the selected( node)?)$/i.test(name)) return ctx[0] ?? "Select a node first, or name it.";
    const exact = hub.visibleNodes().find((n) => n.title.toLowerCase() === name.toLowerCase());
    if (exact) return exact;
    const hits = hub.search(name, undefined, undefined, 5);
    if (!hits.length) return `I couldn't find anything called “${name}”.`;
    if (hits.length > 1 && hits[0].score === hits[1].score && hits[0].node.title.toLowerCase() !== name.toLowerCase())
      return `“${name}” matches several nodes: ${hits.slice(0, 3).map((h) => `“${h.node.title}”`).join(", ")}. Which one?`;
    return hits[0].node;
  };
  const say = (text: string, summary = "No edit needed."): Plan => ({ progress, summary, text });
  const edit = (summary: string, text: string, operations: Operation[]): Plan => ({
    progress: [...progress, "Preparing edits", "Validating changes"],
    summary,
    text,
    operations,
  });

  // ── File edits ──
  if (req.file) {
    const { name, content } = req.file;
    progress.push(`Reading ${name}`);
    const rep = msg.match(/^replace\s+(.+?)\s+with\s+(.+)$/i);
    if (rep) {
      const [from, to] = [strip(rep[1]), strip(rep[2])];
      if (!content.includes(from)) return say(`“${from}” doesn't appear in ${name}, so there's nothing to replace.`);
      const count = content.split(from).length - 1;
      return { progress: [...progress, "Drafting the new file"], summary: `Exact text replacement, ${count} occurrence${count > 1 ? "s" : ""}.`, text: `I replaced ${count} occurrence${count > 1 ? "s" : ""} of “${from}” in ${name}. Review the diff before writing it to disk.`, file: { name, content: content.split(from).join(to) } };
    }
    if (/summary|summari[sz]e|tl;?dr|add .*links?|related/i.test(msg)) {
      const related = ctx.length ? ctx : hub.search(name.replace(/\.[a-z]+$/i, "").replace(/[-_]/g, " "), undefined, undefined, 3).map((r) => r.node);
      const lines = related.slice(0, 4).map((n) => `- ${n.title}: ${n.summary}`);
      const block = `## Related in RecallOS\n\n${lines.length ? lines.join("\n") : "- Nothing linked yet."}\n`;
      return { progress: [...progress, "Finding related nodes", "Drafting the new file"], summary: "Appended a section listing related nodes; existing text unchanged.", text: `I added a “Related in RecallOS” section to the end of ${name} with ${lines.length} linked item${lines.length === 1 ? "" : "s"}.`, file: { name, content: `${content.replace(/\s*$/, "")}\n\n${block}` } };
    }
    return say(`I have ${name} open. In the demo I can “replace <text> with <text>” or “add related links”. On a live hub, Codex handles any instruction.`);
  }

  let m: RegExpMatchArray | null;
  if ((m = msg.match(/^(?:rename|retitle)\s+(.+?)\s+(?:to|as)\s+(.+)$/i))) {
    const n = resolve(m[1]);
    if (typeof n === "string") return say(n);
    const title = strip(m[2]);
    return edit(`Rename “${n.title}” and lock the title so sync keeps it.`, `Renamed “${n.title}” to “${title}”. Manual edits lock the node, so future syncs won't overwrite it.`, [{ op: "update_node", id: n.id, title }]);
  }
  if ((m = msg.match(/^(?:move|reclassify)\s+(.+?)\s+(?:to|into)\s+(?:the\s+)?([\w-]+)(?:\s+domain)?$/i))) {
    const n = resolve(m[1]);
    if (typeof n === "string") return say(n);
    const d = m[2].toLowerCase();
    if (!domainIds.includes(d)) return say(`There's no “${d}” domain. Domains: ${domainIds.join(", ")}.`);
    if (n.domain_id === d) return say(`“${n.title}” is already in ${d}.`);
    return edit(`Move one node from ${n.domain_id} to ${d}. Its links stay attached.`, `Moved “${n.title}” from ${n.domain_id} to ${d}. AI clients without a ${d} grant will stop seeing it.`, [{ op: "move_node_domain", id: n.id, domain_id: d }]);
  }
  if ((m = msg.match(/^merge\s+(.+?)\s+(?:into|with)\s+(.+)$/i))) {
    const a = resolve(m[1]);
    const b = resolve(m[2]);
    if (typeof a === "string") return say(a);
    if (typeof b === "string") return say(b);
    return edit(
      "Propose a merge for review.",
      `Approve this proposal to merge “${a.title}” into “${b.title}”. The merge will move links and sources to “${b.title}” and archive “${a.title}”.`,
      [{ op: "merge_nodes", source_id: a.id, target_id: b.id }],
    );
  }
  if ((m = msg.match(/^(?:link|connect)\s+(.+?)\s+(?:to|with|and)\s+(.+?)(?:\s+as\s+([\w_ ]+))?$/i))) {
    const a = resolve(m[1]);
    const b = resolve(m[2]);
    if (typeof a === "string") return say(a);
    if (typeof b === "string") return say(b);
    const rel = (m[3] ?? "RELATED_TO").trim().toUpperCase().replace(/\s+/g, "_");
    if (!RELATIONS.includes(rel)) return say(`Use one of these relations: ${RELATIONS.join(", ")}.`);
    return edit(`Add one ${rel} link.`, `Linked “${a.title}” → “${b.title}” as ${rel}.`, [{ op: "link_nodes", from_node_id: a.id, to_node_id: b.id, relation: rel }]);
  }
  if ((m = msg.match(/^(?:unlink|disconnect)\s+(.+?)\s+(?:from|and)\s+(.+)$/i))) {
    const a = resolve(m[1]);
    const b = resolve(m[2]);
    if (typeof a === "string") return say(a);
    if (typeof b === "string") return say(b);
    const links = [...hub.edges.values()].filter((e) => (e.from_node_id === a.id && e.to_node_id === b.id) || (e.from_node_id === b.id && e.to_node_id === a.id));
    if (!links.length) return say(`“${a.title}” and “${b.title}” aren't linked.`);
    return edit(`Remove ${links.length} link${links.length > 1 ? "s" : ""}.`, `Unlinked “${a.title}” and “${b.title}”.`, links.map((e) => ({ op: "unlink_nodes", id: e.id })));
  }
  if ((m = msg.match(/^(?:archive|delete|remove|forget)\s+(.+)$/i))) {
    const n = resolve(m[1]);
    if (typeof n === "string") return say(n);
    return edit("Archive hides the node from the web and from AI clients. Undo restores it.", `Archived “${n.title}”.`, [{ op: "archive_node", id: n.id }]);
  }
  if ((m = msg.match(/^set\s+(?:the\s+)?([\w ]+?)\s+(?:of|for|on)\s+(.+?)\s+to\s+(.+)$/i))) {
    const n = resolve(m[2]);
    if (typeof n === "string") return say(n);
    const key = m[1].trim().toLowerCase().replace(/\s+/g, "_");
    const value = strip(m[3]);
    if (key === "title") return edit(`Rename “${n.title}”.`, `Renamed “${n.title}” to “${value}”.`, [{ op: "update_node", id: n.id, title: value }]);
    if (key === "summary" || key === "description") return edit("Replace the summary.", `Updated the summary of “${n.title}”.`, [{ op: "update_node", id: n.id, summary: value }]);
    return edit(`Set one property on “${n.title}” and lock it.`, `Set ${key} on “${n.title}” to “${value}”.`, [{ op: "update_node", id: n.id, properties: { [key]: value } }]);
  }
  if ((m = msg.match(/^(?:create|add)\s+(?:an?\s+)?([\w_]+)\s+(?:called\s+|named\s+)?(.+?)\s+(?:in|to)\s+(?:the\s+)?([\w-]+)(?:\s+domain)?$/i))) {
    const kind = m[1].toLowerCase();
    const d = m[3].toLowerCase();
    if (!KINDS.includes(kind)) return say(`Kinds I can create: ${KINDS.join(", ")}.`);
    if (!domainIds.includes(d)) return say(`There's no “${d}” domain. Domains: ${domainIds.join(", ")}.`);
    const title = strip(m[2]);
    const ops: Operation[] = [{ op: "create_node", id: `n-chat-${Date.now().toString(36)}`, domain_id: d, kind, title }];
    if (ctx[0]) ops.push({ op: "link_nodes", from_node_id: (ops[0] as { id: string }).id, to_node_id: ctx[0].id, relation: "RELATED_TO" });
    return edit(`Create one ${kind} in ${d}${ctx[0] ? ` and link it to “${ctx[0].title}”` : ""}.`, `Created ${kind} “${title}” in ${d}${ctx[0] ? `, linked to “${ctx[0].title}”` : ""}.`, ops);
  }
  if ((m = msg.match(/^(?:find|search(?: for)?|show(?: me)?|what(?:'s| is| are)?)\s+(.+)$/i))) {
    const hits = hub.search(strip(m[1]).replace(/^(about|my|the)\s+/i, ""), undefined, undefined, 6);
    if (!hits.length) return say(`Nothing in the graph matches “${strip(m[1])}”.`);
    return say(`Found ${hits.length}:\n${hits.map((h) => `- ${h.node.title} (${h.node.domain_id} ${h.node.kind})`).join("\n")}`, "Read-only search; nothing changed.");
  }
  return say(
    "In the demo I follow direct edit commands. Try:\n- rename Mod 6 Prac Report to Chem prac (Canvas copy)\n- merge Mod 6 Prac Report into Module 6 practical report\n- move Minecraft server backups to projects\n- link Kinematics and projectile notes to Practice exam: Advanced Mechanics\n- set status of Cold War source analysis to started\n- create note Ask Ms Okafor about drag in projects\nOn a live hub, Codex understands free-form requests.",
    "The message didn't match an edit command.",
  );
}

/** Streams a plan with realistic pacing. Cancel stops further events. */
export class DemoChatStreamer implements ChatStreamer {
  private cancelled = new Set<string>();
  constructor(
    private hub: DemoHub,
    private pace = 1,
  ) {}

  async start(streamId: string, input: ChatInput, onEvent: (e: ChatEvent) => void) {
    const wait = (ms: number) => new Promise((r) => setTimeout(r, ms * this.pace));
    const live = () => {
      if (this.cancelled.has(streamId)) throw new HubError("cancelled", "Cancelled");
      return true;
    };
    const request: ChatRequest = { message: input.message, node_ids: input.node_ids, domains: input.domains, ...(input.file ? { file: { name: input.file.name, content: input.file.content } } : {}) };
    const plan = planFor(this.hub, request);
    for (const p of plan.progress) {
      if (!live()) return;
      onEvent({ type: "progress", text: p });
      await wait(260);
    }
    for (const chunk of plan.summary.match(/\S+\s*/g) ?? []) {
      if (!live()) return;
      onEvent({ type: "summary_delta", text: chunk });
      await wait(28);
    }
    for (const chunk of plan.text.match(/\S+\s*|\n/g) ?? []) {
      if (!live()) return;
      onEvent({ type: "text_delta", text: chunk });
      await wait(34);
    }
    if (!live()) return;
    if (plan.operations) onEvent({ type: "proposal", operations: plan.operations });
    if (plan.file) onEvent({ type: "file_proposal", name: plan.file.name, content: plan.file.content });
    onEvent({ type: "done" });
  }

  async cancel(streamId: string) {
    this.cancelled.add(streamId);
  }
}
