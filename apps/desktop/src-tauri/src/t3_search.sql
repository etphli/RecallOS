WITH matches AS (
    SELECT thread_id, 0 AS priority, NULL AS message_row FROM orchestration_v2_projection_threads
    WHERE (?3 IS NULL OR project_id=?3)
      AND (instr(lower(title), lower(?1)) > 0 OR ?1='') AND deleted_at IS NULL
    UNION ALL
    SELECT m.thread_id, 1, m.rowid FROM orchestration_v2_message_search f
    JOIN orchestration_v2_projection_messages m ON m.rowid = f.rowid
    WHERE orchestration_v2_message_search MATCH ?2
), threads AS (
    SELECT t.thread_id, t.title, coalesce(p.title, '') AS project, max(matches.message_row) AS latest_match
    FROM matches JOIN orchestration_v2_projection_threads t USING (thread_id)
    LEFT JOIN projection_projects p USING (project_id)
    WHERE t.deleted_at IS NULL AND p.deleted_at IS NULL AND (?3 IS NULL OR t.project_id=?3)
    GROUP BY t.thread_id
    ORDER BY min(priority), t.updated_at DESC, t.thread_id LIMIT 30
)
SELECT t.thread_id, t.title, t.project,
    coalesce(substr(coalesce(m.search_text,json_extract(m.payload_json,'$.text')),max(1,instr(lower(coalesce(m.search_text,json_extract(m.payload_json,'$.text'))),lower(?1))-100),1000),'')
FROM threads t LEFT JOIN orchestration_v2_projection_messages m ON m.rowid=t.latest_match
