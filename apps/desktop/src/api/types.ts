// Wire types mirror docs/api.md exactly (snake_case, RFC 3339 timestamps).

export type Domain = { id: string; display_name: string; color: string; default_ai_readable: boolean };

export type Clarification = {
  node_id: string;
  title: string;
  domain_id: string;
  revision: string;
};

export type ClarificationList = { clarifications: Clarification[]; domains: Domain[] };
export type ClarificationDeferral = "skip" | "snooze";

export type GraphNode = {
  id: string;
  domain_id: string;
  kind: string;
  title: string;
  summary: string;
  properties: Record<string, unknown>;
  confidence: number;
  user_locked: boolean;
  archived: boolean;
  created_at: string;
  updated_at: string;
};

export type Edge = {
  id: string;
  from_node_id: string;
  to_node_id: string;
  relation: string;
  weight: number;
  user_locked: boolean;
  source_id: string | null;
  created_at: string;
};

export type Source = {
  id: string;
  connector: string;
  external_id: string;
  device_id: string | null;
  domain_hint: string;
  content_hash: string;
  raw_uri: string | null;
  raw_text: string;
  metadata: Record<string, unknown>;
  synced_at: string;
};

export type SearchResult = { node: GraphNode; score: number; sources: Source[] };

export type Neighborhood = { node: GraphNode; nodes: GraphNode[]; edges: Edge[]; sources: Source[] };

export type Operation =
  | {
      op: "create_node";
      id?: string;
      domain_id: string;
      kind: string;
      title: string;
      summary?: string;
      properties?: Record<string, unknown>;
      confidence?: number;
    }
  | {
      op: "update_node";
      id: string;
      kind?: string;
      title?: string;
      summary?: string;
      properties?: Record<string, unknown>;
      confidence?: number;
    }
  | { op: "move_node_domain"; id: string; domain_id: string }
  | { op: "merge_nodes"; source_id: string; target_id: string }
  | { op: "link_nodes"; id?: string; from_node_id: string; to_node_id: string; relation: string; weight?: number }
  | { op: "unlink_nodes"; id: string }
  | { op: "archive_node"; id: string };

export type Change = {
  entity: "node" | "edge" | "node_source";
  id: string;
  before: Record<string, unknown> | null;
  after: Record<string, unknown> | null;
};

export type BatchStatus = "preview" | "applied" | "proposed";

export type Batch = {
  batch_id: string;
  changes: Change[];
  status: BatchStatus;
  preview_token?: string;
  proposal_id?: string;
};

export type Proposal = {
  id: string;
  client_id: string;
  operations: Operation[];
  changes: Change[];
  created_at: string;
};

export type ConnectorState = "connected" | "needs_reauth" | "error";

export type ConnectorStatus = {
  connector: string;
  domain_id: string;
  status: ConnectorState;
  updated_at: string;
  message: string | null;
};

export type ConnectorWorker = {
  connector: string;
  device: string;
  domain_id: string;
  available_domains: string[];
  continuous: boolean;
  online: boolean;
  worker_authorized: boolean;
  activity: "idle" | "queued" | "running" | "expired";
  last_run: { finished_at: string; status: ConnectorState; message: string | null } | null;
};

export type ManagedConnector = Pick<ConnectorWorker, "connector" | "device" | "domain_id"> & {
  base_url?: string;
  needs_reconnect?: boolean;
  browser_signin?: boolean;
};
export type ConnectorOverview = {
  connectors: ConnectorStatus[];
  workers: ConnectorWorker[];
  quick_setup?: boolean;
  managed?: ManagedConnector[];
};

export type WritePolicy = "none" | "propose_only" | "auto_with_undo";

export type Client = {
  id: string;
  name: string;
  allowed_domains: string[];
  write_policy: WritePolicy;
  is_admin: boolean;
  last_seen_at: string | null;
};

export type ClientInput = { name: string; allowed_domains: string[]; write_policy: WritePolicy };

export type AccessEvent = {
  id: string;
  client_id: string;
  tool_or_endpoint: string;
  query_summary: string;
  domains_accessed: string[];
  returned_node_ids: string[];
  timestamp: string;
  status: number;
};

export type ApiErrorBody = { error: { code: string; message: string } };
export type AiModelStatus =
  | { state: "available"; model: string }
  | { state: "disabled" | "unavailable" };

export type HubAiStatus = { chat: AiModelStatus; background: AiModelStatus };
