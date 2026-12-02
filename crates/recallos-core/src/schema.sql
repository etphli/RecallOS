CREATE TABLE domains (
    id TEXT PRIMARY KEY,
    display_name TEXT NOT NULL,
    color TEXT NOT NULL,
    default_ai_readable INTEGER NOT NULL DEFAULT 1
);
INSERT INTO domains VALUES
    ('school', 'School', '#67a3ff', 1),
    ('personal', 'Personal', '#f4aa70', 1),
    ('projects', 'Projects', '#5bd9a6', 1);

CREATE TABLE nodes (
    id TEXT PRIMARY KEY,
    domain_id TEXT NOT NULL REFERENCES domains(id),
    kind TEXT NOT NULL,
    title TEXT NOT NULL,
    summary TEXT NOT NULL DEFAULT '',
    properties_json TEXT NOT NULL DEFAULT '{}',
    confidence REAL NOT NULL DEFAULT 1.0,
    user_locked INTEGER NOT NULL DEFAULT 0,
    archived INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX nodes_domain_recency ON nodes(domain_id, archived, updated_at DESC, id);
CREATE INDEX nodes_domain_kind ON nodes(domain_id, kind);

CREATE TABLE sources (
    id TEXT PRIMARY KEY,
    connector TEXT NOT NULL,
    external_id TEXT NOT NULL,
    device_id TEXT CHECK (device_id <> ''),
    domain_hint TEXT NOT NULL REFERENCES domains(id),
    content_hash TEXT NOT NULL,
    raw_uri TEXT,
    raw_text TEXT NOT NULL,
    metadata_json TEXT NOT NULL DEFAULT '{}',
    synced_at TEXT NOT NULL
);
CREATE UNIQUE INDEX source_identity ON sources(connector, external_id, coalesce(device_id, ''));

CREATE TABLE edges (
    id TEXT PRIMARY KEY,
    from_node_id TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    to_node_id TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    relation TEXT NOT NULL,
    weight REAL NOT NULL DEFAULT 1.0,
    user_locked INTEGER NOT NULL DEFAULT 0,
    source_id TEXT REFERENCES sources(id) ON DELETE SET NULL,
    created_at TEXT NOT NULL,
    UNIQUE(from_node_id, to_node_id, relation),
    CHECK (from_node_id <> to_node_id)
);
CREATE INDEX edges_to ON edges(to_node_id);
CREATE INDEX edges_source ON edges(source_id);

CREATE TABLE node_sources (
    node_id TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    source_id TEXT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    PRIMARY KEY(node_id, source_id)
);
CREATE INDEX node_sources_source ON node_sources(source_id, node_id);

CREATE VIRTUAL TABLE chunks_fts USING fts5(
    node_id UNINDEXED, source_id UNINDEXED, domain_id UNINDEXED, content,
    tokenize = 'unicode61'
);
CREATE TABLE chunks_vec (
    source_id TEXT PRIMARY KEY REFERENCES sources(id) ON DELETE CASCADE,
    domain_id TEXT NOT NULL REFERENCES domains(id),
    embedding_json TEXT NOT NULL
);
CREATE INDEX chunks_vec_domain ON chunks_vec(domain_id);

CREATE TABLE audit_batches (
    id TEXT PRIMARY KEY,
    client_id TEXT NOT NULL,
    actor TEXT NOT NULL,
    domains_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    reverts_batch_id TEXT UNIQUE REFERENCES audit_batches(id)
);
CREATE TABLE audit_log (
    id TEXT PRIMARY KEY,
    batch_id TEXT NOT NULL REFERENCES audit_batches(id),
    sequence INTEGER NOT NULL,
    actor TEXT NOT NULL,
    op TEXT NOT NULL,
    entity TEXT NOT NULL,
    target_id TEXT NOT NULL,
    before_json TEXT,
    after_json TEXT,
    created_at TEXT NOT NULL,
    UNIQUE(batch_id, sequence)
);
CREATE TRIGGER audit_log_no_update BEFORE UPDATE ON audit_log BEGIN
    SELECT RAISE(ABORT, 'audit_log is append only');
END;
CREATE TRIGGER audit_log_no_delete BEFORE DELETE ON audit_log BEGIN
    SELECT RAISE(ABORT, 'audit_log is append only');
END;
CREATE TRIGGER audit_batches_no_update BEFORE UPDATE ON audit_batches BEGIN
    SELECT RAISE(ABORT, 'audit_batches is append only');
END;
CREATE TRIGGER audit_batches_no_delete BEFORE DELETE ON audit_batches BEGIN
    SELECT RAISE(ABORT, 'audit_batches is append only');
END;

CREATE TABLE api_clients (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    token_hash TEXT UNIQUE NOT NULL,
    allowed_domains_json TEXT NOT NULL,
    write_policy TEXT NOT NULL CHECK (write_policy IN ('none', 'propose_only', 'auto_with_undo')),
    is_admin INTEGER NOT NULL DEFAULT 0,
    last_seen_at TEXT
);
CREATE TABLE ai_access_log (
    id TEXT PRIMARY KEY,
    client_id TEXT NOT NULL,
    tool_or_endpoint TEXT NOT NULL,
    query_summary TEXT NOT NULL,
    domains_json TEXT NOT NULL,
    returned_nodes_json TEXT NOT NULL DEFAULT '[]',
    timestamp TEXT NOT NULL,
    status INTEGER NOT NULL
);
CREATE INDEX ai_access_recent ON ai_access_log(timestamp DESC, id DESC);

CREATE TABLE edit_previews (
    id TEXT PRIMARY KEY,
    client_id TEXT NOT NULL,
    input_json TEXT NOT NULL,
    prepared_json TEXT NOT NULL,
    changes_json TEXT NOT NULL,
    operation_time TEXT NOT NULL,
    expires_at INTEGER NOT NULL
);
CREATE TABLE proposals (
    id TEXT PRIMARY KEY,
    client_id TEXT NOT NULL,
    prepared_json TEXT NOT NULL,
    changes_json TEXT NOT NULL,
    operation_time TEXT NOT NULL,
    domains_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending'
);
CREATE INDEX pending_proposals ON proposals(status, created_at DESC);

CREATE TABLE connector_configs (
    connector TEXT NOT NULL,
    domain_id TEXT NOT NULL REFERENCES domains(id),
    status TEXT NOT NULL,
    message TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY(connector, domain_id)
);

CREATE TABLE codex_sources (
    source_id TEXT PRIMARY KEY REFERENCES sources(id) ON DELETE CASCADE,
    synced_at TEXT NOT NULL
);
CREATE TABLE codex_profiles (
    domain_id TEXT PRIMARY KEY REFERENCES domains(id),
    context_hash TEXT NOT NULL
);
