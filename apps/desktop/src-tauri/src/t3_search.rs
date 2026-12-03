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

fn directory(app: &tauri::AppHandle) -> Result<PathBuf> {
    app.path()
        .home_dir()
        .map(|p| p.join(".t3/userdata"))
        .map_err(|_| Error::new("t3_home", "Could not locate T3 Code on this device."))
}

#[tauri::command]
pub(crate) async fn search_t3_threads(
    app: tauri::AppHandle,
    query: String,
) -> Result<Vec<ThreadHit>> {
    let path = directory(&app)?.join("statev2.sqlite");
    tauri::async_runtime::spawn_blocking(move || {
        let q = query.trim();
        if q.chars().count() < 3 || q.len() > 1024 {
            return Ok(Vec::new());
        }
        let db =
            Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|_| {
                Error::new(
                    "t3_missing",
                    "Open T3 Code on this device to make its history available.",
                )
            })?;
        let run = || -> rusqlite::Result<Vec<ThreadHit>> {
            let mut stmt = db.prepare(include_str!("t3_search.sql"))?;
            let phrase = format!("\"{}\"", q.replace('"', "\"\""));
            let rows = stmt.query_map([q, &phrase], |r| {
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
