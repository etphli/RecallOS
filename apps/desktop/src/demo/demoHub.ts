import type {
  AccessEvent,
  Batch,
  Change,
  Clarification,
  ClarificationList,
  Client,
  ClientInput,
  ConnectorStatus,
  Domain,
  Edge,
  GraphNode,
  Operation,
  Proposal,
  SearchResult,
  Source,
} from "../api/types";
import { searchWords } from "../lib/search";
import { HubError, type HttpMethod, type Transport, type TransportResult } from "../api/transport";
import { buildSeed, addSynthetic, type Seed } from "./seed";

type Row = Record<string, unknown>;
type NodeSourceRow = { node_id: string; source_id: string };
type Deferral = { revision: string; until: number | null };

const CLARIFICATION_CONFIDENCE = 0.7;
const SNOOZE_MS = 24 * 60 * 60 * 1000;

const clone = <T>(v: T): T => (v === null || v === undefined ? v : JSON.parse(JSON.stringify(v)));
const same = (a: unknown, b: unknown) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null);
const fail = (code: string, message: string, status: number): never => {
  throw new HubError(code, message, status);
};

let idSeq = 0;
const newId = (prefix: string) => `${prefix}-${Date.now().toString(36)}-${(++idSeq).toString(36)}`;

function demoToken() {
  const bytes = crypto.getRandomValues(new Uint8Array(32));
  return `rcl_${Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("")}`;
}

/**
 * An in-memory hub that answers the documented /v1 routes with the same semantics
 * (atomic batches, preview tokens, revert conflicts, manual-edit locks). Used for
 * the first-launch demo and the browser preview so both modes share one code path.
 */
export class DemoHub implements Transport {
  readonly kind = "demo" as const;
  domains: Domain[];
  nodes = new Map<string, GraphNode>();
  edges = new Map<string, Edge>();
  sources = new Map<string, Source>();
  nodeSources = new Map<string, NodeSourceRow>();
  connectors: ConnectorStatus[];
  clients: Client[];
  proposals: Proposal[];
  events: AccessEvent[];
  batches = new Map<string, { changes: Change[]; reverted: boolean; client_id: string }>();
  previews = new Map<string, { ids: (string | undefined)[]; snapshot: [string, string, unknown][] }>();
  me: Client;
  latencyMs: number;
  private deferrals = new Map<string, Deferral>();
  private lastScripted = 0;
  private scriptIdx = 0;

  constructor(opts: { synthetic?: number; latencyMs?: number; seed?: Seed } = {}) {
    const seed = opts.seed ?? buildSeed();
    if (opts.synthetic) addSynthetic(seed, opts.synthetic);
    this.latencyMs = opts.latencyMs ?? 0;
    this.domains = seed.domains;
    for (const n of seed.nodes) this.nodes.set(n.id, n);
    for (const e of seed.edges) this.edges.set(e.id, e);
    for (const s of seed.sources) this.sources.set(s.id, s);
    for (const [node_id, source_id] of seed.nodeSources) this.nodeSources.set(`${node_id}|${source_id}`, { node_id, source_id });
    this.connectors = seed.connectors;
    this.clients = seed.clients;
    this.events = seed.events;
    this.me = this.clients[0];
    this.proposals = [];
    for (const p of seed.proposals) {
      const batch = this.runOps(p.operations, "preview");
      this.proposals.push({ ...p, changes: batch.changes });
    }
  }

  // ── Transport ────────────────────────────────────────────────────────────
  async request<T>(method: HttpMethod, path: string, body?: unknown): Promise<TransportResult<T>> {
    if (this.latencyMs) await new Promise((r) => setTimeout(r, this.latencyMs));
    const url = new URL(path, "http://demo.local");
    const parts = url.pathname.split("/").filter(Boolean).map(decodeURIComponent);
    let status = 200;
    let data: unknown;
    try {
      data = this.route(method, parts, url.searchParams, (body ?? undefined) as Row | undefined, (s) => (status = s));
    } catch (e) {
      if (e instanceof HubError) status = e.status ?? 500;
      this.log(method, url, status, []);
      throw e;
    }
    if (!(parts[1] === "access" && parts[2] === "audit")) this.log(method, url, status, this.returnedIds(data));
    return { data: clone(data) as T, offline: false };
  }

  private route(method: string, p: string[], q: URLSearchParams, body: Row | undefined, setStatus: (s: number) => void): unknown {
    if (p[0] === "health") return { status: "ok" };
    if (p[0] !== "v1") fail("not_found", "Unknown route", 404);
    const [, a, b, c, action] = p;
    const key = `${method} ${a}${b ? "/:" : ""}${c ? "/" + c : ""}`;
    switch (true) {
      case method === "GET" && a === "domains" && !b:
        return { domains: this.domains };
      case method === "POST" && a === "domains" && !b: {
        const d = body as unknown as Domain;
        if (!d?.id || !/^[a-z][a-z0-9_-]{1,31}$/.test(d.id)) fail("invalid_request", "Domain id must be lowercase letters, digits, - or _", 400);
        if (this.domains.some((x) => x.id === d.id)) fail("conflict", `Domain ${d.id} already exists`, 409);
        const dom = { id: d.id, display_name: d.display_name || d.id, color: d.color || "#9AA3C7", default_ai_readable: !!d.default_ai_readable };
        this.domains.push(dom);
        this.me.allowed_domains.push(dom.id);
        setStatus(201);
        return dom;
      }
      case method === "GET" && a === "graph":
        return this.graph(q);
      case method === "GET" && a === "search":
        return { results: this.search(q.get("q") ?? "", csv(q.get("domains")), csv(q.get("kinds")), num(q.get("limit"), 20, 100)) };
      case method === "POST" && a === "search":
        return { results: this.search(String(body?.query ?? ""), body?.domains as string[], body?.kinds as string[], num(body?.limit, 20, 100)) };
      case method === "GET" && a === "nodes" && !!b:
        return this.neighborhood(b, num(q.get("depth"), 1, 3));
      case method === "GET" && a === "profile": {
        const d = q.get("domain");
        return { nodes: this.visibleNodes().filter((n) => n.kind === "profile_digest" && (!d || n.domain_id === d)) };
      }
      case method === "GET" && a === "timeline":
        return { nodes: this.timeline(q) };
      case method === "POST" && a === "batches" && b === "preview":
        return this.runOps(this.ops(body), "preview");
      case method === "POST" && a === "batches" && !b:
        return this.applyOps(this.ops(body), body?.preview_token as string | undefined);
      case method === "POST" && a === "batches" && c === "revert":
        return this.revert(b);
      case method === "GET" && a === "clarifications" && !b:
        return this.listClarifications(csv(q.get("domains")), num(q.get("limit"), 20, 100));
      case method === "POST" && a === "clarifications" && !!b && p.length === 4 && (c === "defer" || c === "resolve"):
        return this.answerClarification(b, c, body);
      case method === "GET" && a === "proposals":
        return { proposals: this.proposals };
      case method === "POST" && a === "proposals" && c === "apply": {
        const prop = this.proposals.find((x) => x.id === b) ?? fail("not_found", "Proposal not found", 404);
        const res = this.runOps(prop!.operations, "apply");
        this.proposals = this.proposals.filter((x) => x.id !== b);
        return res;
      }
      case method === "POST" && a === "proposals" && c === "reject": {
        if (!this.proposals.some((x) => x.id === b)) fail("not_found", "Proposal not found", 404);
        this.proposals = this.proposals.filter((x) => x.id !== b);
        setStatus(204);
        return null;
      }
      case method === "GET" && a === "connectors":
        return { connectors: this.connectors };
      case method === "PUT" && a === "connectors" && !!b: {
        const input = body as unknown as ConnectorStatus;
        if (!this.domains.some((d) => d.id === input?.domain_id)) fail("invalid_request", "Unknown domain", 400);
        if (!["connected", "needs_reauth", "error"].includes(input.status)) fail("invalid_request", "Unknown status", 400);
        const next: ConnectorStatus = { connector: b, domain_id: input.domain_id, status: input.status, message: input.message ?? null, updated_at: new Date().toISOString() };
        this.connectors = [...this.connectors.filter((x) => x.connector !== b), next];
        return next;
      }
      case method === "GET" && a === "access" && b === "me":
        return this.me;
      case method === "GET" && a === "access" && b === "clients" && p.length === 3:
        return { clients: this.clients };
      case method === "POST" && a === "access" && b === "clients" && p.length === 3: {
        const input = this.clientInput(body);
        const client: Client = { id: newId("cl"), ...input, is_admin: false, last_seen_at: null };
        this.clients.push(client);
        setStatus(201);
        return { client, token: demoToken() };
      }
      case a === "access" && b === "clients" && !!c && action === "rotate" && p.length === 5: {
        if (method !== "POST") return fail("method_not_allowed", "Method not allowed", 405);
        if (!this.me.is_admin) return fail("forbidden", "Administrator access required", 403);
        const client = this.clients.find((x) => x.id === c && !x.is_admin
          && x.allowed_domains.every((domain) => this.me.allowed_domains.includes(domain)));
        if (!client) return fail("not_found", "Client not found", 404);
        return { client, token: demoToken() };
      }
      case method === "PUT" && a === "access" && b === "clients" && !!c: {
        const cl = this.clients.find((x) => x.id === c) ?? fail("not_found", "Client not found", 404);
        if (cl!.is_admin) fail("forbidden", "Administrators are managed locally on the hub", 403);
        Object.assign(cl!, this.clientInput(body));
        return cl;
      }
      case method === "DELETE" && a === "access" && b === "clients" && !!c: {
        const cl = this.clients.find((x) => x.id === c) ?? fail("not_found", "Client not found", 404);
        if (cl!.is_admin) fail("forbidden", "Administrators are managed locally on the hub", 403);
        this.clients = this.clients.filter((x) => x.id !== c);
        setStatus(204);
        return null;
      }
      case method === "GET" && a === "access" && b === "audit": {
        if (!this.me.is_admin) return fail("forbidden", "Administrator access required", 403);
        this.scriptedTraffic();
        return {
          events: this.events
            .filter((event) => event.domains_accessed.every((domain) => this.me.allowed_domains.includes(domain)))
            .slice(0, num(q.get("limit"), 100, 500)),
        };
      }
    }
    return fail("not_found", `No route for ${key}`, 404);
  }

  // ── Reads ────────────────────────────────────────────────────────────────
  visibleNodes() {
    return [...this.nodes.values()].filter((n) => !n.archived && this.me.allowed_domains.includes(n.domain_id));
  }

  graph(q: URLSearchParams) {
    const doms = csv(q.get("domains"));
    const kinds = csv(q.get("kinds"));
    this.checkDomains(doms);
    const limit = num(q.get("limit"), 5000, 10000);
    const nodes = this.visibleNodes()
      .filter((n) => (!doms || doms.includes(n.domain_id)) && (!kinds || kinds.includes(n.kind)))
      .slice(0, limit);
    const ids = new Set(nodes.map((n) => n.id));
    const edges = [...this.edges.values()].filter((e) => ids.has(e.from_node_id) && ids.has(e.to_node_id));
    return { nodes, edges };
  }

  search(query: string, domains?: string[], kinds?: string[], limit = 20): SearchResult[] {
    this.checkDomains(domains);
    if (new TextEncoder().encode(query).length > 4096) fail("invalid_request", "Query exceeds 4096 bytes", 400);
    const terms = searchWords(query).slice(0, 32);
    const scope = new Set(domains ?? this.me.allowed_domains);
    const pool = this.visibleNodes().filter((n) => scope.has(n.domain_id) && (!kinds?.length || kinds.includes(n.kind)));
    const sourcesByNode = new Map<string, Source[]>();
    for (const { node_id, source_id } of this.nodeSources.values()) {
      const source = this.sources.get(source_id);
      if (!source || !scope.has(source.domain_hint)) continue;
      const sources = sourcesByNode.get(node_id);
      if (sources) sources.push(source);
      else sourcesByNode.set(node_id, [source]);
    }
    const scoreText = (text: string) => searchWords(text).filter((word) => terms.some((term) => word.startsWith(term))).length;
    const scored = pool
      .map((node) => {
        const sources = sourcesByNode.get(node.id) ?? [];
        const titleScore = scoreText(node.title);
        let contentScore = scoreText(node.summary);
        for (const source of sources) {
          if (source.domain_hint === node.domain_id) contentScore = Math.max(contentScore, scoreText(source.raw_text));
        }
        return { node, score: titleScore + contentScore, sources };
      })
      .filter(({ score }) => !terms.length || score > 0)
      .sort((a, b) => terms.length
        ? b.score - a.score || a.node.id.localeCompare(b.node.id)
        : b.node.updated_at.localeCompare(a.node.updated_at) || b.node.id.localeCompare(a.node.id))
      .slice(0, limit);
    return scored.map(({ node, score, sources }) => ({
      node,
      score,
      sources: [...sources]
        .sort((a, b) => b.synced_at.localeCompare(a.synced_at) || a.id.localeCompare(b.id))
        .slice(0, 3)
        .map((source) => ({ ...source, raw_text: Array.from(source.raw_text).slice(0, 1024).join("") })),
    }));
  }

  sourcesOf(nodeId: string) {
    return [...this.nodeSources.values()]
      .filter((r) => r.node_id === nodeId)
      .map((r) => this.sources.get(r.source_id)!)
      .filter((s) => s && this.me.allowed_domains.includes(s.domain_hint));
  }

  neighborhood(id: string, depth: number) {
    const root = this.nodes.get(id);
    if (!root || !this.me.allowed_domains.includes(root.domain_id)) fail("not_found", "Node not found", 404);
    const seen = new Set([id]);
    let frontier = [id];
    const edgeSet = new Map<string, Edge>();
    for (let d = 0; d < depth && seen.size < 500; d++) {
      const next: string[] = [];
      for (const e of this.edges.values()) {
        const hit = frontier.includes(e.from_node_id) ? e.to_node_id : frontier.includes(e.to_node_id) ? e.from_node_id : null;
        if (!hit) continue;
        const other = this.nodes.get(hit);
        if (!other || other.archived || !this.me.allowed_domains.includes(other.domain_id)) continue;
        edgeSet.set(e.id, e);
        if (!seen.has(hit) && seen.size < 500) {
          seen.add(hit);
          next.push(hit);
        }
      }
      frontier = next;
    }
    const nodes = [...seen].map((x) => this.nodes.get(x)!);
    const edges = [...edgeSet.values()].filter((e) => seen.has(e.from_node_id) && seen.has(e.to_node_id));
    return { node: root, nodes, edges, sources: this.sourcesOf(id) };
  }

  timeline(q: URLSearchParams) {
    const d = q.get("domain");
    const from = q.get("from_iso") ? Date.parse(q.get("from_iso")!) : -Infinity;
    const to = q.get("to_iso") ? Date.parse(q.get("to_iso")!) : Infinity;
    const at = (n: GraphNode) => {
      const p = n.properties;
      return Date.parse(String(p.due_at ?? p.dueAt ?? p.dueDateLocal ?? p.start_at ?? p.date ?? n.updated_at));
    };
    return this.visibleNodes()
      .filter((n) => (!d || n.domain_id === d) && at(n) >= from && at(n) <= to)
      .sort((a, b) => at(a) - at(b))
      .slice(0, num(q.get("limit"), 50, 500));
  }

  private requireAutoWriter() {
    if (this.me.write_policy !== "auto_with_undo") fail("forbidden", "This client cannot apply changes", 403);
  }

  private clarification(node: GraphNode): Clarification | null {
    const deferral = this.deferrals.get(node.id);
    if (node.archived || node.user_locked || node.confidence >= CLARIFICATION_CONFIDENCE
      || (deferral && (deferral.until === null || deferral.until > Date.now()))) return null;
    return {
      node_id: node.id,
      title: node.title,
      domain_id: node.domain_id,
      revision: `${node.updated_at}/${deferral?.revision ?? ""}`,
    };
  }

  private listClarifications(requested: string[] | undefined, limit: number): ClarificationList {
    this.requireAutoWriter();
    this.checkDomains(requested);
    const grants = new Set(this.me.allowed_domains);
    const imported = new Set<string>();
    for (const { node_id, source_id } of this.nodeSources.values()) {
      const source = this.sources.get(source_id);
      if (source && grants.has(source.domain_hint)) imported.add(node_id);
    }
    const clarifications = this.visibleNodes()
      .filter((node) => imported.has(node.id) && (!requested || requested.includes(node.domain_id)))
      .sort((a, b) => b.updated_at.localeCompare(a.updated_at) || b.id.localeCompare(a.id))
      .flatMap((node) => this.clarification(node) ?? [])
      .slice(0, limit);
    return { clarifications, domains: clarifications.length ? this.domains.filter((domain) => grants.has(domain.id)) : [] };
  }

  private answerClarification(id: string, route: "defer" | "resolve", body: Row | undefined) {
    this.requireAutoWriter();
    const revision = body?.revision;
    const action = body?.action;
    const domain = body?.domain_id;
    if (typeof revision !== "string" || (route === "defer" && action !== "skip" && action !== "snooze")
      || (route === "resolve" && typeof domain !== "string")) {
      return fail("invalid_request", "Invalid clarification answer", 400);
    }
    const node = this.nodes.get(id);
    if (!node || !this.me.allowed_domains.includes(node.domain_id) || !this.sourcesOf(id).length) {
      return fail("not_found", "Clarification not found", 404);
    }
    if (this.clarification(node)?.revision !== revision) {
      return fail("conflict", "This clarification changed or is no longer pending", 409);
    }
    if (route === "defer") {
      const until = action === "snooze" ? Date.now() + SNOOZE_MS : null;
      this.deferrals.set(id, { revision: newId("defer"), until });
      return { node_id: id, snoozed_until: until === null ? null : new Date(until).toISOString() };
    }
    if (typeof domain !== "string" || !this.me.allowed_domains.includes(domain)) {
      return fail("forbidden", "Destination domain is outside the caller's grants", 403);
    }
    if (node.domain_id === domain) return this.runOps([{ op: "update_node", id }], "apply");
    for (const edge of this.edges.values()) {
      if (edge.from_node_id !== id && edge.to_node_id !== id) continue;
      const other = this.nodes.get(edge.from_node_id === id ? edge.to_node_id : edge.from_node_id);
      const source = edge.source_id && this.sources.get(edge.source_id);
      if (!other || !this.me.allowed_domains.includes(other.domain_id)
        || (source && !this.me.allowed_domains.includes(source.domain_hint))) {
        return fail("forbidden", "Cannot move this item with the current grants", 403);
      }
    }
    return this.runOps([{ op: "move_node_domain", id, domain_id: domain }], "apply");
  }

  // ── Writes ───────────────────────────────────────────────────────────────
  private ops(body: Row | undefined): Operation[] {
    const ops = body?.operations;
    if (!Array.isArray(ops) || ops.length < 1 || ops.length > 100) fail("invalid_request", "A batch needs 1 to 100 operations", 400);
    return ops as Operation[];
  }

  private applyOps(ops: Operation[], token?: string): Batch {
    if (this.me.write_policy === "none") fail("forbidden", "This client cannot write", 403);
    if (token) {
      const p = this.previews.get(token) ?? fail("conflict", "Preview expired. Preview the edit again.", 409);
      for (const [entity, id, before] of p!.snapshot) {
        if (!same(this.read(entity, id), before)) fail("conflict", "The graph changed since this preview. Preview the edit again.", 409);
      }
      ops = ops.map((op, i) => (p!.ids[i] && !("id" in op && op.id) && (op.op === "create_node" || op.op === "link_nodes") ? { ...op, id: p!.ids[i] } : op));
      this.previews.delete(token);
    }
    return this.runOps(ops, "apply");
  }

  /** Executes operations atomically. Preview rolls back and returns a token that pins IDs and state. */
  runOps(ops: Operation[], mode: "preview" | "apply"): Batch {
    const changes: Change[] = [];
    const ids: (string | undefined)[] = [];
    const now = new Date().toISOString();
    const record = (entity: Change["entity"], id: string, before: unknown, after: unknown) => {
      changes.push({ entity, id, before: clone(before) as Row | null, after: clone(after) as Row | null });
    };
    const putNode = (n: GraphNode) => {
      const before = this.nodes.get(n.id) ?? null;
      this.nodes.set(n.id, n);
      record("node", n.id, before, n);
    };
    const touchNode = (id: string, patch: Partial<GraphNode>) => {
      const cur = this.mustNode(id);
      putNode({ ...cur, ...patch, user_locked: true, updated_at: now });
    };
    try {
      for (const op of ops) {
        switch (op.op) {
          case "create_node": {
            this.mustDomain(op.domain_id);
            if (!op.title?.trim()) fail("invalid_request", "A node needs a title", 400);
            if (!op.kind?.trim()) fail("invalid_request", "A node needs a kind", 400);
            const id = op.id ?? newId("n");
            if (this.nodes.has(id)) fail("conflict", `Node ${id} already exists`, 409);
            ids.push(id);
            putNode({
              id,
              domain_id: op.domain_id,
              kind: op.kind,
              title: op.title.trim(),
              summary: op.summary ?? "",
              properties: op.properties ?? {},
              confidence: op.confidence ?? 1,
              user_locked: true,
              archived: false,
              created_at: now,
              updated_at: now,
            });
            break;
          }
          case "update_node": {
            const cur = this.mustNode(op.id);
            ids.push(undefined);
            const properties = op.properties ? { ...cur.properties, ...op.properties } : cur.properties;
            for (const [k, v] of Object.entries(op.properties ?? {})) if (v === null) delete properties[k];
            touchNode(op.id, {
              ...(op.title !== undefined && { title: op.title }),
              ...(op.summary !== undefined && { summary: op.summary }),
              ...(op.kind !== undefined && { kind: op.kind }),
              ...(op.confidence !== undefined && { confidence: op.confidence }),
              properties,
            });
            break;
          }
          case "move_node_domain": {
            this.mustNode(op.id);
            this.mustDomain(op.domain_id);
            ids.push(undefined);
            touchNode(op.id, { domain_id: op.domain_id });
            break;
          }
          case "merge_nodes": {
            const src = this.mustNode(op.source_id);
            const dst = this.mustNode(op.target_id);
            ids.push(undefined);
            if (src.id === dst.id) fail("invalid_request", "A node can't be merged into itself", 400);
            if (src.domain_id !== dst.domain_id) fail("invalid_request", `Merging needs both nodes in the same domain (${src.domain_id} vs ${dst.domain_id}). Move one first.`, 400);
            for (const e of [...this.edges.values()]) {
              if (e.from_node_id !== src.id && e.to_node_id !== src.id) continue;
              const from = e.from_node_id === src.id ? dst.id : e.from_node_id;
              const to = e.to_node_id === src.id ? dst.id : e.to_node_id;
              const dup = from === to || [...this.edges.values()].some((x) => x.id !== e.id && x.from_node_id === from && x.to_node_id === to && x.relation === e.relation);
              this.edges.delete(e.id);
              if (dup) record("edge", e.id, e, null);
              else {
                const moved = { ...e, from_node_id: from, to_node_id: to };
                this.edges.set(e.id, moved);
                record("edge", e.id, e, moved);
              }
            }
            for (const [k, r] of [...this.nodeSources]) {
              if (r.node_id !== src.id) continue;
              this.nodeSources.delete(k);
              record("node_source", k, r, null);
              const nk = `${dst.id}|${r.source_id}`;
              if (!this.nodeSources.has(nk)) {
                const row = { node_id: dst.id, source_id: r.source_id };
                this.nodeSources.set(nk, row);
                record("node_source", nk, null, row);
              }
            }
            touchNode(src.id, { archived: true });
            touchNode(dst.id, {});
            break;
          }
          case "link_nodes": {
            this.mustNode(op.from_node_id);
            this.mustNode(op.to_node_id);
            if (!op.relation?.trim()) fail("invalid_request", "A link needs a relation", 400);
            const id = op.id ?? newId("e");
            ids.push(id);
            const edge: Edge = { id, from_node_id: op.from_node_id, to_node_id: op.to_node_id, relation: op.relation.toUpperCase(), weight: op.weight ?? 1, user_locked: true, source_id: null, created_at: now };
            this.edges.set(id, edge);
            record("edge", id, null, edge);
            break;
          }
          case "unlink_nodes": {
            const e = this.edges.get(op.id) ?? fail("not_found", "Link not found", 404);
            ids.push(undefined);
            this.edges.delete(op.id);
            record("edge", op.id, e, null);
            break;
          }
          case "archive_node": {
            this.mustNode(op.id);
            ids.push(undefined);
            touchNode(op.id, { archived: true });
            break;
          }
          default:
            fail("invalid_request", `Unknown operation ${(op as { op: string }).op}`, 400);
        }
      }
    } catch (e) {
      this.rollback(changes);
      throw e;
    }
    const batch_id = newId("b");
    if (mode === "preview") {
      this.rollback(changes);
      const token = newId("pt");
      // Snapshot the pre-edit state of every touched row so apply can detect drift.
      const snapshot = changes.map((ch) => [ch.entity, ch.id, ch.before] as [string, string, unknown]);
      this.previews.set(token, { ids, snapshot: dedupeFirst(snapshot) });
      return { batch_id, changes: compact(changes), status: "preview", preview_token: token };
    }
    const out = compact(changes);
    this.batches.set(batch_id, { changes: out, reverted: false, client_id: this.me.id });
    return { batch_id, changes: out, status: "applied" };
  }

  revert(batchId: string): Batch {
    const b = this.batches.get(batchId) ?? fail("not_found", "Batch not found", 404);
    if (b!.reverted) fail("conflict", "This batch was already undone", 409);
    for (const ch of b!.changes) {
      if (!same(this.read(ch.entity, ch.id), ch.after)) fail("conflict", "Something in this batch changed after it was applied, so it can't be undone safely.", 409);
    }
    const inverse: Change[] = [];
    for (const ch of [...b!.changes].reverse()) {
      this.write(ch.entity, ch.id, ch.before);
      inverse.push({ entity: ch.entity, id: ch.id, before: ch.after, after: ch.before });
    }
    b!.reverted = true;
    const batch_id = newId("b");
    this.batches.set(batch_id, { changes: inverse, reverted: false, client_id: this.me.id });
    return { batch_id, changes: inverse, status: "applied" };
  }

  private rollback(changes: Change[]) {
    for (const ch of [...changes].reverse()) this.write(ch.entity, ch.id, ch.before);
  }

  private read(entity: string, id: string): unknown {
    if (entity === "node") return this.nodes.get(id) ?? null;
    if (entity === "edge") return this.edges.get(id) ?? null;
    return this.nodeSources.get(id) ?? null;
  }

  private write(entity: string, id: string, value: unknown) {
    const map = (entity === "node" ? this.nodes : entity === "edge" ? this.edges : this.nodeSources) as Map<string, unknown>;
    if (value === null || value === undefined) map.delete(id);
    else map.set(id, clone(value));
  }

  private mustNode(id: string) {
    const n = this.nodes.get(id);
    if (!n || !this.me.allowed_domains.includes(n.domain_id)) fail("not_found", `Node ${id} not found`, 404);
    return n!;
  }

  private mustDomain(id: string) {
    if (!this.domains.some((d) => d.id === id)) fail("invalid_request", `Unknown domain ${id}`, 400);
    if (!this.me.allowed_domains.includes(id)) fail("forbidden", `No grant for domain ${id}`, 403);
  }

  private checkDomains(doms?: string[]) {
    for (const d of doms ?? []) if (!this.me.allowed_domains.includes(d)) fail("forbidden", `No grant for domain ${d}`, 403);
  }

  private clientInput(body: Row | undefined): ClientInput {
    const name = String(body?.name ?? "").trim();
    if (!name) fail("invalid_request", "Give the client a name", 400);
    const allowed_domains = (body?.allowed_domains as string[]) ?? [];
    for (const d of allowed_domains) this.mustDomain(d);
    const write_policy = body?.write_policy as ClientInput["write_policy"];
    if (!["none", "propose_only", "auto_with_undo"].includes(write_policy)) fail("invalid_request", "Unknown write policy", 400);
    return { name, allowed_domains: [...new Set(allowed_domains)], write_policy };
  }

  // ── Access log ───────────────────────────────────────────────────────────
  private returnedIds(data: unknown): string[] {
    if (!data || typeof data !== "object") return [];
    const d = data as Row;
    if (Array.isArray(d.nodes)) return (d.nodes as GraphNode[]).slice(0, 50).map((n) => n.id);
    if (Array.isArray(d.results)) return (d.results as SearchResult[]).map((r) => r.node.id);
    if (Array.isArray(d.clarifications)) {
      return d.clarifications.flatMap((question: unknown) =>
        question && typeof question === "object" && "node_id" in question && typeof question.node_id === "string"
          ? [question.node_id] : [],
      );
    }
    if (typeof d.node_id === "string") return [d.node_id];
    if (Array.isArray(d.changes)) {
      return d.changes.flatMap((change: unknown) =>
        change && typeof change === "object" && "entity" in change && change.entity === "node"
          && "id" in change && typeof change.id === "string" ? [change.id] : [],
      );
    }
    if (d.node) return [(d.node as GraphNode).id];
    return [];
  }

  private log(method: string, url: URL, status: number, ids: string[]) {
    const clarification = url.pathname.startsWith("/v1/clarifications");
    const route = clarification
      ? url.pathname.replace(/^(\/v1\/clarifications\/)[^/]+/, "$1{id}")
      : url.pathname.replace(/\/(n|a|g|m|p|f|e|b|cl|prop|src|syn)-[^/]+/g, "/{id}");
    const domains = clarification ? [...this.me.allowed_domains]
      : url.searchParams.get("domains")?.split(",") ?? (url.pathname.startsWith("/v1/access") ? [] : [...new Set(ids.map((i) => this.nodes.get(i)?.domain_id).filter(Boolean) as string[])]);
    this.events.unshift({
      id: newId("ev"),
      client_id: this.me.id,
      tool_or_endpoint: `${method} ${route}`,
      query_summary: ids.length ? `${ids.length} node${ids.length === 1 ? "" : "s"}` : status >= 400 ? "rejected" : "",
      domains_accessed: domains,
      returned_node_ids: ids,
      timestamp: new Date().toISOString(),
      status,
    });
    if (this.events.length > 500) this.events.length = 500;
  }

  /** Simulates other AI clients so the live log moves in the demo. */
  private scriptedTraffic() {
    const now = Date.now();
    if (now - this.lastScripted < 5000) return;
    this.lastScripted = now;
    const script: [string, string, string, string[], string[], number][] = [
      ["cl-claude", "mcp:recall_search", "4 results", ["school"], ["a-phys", "n-kin", "f-data", "m-okafor"], 200],
      ["cl-breezer", "mcp:recall_profile", "school digest", ["school"], ["dg-school"], 200],
      ["cl-t3", "mcp:recall_entity", "node iss-iso, depth 1", ["projects"], ["iss-iso", "pr-recall"], 200],
      ["cl-study", "mcp:recall_search", "domains=personal", ["personal"], [], 403],
      ["cl-claude", "mcp:recall_timeline", "next 7 days", ["school"], ["a-engl", "a-chem", "a-phys"], 200],
      ["cl-windows", "POST /v1/ingest", "2 records", ["personal"], ["g-factorio", "g-mc"], 200],
    ];
    const [client_id, tool, summary, doms, ids, status] = script[this.scriptIdx++ % script.length];
    const cl = this.clients.find((c) => c.id === client_id);
    if (!cl) return;
    cl.last_seen_at = new Date().toISOString();
    this.events.unshift({ id: newId("ev"), client_id, tool_or_endpoint: tool, query_summary: summary, domains_accessed: doms, returned_node_ids: ids, timestamp: new Date().toISOString(), status });
  }
}

function csv(v: string | null | undefined) {
  return v ? v.split(",").map((s) => s.trim()).filter(Boolean) : undefined;
}
function num(v: unknown, dflt: number, max: number) {
  const n = Number(v);
  return Number.isFinite(n) && n > 0 ? Math.min(Math.floor(n), max) : dflt;
}
function dedupeFirst(rows: [string, string, unknown][]) {
  const seen = new Set<string>();
  return rows.filter(([e, id]) => (seen.has(`${e}|${id}`) ? false : (seen.add(`${e}|${id}`), true)));
}
/** Collapses repeated changes to one row into first-before / last-after. */
function compact(changes: Change[]): Change[] {
  const map = new Map<string, Change>();
  for (const ch of changes) {
    const k = `${ch.entity}|${ch.id}`;
    const prev = map.get(k);
    if (prev) prev.after = ch.after;
    else map.set(k, { ...ch });
  }
  return [...map.values()].filter((c) => !same(c.before, c.after));
}
