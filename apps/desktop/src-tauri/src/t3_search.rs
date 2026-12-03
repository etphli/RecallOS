use crate::transport::{Error, Result};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use std::path::PathBuf;
use tauri::Manager;

#[derive(Serialize)]
pub(crate) struct ThreadHit {
    id: String,
    title: String,
    project: String,
    excerpt: String,
}

#[derive(Serialize)]
pub(crate) struct ProjectHit {
    id: String,
    title: String,
}

fn directory(app: &tauri::AppHandle) -> Result<PathBuf> {
    app.path()
        .home_dir()
        .map(|p| p.join(".t3/userdata"))
        .map_err(|_| Error::new("t3_home", "Could not locate T3 Code on this device."))
}

fn open_history(path: PathBuf) -> Result<Connection> {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|_| {
        Error::new(
            "t3_missing",
            "Open T3 Code on this device to make its history available.",
        )
    })
}

#[tauri::command]
pub(crate) async fn list_t3_projects(
    app: tauri::AppHandle,
    query: String,
) -> Result<Vec<ProjectHit>> {
    let path = directory(&app)?.join("statev2.sqlite");
    tauri::async_runtime::spawn_blocking(move || {
        let db = open_history(path)?;
        read_projects(&db, query.trim())
            .map_err(|_| Error::new("t3_schema", "Could not read the local T3 Code projects."))
    })
    .await
    .map_err(|_| Error::new("t3_search", "T3 Code search was interrupted."))?
}

fn read_projects(db: &Connection, query: &str) -> rusqlite::Result<Vec<ProjectHit>> {
    if query.len() > 1024 {
        return Ok(Vec::new());
    }
    let mut select = db.prepare(
        "SELECT project_id,title FROM projection_projects
         WHERE deleted_at IS NULL AND (?1 = '' OR instr(lower(title), lower(?1)) > 0)
         ORDER BY updated_at DESC,project_id LIMIT 30",
    )?;
    let rows = select.query_map([query], |row| {
        Ok(ProjectHit {
            id: row.get(0)?,
            title: row.get(1)?,
        })
    })?;
    rows.collect()
}

#[tauri::command]
pub(crate) async fn search_t3_threads(
    app: tauri::AppHandle,
    query: String,
    project_id: Option<String>,
) -> Result<Vec<ThreadHit>> {
    let path = directory(&app)?.join("statev2.sqlite");
    tauri::async_runtime::spawn_blocking(move || {
        let q = query.trim();
        if ((q.is_empty() && project_id.is_none()) || (!q.is_empty() && q.chars().count() < 3))
            || q.len() > 1024
        {
            return Ok(Vec::new());
        }
        let db = open_history(path)?;
        let run = || -> rusqlite::Result<Vec<ThreadHit>> {
            let mut stmt = db.prepare(include_str!("t3_search.sql"))?;
            let phrase = format!("\"{}\"", q.replace('"', "\"\""));
            let rows = stmt.query_map(rusqlite::params![q, phrase, project_id], |r| {
                Ok(ThreadHit {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    project: r.get(2)?,
                    excerpt: r.get(3)?,
                })
            })?;
            rows.collect()
        };
        run().map_err(|_| Error::new("t3_schema", "Could not read the local T3 Code history."))
    })
    .await
    .map_err(|_| Error::new("t3_search", "T3 Code search was interrupted."))?
}
