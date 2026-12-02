//! Runtime-owned handoff of a stopped Pull in the registered project folder.
//! Git state is evidence, never authority to launch a model on its own.
use super::{
    context,
    files::revision,
    git::{repo_lock, Git},
    integration::conflicts,
    native::*,
    settings, task_merge,
};
use cortex_core::{CoreError, CoreResult, Store};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn key(project: &str, root: &Path) -> String {
    revision(json!([project, root]).to_string().as_bytes())
}

fn path(state: &Path, project: &str, root: &Path) -> PathBuf {
    state.join("pull-resolutions").join(format!("{}.json", key(project, root)))
}

/// Code shares the checkout claim, not the repository lock held by Fetch or Push.
pub(super) fn writer_lock(state: &Path, project: &str, root: &Path) -> Result<settings::Lock> {
    settings::Lock::new(state, &format!("pull-{}.lock", key(project, root)))
}

pub(crate) fn read(state: &Path, project: &str, root: &Path) -> Result<Value> {
    settings::read_json(&path(state, project, root), Value::Null)
}

pub(crate) fn lock(state: &Path, root: &Path) -> Result<settings::Lock> {
    settings::Lock::long(
        state,
        &repo_lock(root),
        "git_in_progress",
        "Another Git operation is using this repository.",
    )
}

pub(crate) fn save(state: &Path, project: &str, root: &Path, value: &Value) -> Result<()> {
    settings::write_json(&path(state, project, root), value)
}

pub(crate) fn active(record: &Value) -> bool {
    matches!(record["state"].as_str(), Some("starting" | "resolving"))
}

pub(crate) fn busy() -> Refused {
    refuse("pull_resolution_active", "Conflict resolution is running. Stop the resolving task and wait for it to stop before changing Git.")
}

pub(crate) fn stale() -> Refused {
    refuse(
        "stale_pull_conflict",
        "This pull no longer matches the stopped merge. Refresh Git before resolving it.",
    )
}

async fn other_index(path: &Path, manifest: &Value, git: &mut Git) -> Result<String> {
    let names = manifest["paths"].as_array().ok_or_else(stale)?;
    let names: std::collections::BTreeSet<&[u8]> = names
        .iter()
        .filter_map(|v| v.as_str().map(str::as_bytes))
        .collect();
    let raw = git.bytes(path, &["ls-files", "--stage", "-z"]).await?;
    let mut retained = Vec::new();
    for entry in raw.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        let start = entry.iter().position(|b| *b == b'\t').ok_or_else(stale)? + 1;
        if !names.contains(&entry[start..]) {
            retained.extend(entry);
            retained.push(0);
        }
    }
    Ok(revision(&retained))
}

pub(super) async fn remember(
    state: &Path,
    project: &str,
    root: &Path,
    request: &Value,
    source: &str,
    git: &mut Git,
) -> Result<()> {
    let target = git
        .out(root, &["rev-parse", "--verify", "MERGE_HEAD"])
        .await?;
    let branch = git.out(root, &["branch", "--show-current"]).await?;
    let id = settings::unique();
    let mut merge = json!({
        "kind":"update","pull":true,"conflictId":id,"into":branch.trim(),"source":branch.trim(),
        "sourceRevision":source,"targetRevision":target.trim(),"gitState":"stopped",
        "files":[],"clean":[],"failure":"Manage the stopped pull from the project's Git tab."
    });
    let manifest = conflicts::manifest(root, &merge, git).await?;
    if manifest["complete"] != true
        || manifest["paths"].as_array().is_none_or(Vec::is_empty)
        || task_merge::observe(root, &merge, git).await? != task_merge::Observed::Stopped
    {
        return Err(stale());
    }
    merge["pullMarker"] = marker(root, git).await?;
    merge["pullIndex"] = json!(other_index(root, &manifest, git).await?);
    merge["pullManifest"] = manifest;
    save(
        state,
        project,
        root,
        &json!({
            "conflictId":id,"checkout":root,"pullRequestId":request["requestId"],
            "state":"available","merge":merge
        }),
    )
}

async fn marker(root: &Path, git: &mut Git) -> Result<Value> {
    use std::os::unix::fs::MetadataExt;
    let (path, other) = git.merge_marker(root).await?;
    let info = tokio::fs::symlink_metadata(path).await?;
    if other || !info.is_file() {
        return Err(stale());
    }
    Ok(json!([
        info.dev(),
        info.ino(),
        info.ctime(),
        info.ctime_nsec()
    ]))
}

pub(super) async fn same_operation(root: &Path, merge: &Value, git: &mut Git) -> Result<bool> {
    Ok(marker(root, git).await? == merge["pullMarker"])
}

pub(crate) async fn exact(root: &Path, merge: &Value, git: &mut Git) -> Result<()> {
    if task_merge::observe(root, merge, git).await? != task_merge::Observed::Stopped
        || !same_operation(root, merge, git).await?
        || conflicts::manifest(root, merge, git).await? != merge["pullManifest"]
        || !same_other_index(root, merge, git).await?
    {
        return Err(stale());
    }
    Ok(())
}

pub(super) async fn same_other_index(root: &Path, merge: &Value, git: &mut Git) -> Result<bool> {
    Ok(other_index(root, &merge["pullManifest"], git).await?
        == merge["pullIndex"].as_str().unwrap_or(""))
}

pub(super) async fn project(
    state: &Path,
    project: &str,
    root: &Path,
    operation: &Value,
    git: &mut Git,
) -> Result<Value> {
    let record = read(state, project, root)?;
    if record.is_null() || record["checkout"] != json!(root) {
        return Ok(Value::Null);
    }
    let status = record["state"].as_str().unwrap_or("");
    if status == "available"
        && (operation["kind"] != "merge" || exact(root, &record["merge"], git).await.is_err())
    {
        return Ok(Value::Null);
    }
    Ok(summary(&record))
}

pub(crate) fn summary(record: &Value) -> Value {
    json!({"conflictId":record["conflictId"],"state":record["state"],
        "taskId":record["taskId"],"message":record["message"]})
}

pub(crate) fn failed(error: &str) -> &'static str {
    match error {
        "checkout_busy" | "writer_unconfirmed" => "Another task is still using this checkout. Stop it, then try resolving again.",
        "project_inactive" => "Activate the project before asking Cortex to resolve this pull.",
        "native_task_route_unavailable" | "native_route_authorization_unavailable" =>
            "No eligible model is available for this pull. Check your model connection or resolve the conflicts in Git.",
        "stale_pull_conflict" | "unsafe_conflict" => "The saved pull changed. Refresh Git; no resolution was started.",
        _ => "Conflict resolution did not finish. See the resolving task if available, or resolve the conflicts in Git.",
    }
}

pub(super) fn settled(
    state: &Path,
    project: &str,
    root: &Path,
    draft: &str,
    merge: &Value,
    outcome: &str,
) -> Result<()> {
    let mut record = read(state, project, root)?;
    if record["taskId"] != draft || record["conflictId"] != merge["conflictId"] || !active(&record)
    {
        return Ok(());
    }
    record["state"] = json!(outcome);
    record["message"] = match outcome {
        "failed" => json!(failed("resolution_failed")),
        "cancelled" => {
            json!("The stopped merge changed outside Cortex. The resolution was cancelled.")
        }
        _ => Value::Null,
    };
    save(state, project, root, &record)
}

/// Runs on the native owner admission lane. It cannot start a second task after
/// the durable claim, even with a different client request or after a restart.
pub(crate) async fn claim(
    state: &Path,
    project: &str,
    root: &Path,
    params: &Value,
    auto: bool,
) -> Result<(Value, bool)> {
    let _repo = lock(state, root)?;
    let _writer = writer_lock(state, project, root)?;
    let mut record = read(state, project, root)?;
    let id = if auto { "pullRequestId" } else { "conflictId" };
    let expected = if auto { "requestId" } else { "conflictId" };
    if params[expected].as_str().is_none()
        || record[id] != params[expected]
        || record["checkout"] != json!(root)
    {
        return Err(stale());
    }
    if record["state"] != "available" {
        return Ok((record, false));
    }
    context::require_quiet_pull_checkout(root, project)?;
    let mut git = Git::new();
    git.held_by_task(root, project, state, root).await?;
    if exact(root, &record["merge"], &mut git).await.is_err() {
        record["state"] = json!("cancelled");
        record["message"] = json!(failed("stale_pull_conflict"));
        save(state, project, root, &record)?;
        return Err(stale());
    }
    record["state"] = json!("starting");
    save(state, project, root, &record)?;
    Ok((record, true))
}

pub(crate) fn bind(
    store: &Store,
    state: &Path,
    project: &str,
    id: &str,
    draft: &str,
) -> CoreResult<()> {
    let root = store.key().checkout_root();
    let to_core = |e: Refused| CoreError::Refused(e.code);
    let _repo = lock(state, root).map_err(to_core)?;
    let mut record = read(state, project, root).map_err(to_core)?;
    if record["conflictId"] != id || record["state"] != "starting" || !record["taskId"].is_null() {
        return Err(CoreError::Refused("stale_pull_conflict"));
    }
    context::require_quiet_pull_checkout(root, project).map_err(to_core)?;
    settings::save_task(
        state,
        project,
        draft,
        &json!({
            "merge":record["merge"],"conflict":"conflict","acceptance":null,"automaticReady":false
        }),
        &["merge", "conflict", "acceptance", "automaticReady"],
    )
    .map_err(to_core)?;
    record["taskId"] = json!(draft);
    save(state, project, root, &record).map_err(to_core)
}

pub(crate) fn mark(
    state: &Path,
    project: &str,
    root: &Path,
    id: &str,
    status: &str,
    message: Option<&str>,
) -> Result<Value> {
    let _repo = lock(state, root)?;
    let mut record = read(state, project, root)?;
    if record["conflictId"] != id {
        return Err(stale());
    }
    if active(&record) {
        record["state"] = json!(status);
        record["message"] = json!(message);
        save(state, project, root, &record)?;
    }
    Ok(summary(&record))
}

/// Validate the parents throughout the driver's life. Resolution can shrink the
/// conflict set, so only the admission check requires the original full set.
pub(crate) async fn watch(root: &Path, merge: &Value) {
    loop {
        let observed = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            let mut git = Git::new();
            if task_merge::observe(root, merge, &mut git).await? != task_merge::Observed::Stopped {
                return Ok(false);
            }
            same_operation(root, merge, &mut git).await
        })
        .await;
        if !matches!(observed, Ok(Ok(true))) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
}
