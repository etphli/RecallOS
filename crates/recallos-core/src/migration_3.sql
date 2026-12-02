CREATE TABLE clarification_deferrals (
    node_id TEXT PRIMARY KEY REFERENCES nodes(id) ON DELETE CASCADE,
    revision TEXT NOT NULL,
    snoozed_until TEXT
);
