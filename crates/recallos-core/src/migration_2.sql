CREATE TABLE fts_rows (
    rowid INTEGER PRIMARY KEY,
    node_id TEXT NOT NULL,
    source_id TEXT
);
CREATE INDEX fts_rows_node ON fts_rows(node_id);
INSERT INTO fts_rows SELECT rowid, node_id, source_id FROM chunks_fts;
