//! Channel-local owner display state, separate from execution stores and their locks.
use crate::{failure, local, Service};
use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use serde_json::{json, Value};
use std::{fs::OpenOptions, io, os::unix::fs::OpenOptionsExt, path::Path, time::Duration};
use workspace_protocol::sidebar::{self, Mark, Request, Snapshot, LIMIT};

impl Service {
    pub(crate) async fn sidebar(&self, method: &str, params: Value) -> io::Result<Value> {
        let request = sidebar::parse(method, params).map_err(failure)?;
        let project = request.project().to_owned();
        if !self
            .state
            .lock()
            .await
            .projects
            .iter()
            .any(|p| p.project_id == project)
        {
            return Err(failure("project_not_found"));
        }
        let state = self.config.state_dir.clone();
        let (snapshot, changed) = tokio::task::spawn_blocking(move || operate(&state, request))
            .await
            .map_err(|_| failure("sidebar_storage_unavailable"))??;
        if changed {
            let _ = self
                .events
                .send(json!({"type":"sidebar_seen","projectId":project}));
        }
        Ok(json!(snapshot))
    }
}

fn operate(state: &Path, request: Request) -> io::Result<(Snapshot, bool)> {
    let dir = local::private_directory(&state.join("sidebar"))?;
    let path = dir.join("seen.sqlite3");
    match OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)
    {
        Ok(_) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e),
    }
    local::owned_file(&path)?;
    let mut db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(storage)?;
    db.busy_timeout(Duration::from_secs(2)).map_err(storage)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS seen_project (project TEXT PRIMARY KEY NOT NULL);
         CREATE TABLE IF NOT EXISTS seen_mark (
             seq INTEGER PRIMARY KEY,
             project TEXT NOT NULL, row TEXT NOT NULL, code TEXT NOT NULL,
             UNIQUE(project,row,code)
         );
         CREATE INDEX IF NOT EXISTS seen_mark_recent ON seen_mark(project,seq DESC);",
    )
    .map_err(storage)?;
    let project = request.project();
    let behavior = match request {
        Request::Read(_) => TransactionBehavior::Deferred,
        Request::Mark(_) => TransactionBehavior::Immediate,
    };
    let tx = db.transaction_with_behavior(behavior).map_err(storage)?;
    let mut changed = false;
    let mut inserted = false;
    if let Request::Mark(p) = &request {
        let baseline = if let Some(baseline) = &p.baseline {
            let first = tx
                .execute("INSERT OR IGNORE INTO seen_project VALUES (?)", [project])
                .map_err(storage)?
                != 0;
            changed |= first;
            if first {
                baseline.as_slice()
            } else {
                &[]
            }
        } else {
            &[]
        };
        let mut insert = tx
            .prepare("INSERT OR IGNORE INTO seen_mark(project,row,code) VALUES (?,?,?)")
            .map_err(storage)?;
        for mark in baseline.iter().chain(&p.marks) {
            inserted |= insert
                .execute((project, &mark.row, &mark.code))
                .map_err(storage)?
                != 0;
        }
    }
    if inserted {
        // Preserve the latest distinct acknowledgements. Only a new mark can move this bound;
        // replaying an old migration or retry never makes an existing mark more recent.
        tx.execute(
            "DELETE FROM seen_mark WHERE project=?1 AND seq < (
               SELECT seq FROM seen_mark WHERE project=?1 ORDER BY seq DESC LIMIT 1 OFFSET ?2
             )",
            (project, (LIMIT - 1) as i64),
        )
        .map_err(storage)?;
    }
    let initialized = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM seen_project WHERE project=?)",
            [project],
            |r| r.get(0),
        )
        .map_err(storage)?;
    let marks = {
        let mut query = tx
            .prepare("SELECT row,code FROM seen_mark WHERE project=? ORDER BY seq")
            .map_err(storage)?;
        let rows = query
            .query_map([project], |row| {
                Ok(Mark {
                    row: row.get(0)?,
                    code: row.get(1)?,
                })
            })
            .map_err(storage)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?
    };
    tx.commit().map_err(storage)?;
    Ok((Snapshot { initialized, marks }, changed || inserted))
}

fn storage(_: rusqlite::Error) -> io::Error {
    failure("sidebar_storage_unavailable")
}
