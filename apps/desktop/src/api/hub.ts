import type {
  AccessEvent,
  Batch,
  Clarification,
  ClarificationDeferral,
  ClarificationList,
  Client,
  ClientInput,
  ConnectorOverview,
  ConnectorWorker,
  ManagedConnector,
  Domain,
  Edge,
  GraphNode,
  HubAiStatus,
  Neighborhood,
  Operation,
  Proposal,
  SearchResult,
} from "./types";
import type { HttpMethod, Transport } from "./transport";

const qs = (params: Record<string, string | number | undefined | null>) => {
  const parts = Object.entries(params)
    .filter(([, v]) => v !== undefined && v !== null && v !== "")
    .map(([k, v]) => `${encodeURIComponent(k)}=${encodeURIComponent(String(v))}`);
  return parts.length ? `?${parts.join("&")}` : "";
};

const seg = encodeURIComponent;

/** Typed client for the documented hub routes (docs/api.md). */
export class HubClient {
  /** True when the last response came from the desktop's offline cache. */
  offline = false;
  onOfflineChange?: (offline: boolean) => void;

  constructor(public transport: Transport) {}

  async call<T>(method: HttpMethod, path: string, body?: unknown): Promise<T> {
    const res = await this.transport.request<T>(method, path, body);
    if (res.offline !== this.offline) {
      this.offline = res.offline;
      this.onOfflineChange?.(res.offline);
    }
    return res.data;
  }

  me() {
    return this.call<Client>("GET", "/v1/access/me");
  }
  aiStatus() {
    return this.call<HubAiStatus>("GET", "/v1/ai/status");
  }
  async domains() {
    return (await this.call<{ domains: Domain[] }>("GET", "/v1/domains")).domains;
  }
  createDomain(domain: Domain) {
    return this.call<Domain>("POST", "/v1/domains", domain);
  }
  graph(opts: { domains?: string[]; kinds?: string[]; limit?: number } = {}) {
    return this.call<{ nodes: GraphNode[]; edges: Edge[] }>(
      "GET",
      `/v1/graph${qs({ domains: opts.domains?.join(","), kinds: opts.kinds?.join(","), limit: opts.limit })}`,
    );
  }
  async search(q: string, opts: { domains?: string[]; kinds?: string[]; limit?: number } = {}) {
    // An omitted `domains` parameter uses every grant. An empty scope must stay empty.
    if (opts.domains?.length === 0) return [];
    const res = await this.call<{ results: SearchResult[] }>(
      "GET",
      `/v1/search${qs({ q, domains: opts.domains?.join(","), kinds: opts.kinds?.join(","), limit: opts.limit })}`,
    );
    return res.results;
  }
  node(id: string, depth = 1) {
    return this.call<Neighborhood>("GET", `/v1/nodes/${seg(id)}${qs({ depth })}`);
  }
  async timeline(opts: { domain?: string; from_iso?: string; to_iso?: string; limit?: number } = {}) {
    return (await this.call<{ nodes: GraphNode[] }>("GET", `/v1/timeline${qs(opts)}`)).nodes;
  }
  preview(operations: Operation[]) {
    return this.call<Batch>("POST", "/v1/batches/preview", { operations });
  }
  apply(operations: Operation[], preview_token?: string) {
    return this.call<Batch>("POST", "/v1/batches", preview_token ? { operations, preview_token } : { operations });
  }
  revert(batchId: string) {
    return this.call<Batch>("POST", `/v1/batches/${seg(batchId)}/revert`);
  }
  clarifications(opts: { limit?: number; domains?: string[] } = {}) {
    return this.call<ClarificationList>("GET", `/v1/clarifications${qs({
      limit: opts.limit,
      domains: opts.domains?.join(","),
    })}`);
  }
  deferClarification(question: Clarification, action: ClarificationDeferral) {
    return this.call<{ node_id: string; snoozed_until: string | null }>(
      "POST",
      `/v1/clarifications/${seg(question.node_id)}/defer`,
      { revision: question.revision, action },
    );
  }
  resolveClarification(question: Clarification, domain_id: string) {
    return this.call<Batch>("POST", `/v1/clarifications/${seg(question.node_id)}/resolve`, {
      revision: question.revision,
      domain_id,
    });
  }
  async proposals() {
    return (await this.call<{ proposals: Proposal[] }>("GET", "/v1/proposals")).proposals;
  }
  applyProposal(id: string) {
    return this.call<Batch>("POST", `/v1/proposals/${seg(id)}/apply`);
  }
  rejectProposal(id: string) {
    return this.call<void>("POST", `/v1/proposals/${seg(id)}/reject`);
  }
  async connectors() {
    return (await this.connectorOverview()).connectors;
  }
  async connectorOverview(): Promise<ConnectorOverview> {
    const result = await this.call<ConnectorOverview>("GET", "/v1/connectors");
    return { ...result, workers: result.workers ?? [] };
  }
  connectProvider(id: string, input: { client_id: string; domain_id: string; credential: string; base_url?: string; reconnect?: boolean }) {
    return this.call<ManagedConnector>("PUT", `/v1/connectors/${seg(id)}/connection`, input);
  }
  setConnectorDomain(worker: ConnectorWorker, domainId: string) {
    return this.call<ConnectorWorker>("PUT", `/v1/connectors/${seg(worker.connector)}/settings`, {
      device: worker.device,
      domain_id: domainId,
    });
  }
  requestConnectorSync(worker: ConnectorWorker) {
    return this.call<ConnectorWorker>("POST", `/v1/connectors/${seg(worker.connector)}/sync`, {
      device: worker.device,
    });
  }
  async clients() {
    return (await this.call<{ clients: Client[] }>("GET", "/v1/access/clients")).clients;
  }
  createClient(input: ClientInput) {
    return this.call<{ client: Client; token: string }>("POST", "/v1/access/clients", input);
  }
  updateClient(id: string, input: ClientInput) {
    return this.call<Client>("PUT", `/v1/access/clients/${seg(id)}`, input);
  }
  rotateClient(id: string) {
    return this.call<{ client: Client; token: string }>("POST", `/v1/access/clients/${seg(id)}/rotate`);
  }
  deleteClient(id: string) {
    return this.call<void>("DELETE", `/v1/access/clients/${seg(id)}`);
  }
  async audit(limit = 100) {
    return (await this.call<{ events: AccessEvent[] }>("GET", `/v1/access/audit${qs({ limit })}`)).events;
  }
}
