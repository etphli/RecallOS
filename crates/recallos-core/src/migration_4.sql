CREATE TABLE connector_workers (
    connector TEXT NOT NULL,
    device TEXT NOT NULL,
    client_id TEXT NOT NULL REFERENCES api_clients(id) ON DELETE CASCADE,
    state_json TEXT NOT NULL,
    PRIMARY KEY (connector, device)
);
