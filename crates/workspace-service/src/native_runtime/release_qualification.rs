//! Local-owner entry for the installed release qualification runner.
use super::*;
use crate::release_verification::{self, ReleaseRun};
use cortex_core::lifecycle::release_qualification::{self, Channel, Observation, Policy, Profile};
use rusqlite::OptionalExtension;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RunRequest {
    pub project_id: String,
    task_id: String,
    request_id: String,
    run: ReleaseRun,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct TaskRequest {
    pub project_id: String,
    task_id: String,
    log_id: Option<String>,
}

fn owned_execution(db: &rusqlite::Connection, project: &str, draft: &str) -> CoreResult<(String, OwnerEpoch)> {
    let (task, owner, epoch) = db.query_row(
        "SELECT t.runtime_task_id, o.owner_ref, o.epoch FROM workspace_tasks w
         JOIN workspace_projects p USING(project_id) JOIN workspace_executions t
         ON t.task_id=w.task_id AND t.execution_id=w.execution_id
         JOIN task_owners o ON o.task_id=t.runtime_task_id AND o.epoch=t.owner_epoch
         WHERE w.project_id=? AND w.task_id=? AND p.activated_by=?",
        (project, draft, actor()), |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).optional()?.ok_or(CoreError::Refused("release_qualification_task_not_found"))?;
    Ok((task, OwnerEpoch { owner, epoch }))
}

async fn complete_source(path: PathBuf) -> Option<String> {
    crate::native_effects::observe_result_checkout(path).await.ok().map(|(digest, _)| digest)
}

impl Runtime {
    pub(crate) async fn release_qualification_status(&self, request: TaskRequest, method: &str) -> io::Result<Value> {
        for id in [&request.project_id, &request.task_id] {
            workspace_protocol::core::identity(id).map_err(failure)?;
        }
        let for_archive = method == "releaseQualification.artifact";
        if (method == "releaseQualification.log") != request.log_id.is_some()
            || request.log_id.as_ref().is_some_and(|id| !release_qualification::FailureLogRef::valid_id(id))
        {
            return Err(failure("invalid_params"));
        }
        let log = request.log_id.clone();
        let state = self.host.workspace_state.clone();
        let (task, owner, checkout, request) = self.host.executor.read_store(move |store| {
            store.read(|db| {
                let (task, owner) = owned_execution(db, &request.project_id, &request.task_id)?;
                if release_qualification::policy_for(db, &task)?.is_none() {
                    return Err(CoreError::Refused("release_qualification_not_available"));
                }
                let checkout = cortex_core::workspace::worktrees::resolve_for_assignment_on(
                    db, store.key(), &task, &owner, None,
                )?;
                Ok((task, owner, checkout, request))
            })
        }).map_err(err)?.await.map_err(|_| failure("native_host_closed"))?.map_err(err)?;
        let source = complete_source(checkout.path().to_owned()).await;
        let (status, archive, log) = self.host.executor.read_store(move |store| {
            store.read(|db| {
                let current = cortex_core::workspace::worktrees::resolve_for_assignment_on(
                    db, store.key(), &task, &owner, None,
                )?;
                if checkout.path() != current.path() || checkout.evidence(owner.epoch) != current.evidence(owner.epoch) {
                    return Err(CoreError::Refused("release_qualification_binding_changed"));
                }
                let status = release_qualification::status(db, &task, source.as_deref())?;
                let archive = if for_archive { release_qualification::archive(db, &task, source.as_deref())? } else { None };
                let log = if let Some(id) = log {
                    let (bound_task, bound_owner) = owned_execution(db, &request.project_id, &request.task_id)?;
                    if bound_task != task || bound_owner != owner {
                        return Err(CoreError::Refused("release_qualification_binding_changed"));
                    }
                    let reference: release_qualification::FailureLogRef = serde_json::from_value(
                        status.as_ref().and_then(|status| status.pointer("/diagnostics/no_paid_suite/logRef"))
                            .cloned().ok_or(CoreError::Refused("release_failure_log_unavailable"))?,
                    ).map_err(|_| CoreError::Refused("release_failure_log_unavailable"))?;
                    if reference.id != id || !reference.valid() {
                        return Err(CoreError::Refused("release_failure_log_unavailable"));
                    }
                    let state = state.as_deref().ok_or(CoreError::Refused("release_failure_log_unavailable"))?;
                    let content = crate::release_failure_log::read(state, &reference)
                        .map_err(|_| CoreError::Refused("release_failure_log_unavailable"))?;
                    Some(json!({"logRef":reference,"content":content}))
                } else { None };
                Ok((status, archive, log))
            })
        }).map_err(err)?.await.map_err(|_| failure("native_host_closed"))?.map_err(err)?;
        if let Some(log) = log {
            return Ok(log);
        }
        if !for_archive {
            return Ok(json!({"releaseQualification":status}));
        }
        let (path, sha) = archive.ok_or_else(|| failure("release_qualification_required"))?;
        let state = self.host.workspace_state.clone().ok_or_else(|| failure("release_qualification_host_unavailable"))?;
        let path = tokio::task::spawn_blocking(move || hash_archive(&state, path, &sha))
            .await.map_err(|_| failure("release_qualified_archive_unavailable"))??;
        Ok(json!({"releaseQualification":status,"archivePath":path}))
    }

    pub(crate) async fn run_release_qualification(&self, request: RunRequest) -> io::Result<Value> {
        for id in [&request.project_id, &request.task_id, &request.request_id] {
            workspace_protocol::core::identity(id).map_err(failure)?;
        }
        let _run = self.release_runs.try_lock().map_err(|_| failure("release_qualification_running"))?;
        let state_root = self.host.workspace_state.clone().ok_or_else(|| failure("release_qualification_host_unavailable"))?;
        let policy = Policy { profile: Profile::CortexDesktopDebV1, channel: match request.run.channel.as_str() {
            "dev" => Channel::Dev,
            "release" => Channel::Release,
            _ => return Err(failure("invalid_release_qualification_channel")),
        }};
        let source = request.run.source_digest.clone();
        let runner_sha = request.run.runner.sha256.clone();
        let prior_sha = request.run.prior_archive.sha256.clone();
        let peer_sha = request.run.fake_peer.sha256.clone();
        let project = request.project_id;
        let draft = request.task_id;
        let request_id = request.request_id;
        let expected_source = source.clone();
        let (task, owner, intent, checkout) = self.host.executor.publication(move |store| {
            store.write(|db| {
                let (task, owner) = owned_execution(db, &project, &draft)?;
                let checkout = cortex_core::workspace::worktrees::resolve_for_assignment_on(
                    db, store.key(), &task, &owner, None,
                )?;
                let intent = release_qualification::begin_tx(db, &task, &owner, policy, expected_source, &request_id)?;
                Ok((task, owner, intent, checkout))
            })
        }).map_err(err)?.await.map_err(|_| failure("native_host_closed"))?.map_err(err)?;

        let result = release_verification::run(checkout.path().to_owned(), state_root, request.run).await;
        let (mut observation, diagnostic, mut failure_log) = match result {
            Ok(observed) => (Observation {
                source_digest: observed.source_digest,
                archive_sha256: observed.archive_sha256,
                source_archive_bound: observed.archive_path.is_some() && observed.gates.get("archive_build") == Some(&release_qualification::GateOutcome::Passed),
                gates: observed.gates, gate_diagnostics: observed.gate_diagnostics,
                archive_path: observed.archive_path,
                runner_sha256: observed.runner_sha256,
                prior_sha256: observed.prior_sha256,
                fake_peer_sha256: observed.fake_peer_sha256,
                installed_cases: observed.installed_cases,
            }, None, observed.failure_log),
            Err(code) => (Observation {
                source_digest: source.clone(), archive_sha256: None, source_archive_bound: false,
                gates: Default::default(), gate_diagnostics: Default::default(), archive_path: None, runner_sha256: runner_sha,
                prior_sha256: prior_sha, fake_peer_sha256: peer_sha, installed_cases: Vec::new(),
            }, Some(code), None),
        };
        let observed_source = complete_source(checkout.path().to_owned()).await;
        if observed_source.as_deref() != Some(source.as_str()) {
            observation.gate_diagnostics.remove("no_paid_suite");
            failure_log = None;
        }
        let archive = observation.archive_path.clone();
        let status = self.host.executor.publication(move |store| {
            let status = store.write(|db| {
                let current = cortex_core::workspace::worktrees::resolve_for_assignment_on(
                    db, store.key(), &task, &owner, None,
                )?;
                if checkout.path() != current.path() || checkout.evidence(owner.epoch) != current.evidence(owner.epoch) {
                    return Err(CoreError::Refused("release_qualification_binding_changed"));
                }
                release_qualification::record_tx(db, &task, &owner, intent, observation)?;
                release_qualification::status(db, &task, observed_source.as_deref())
            })?;
            if let Some(log) = failure_log { log.committed(); }
            Ok(status)
        }).map_err(err)?.await.map_err(|_| failure("native_host_closed"))?.map_err(err)?;
        self.wake.notify_waiters();
        let qualified = status.as_ref().is_some_and(|value| value["state"] == "qualified");
        Ok(json!({"releaseQualification":status,"diagnostic":diagnostic,
            "archivePath":if qualified { archive } else { None }}))
    }
}

pub(crate) fn hash_archive(state: &Path, path: PathBuf, sha: &str) -> io::Result<PathBuf> {
    let unavailable = || failure("release_qualified_archive_unavailable");
    let parent = path.parent().ok_or_else(unavailable)?;
    let expected = state.canonicalize()?.join("release-qualifications");
    if parent.parent() != Some(expected.as_path()) || crate::local::canonical_directory(parent)? != parent
        || path.file_name().and_then(|name| name.to_str()) != Some("candidate.deb")
    {
        return Err(unavailable());
    }
    crate::local::owned_file(&path)?;
    let mut file = crate::native_project::openat(&crate::native_project::open_project_root(parent)
        .map_err(err)?, "candidate.deb", libc::O_RDONLY).map_err(err)?;
    use std::os::unix::fs::MetadataExt;
    let before = file.metadata()?;
    if !before.is_file() || before.nlink() != 1 || before.mode() & 0o077 != 0
        || before.uid() != unsafe { libc::geteuid() }
    {
        return Err(unavailable());
    }
    let limit = 2 * 1024 * 1024 * 1024;
    let length = file.metadata()?.len();
    let mut hash = sha2::Sha256::default();
    use sha2::Digest;
    use std::io::Read;
    if length == 0 || length > limit || io::copy(&mut (&mut file).take(limit + 1), &mut hash)? != length
        || format!("{:x}", hash.finalize()) != sha
    {
        return Err(unavailable());
    }
    let current = path.symlink_metadata()?;
    if (before.dev(), before.ino(), before.ctime(), before.ctime_nsec())
        != (current.dev(), current.ino(), current.ctime(), current.ctime_nsec())
    {
        return Err(unavailable());
    }
    Ok(path)
}
