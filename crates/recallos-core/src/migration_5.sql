-- The FTS row ID also identifies its derived sparse vector. Client vectors
-- remain in chunks_vec and never enter this index.
CREATE VIRTUAL TABLE local_search_v1 USING fts5(terms, tokenize = 'ascii');
INSERT INTO local_search_v1 (rowid, terms)
    SELECT rowid, local_terms_v1(substr(content,1,4096)) FROM chunks_fts;
