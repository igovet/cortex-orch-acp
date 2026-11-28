//! Local owner controls for explicit project release policy and read-only CI evidence.
use crate::{actor, local, native_effects, native_runtime, Service};
use cortex_core::{
    lifecycle::{completion::EvidenceSnapshot, project_release as release},
    ownership::OwnerEpoch,
    CoreError, CoreResult, OpenMode, Store,
};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use crate::github_release_evidence::{Repository, Request, Workflow};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Project {
    project_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Approval {
    project_id: String,
    expected_revision: String,
    #[serde(default)]
    acknowledge_unmapped_rules: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Task {
    project_id: String,
    task_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Proposal {
    revision: Option<String>,
    discovery: Value,
    policy: Option<release::PolicyDefinition>,
    unmapped_rules: Vec<Value>,
    blockers: Vec<&'static str>,
    #[serde(skip)]
    expected_head: Option<release::Designation>,
}

const LOOKUP_DEADLINE: Duration = Duration::from_secs(20);
const MAX_CHECKS: usize = 16;

fn parse<T: serde::de::DeserializeOwned>(params: Value) -> io::Result<T> {
    serde_json::from_value(params).map_err(|_| local::failure("invalid_params"))
}

fn id(value: &str) -> io::Result<()> {
    workspace_protocol::validate("Identity", &json!(value))
        .map(|_| ())
        .map_err(|_| local::failure("invalid_params"))
}

fn store(root: &Path, mode: OpenMode) -> CoreResult<Option<Store>> {
    let key = native_runtime::key(root)?;
    match Store::open(key.clone(), mode) {
        Ok(store) => Ok(Some(store)),
        Err(error) if local::store_missing(&key, &error) => Ok(None),
        Err(error) => Err(error),
    }
}

fn register(
    root: &Path,
    project: &str,
    policy: &release::PolicyDefinition,
    expected_head: Option<&release::Designation>,
) -> CoreResult<release::Designation> {
    let store = store(root, OpenMode::RuntimeValidate)?
        .ok_or(CoreError::Refused("project_release_activate_project_first"))?;
    store.write(|db| release::register_confirmed_tx(db, project, &actor(), policy, expected_head))
}

async fn git(root: &Path, args: &[&str], max: usize) -> CoreResult<Vec<u8>> {
    native_effects::git_with_limit(root, args, max).await
}

async fn reference(root: &Path) -> CoreResult<String> {
    let value = git(root, &["symbolic-ref", "--quiet", "HEAD"], 1024).await?;
    String::from_utf8(value)
        .ok()
        .and_then(|value| value.strip_suffix('\n').map(str::to_owned))
        .filter(|value| value.starts_with("refs/heads/") && !value.chars().any(char::is_control))
        .ok_or(CoreError::Refused("project_release_branch_unavailable"))
}

async fn origin(root: &Path) -> CoreResult<(String, Repository)> {
    let remote = git(root, &["remote", "get-url", "--all", "origin"], 4096).await?;
    let remote = remote
        .strip_suffix(b"\n")
        .and_then(|v| std::str::from_utf8(v).ok())
        .filter(|value| !value.chars().any(char::is_control))
        .ok_or(CoreError::Refused("project_release_origin_unavailable"))?;
    let repository = Repository::from_origin(remote)
        .ok_or(CoreError::Refused("project_release_origin_unsupported"))?;
    Ok((remote.to_owned(), repository))
}

async fn proposal(root: &Path, project: &str) -> CoreResult<Proposal> {
    let observed = match crate::release_discovery::discover(root).await {
        Ok(value) => value,
        Err(error) => {
            return Ok(Proposal {
                revision: None,
                discovery: Value::Null,
                policy: None,
                unmapped_rules: Vec::new(),
                blockers: vec![error.code()],
                expected_head: None,
            });
        }
    };
    let discovery = observed["observation"].clone();
    let unmapped_rules = discovery["rules"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|rule| {
            rule["lines"].as_array().into_iter().flatten().map(
                |line| json!({"path":rule["path"],"line":line["line"],"subject":line["subject"]}),
            )
        })
        .collect();
    let mut result = Proposal {
        discovery,
        unmapped_rules,
        revision: None,
        policy: None,
        blockers: Vec::new(),
        expected_head: None,
    };
    let reference = match reference(root).await {
        Ok(value) => value,
        Err(error) => {
            result.blockers.push(error.code());
            return Ok(result);
        }
    };
    match tokio::time::timeout(
        LOOKUP_DEADLINE,
        resolve(root, &reference, &result.discovery),
    )
    .await
    {
        Ok(Ok(policy)) => {
            result.expected_head = match store(root, OpenMode::LiveReadOnly)? {
                Some(store) => store
                    .read(|db| release::current_policy(db, project, &reference))?
                    .map(|(designation, _)| designation),
                None => None,
            };
            let binding =
                serde_json::to_vec(&(project, &policy.source_version, &result.expected_head))?;
            result.revision = Some(crate::native_project::digest(&binding));
            result.policy = Some(policy);
        }
        Ok(Err(error)) => result.blockers.push(error.code()),
        Err(_) => result.blockers.push("project_release_lookup_timed_out"),
    }
    Ok(result)
}

async fn resolve(
    root: &Path,
    reference: &str,
    discovery: &Value,
) -> CoreResult<release::PolicyDefinition> {
    if discovery["incomplete"] != false {
        return Err(CoreError::Refused("project_release_discovery_incomplete"));
    }
    if discovery["unsupported"]
        .as_array()
        .is_none_or(|rows| !rows.is_empty())
    {
        return Err(CoreError::Refused("project_release_provider_unsupported"));
    }
    let workflows = discovery["workflows"]
        .as_array()
        .filter(|workflows| !workflows.is_empty() && workflows.len() <= MAX_CHECKS)
        .ok_or(CoreError::Refused("project_release_workflows_unavailable"))?;
    let (origin, repository) = origin(root).await?;
    let repository_id = repository
        .lookup()
        .await
        .map_err(|e| CoreError::Refused(e.code()))?;
    let mut checks = Vec::new();
    for workflow in workflows {
        if workflow["provider"] != "github_actions" {
            return Err(CoreError::Refused("project_release_provider_unsupported"));
        }
        if workflow["limitations"].as_array().is_none_or(|rows| {
            rows.iter()
                .any(|limitation| limitation != "static_workflow_inventory_only")
        }) {
            return Err(CoreError::Refused("project_release_workflow_incomplete"));
        }
        let path = workflow["path"]
            .as_str()
            .ok_or(CoreError::Refused("project_release_workflow_unavailable"))?;
        let identity = repository
            .workflow(repository_id, path)
            .await
            .map_err(|e| CoreError::Refused(e.code()))?;
        let jobs = workflow["jobs"]
            .as_array()
            .filter(|jobs| !jobs.is_empty())
            .ok_or(CoreError::Refused("project_release_jobs_unavailable"))?;
        for job in jobs {
            let name = job["name"]
                .as_str()
                .filter(|name| !name.is_empty())
                .ok_or(CoreError::Refused("project_release_job_unavailable"))?;
            let artifacts = job["artifacts"]
                .as_array()
                .ok_or(CoreError::Refused("project_release_artifacts_unavailable"))?;
            let artifact = match artifacts.as_slice() {
                [] => None,
                [artifact] => Some(
                    artifact["name"]
                        .as_str()
                        .ok_or(CoreError::Refused("project_release_artifact_unavailable"))?
                        .to_owned(),
                ),
                _ => {
                    return Err(CoreError::Refused(
                        "project_release_multiple_artifacts_unsupported",
                    ))
                }
            };
            if checks.len() == MAX_CHECKS
                || checks.iter().any(|check: &release::Check| {
                    check.workflow_id == identity.id && check.job == name
                })
            {
                return Err(CoreError::Refused("project_release_jobs_ambiguous"));
            }
            checks.push(release::Check {
                repository_id,
                workflow_id: identity.id,
                job: name.to_owned(),
                artifact,
            });
        }
    }
    checks.sort();
    let source_version = source_version(&origin, reference, discovery, &checks)?;
    Ok(release::PolicyDefinition {
        reference: reference.to_owned(),
        source_version,
        checks,
    })
}

fn task_owner(
    db: &rusqlite::Connection,
    project: &str,
    task: &str,
) -> CoreResult<Option<(String, OwnerEpoch)>> {
    Ok(db
        .query_row(
            "SELECT e.runtime_task_id, o.owner_ref, o.epoch FROM workspace_tasks w
         JOIN workspace_executions e ON e.execution_id=w.execution_id
         JOIN task_owners o ON o.task_id=e.runtime_task_id AND o.epoch=e.owner_epoch
         WHERE w.project_id=? AND w.task_id=?",
            (project, task),
            |row| {
                Ok((
                    row.get(0)?,
                    OwnerEpoch {
                        owner: row.get(1)?,
                        epoch: row.get(2)?,
                    },
                ))
            },
        )
        .optional()?)
}

fn source_version(
    origin: &str,
    reference: &str,
    discovery: &Value,
    checks: &[release::Check],
) -> CoreResult<String> {
    Ok(crate::native_project::digest(&serde_json::to_vec(
        &json!({
            "version": 1, "origin": origin, "reference": reference, "discovery": discovery, "checks": checks,
        }),
    )?))
}

/// Reuse the approval only while the branch, effective origin, tracked rule
/// and workflow bytes, and approved provider identities still bind.
pub(crate) async fn validate_source_policy(
    root: &Path,
    policy: &release::PolicyDefinition,
) -> CoreResult<()> {
    let observed = crate::release_discovery::discover(root).await?;
    let reference = reference(root).await?;
    let (origin, _) = origin(root).await?;
    if source_version(
        &origin,
        &reference,
        &observed["observation"],
        &policy.checks,
    )? != policy.source_version
    {
        return Err(CoreError::Refused("project_release_policy_changed"));
    }
    Ok(())
}

pub(crate) async fn validate_designation(
    root: &Path,
    project: &str,
    designation: &release::Designation,
) -> CoreResult<()> {
    let reference = reference(root).await?;
    let store = store(root, OpenMode::LiveReadOnly)?
        .ok_or(CoreError::Refused("project_release_policy_unavailable"))?;
    let (retained, policy) = store
        .read(|db| release::current_policy(db, project, &reference))?
        .ok_or(CoreError::Refused("project_release_policy_unavailable"))?;
    if &retained != designation {
        return Err(CoreError::Refused("project_release_policy_changed"));
    }
    validate_source_policy(root, &policy).await
}

/// Use the existing no-follow raw Git blob observer, then compare both the
/// complete commit tree and the index. Git status can execute filters and
/// can conceal changes behind index flags.
pub(crate) async fn clean_snapshot(
    root: &Path,
    expected_reference: &str,
) -> CoreResult<(release::Source, EvidenceSnapshot)> {
    let snapshot = native_effects::observe_commit(root.to_owned())
        .await
        .ok_or(CoreError::Refused("project_release_source_unobservable"))?;
    if expected_reference.strip_prefix("refs/heads/") != Some(snapshot.branch.as_str()) {
        return Err(CoreError::Refused("project_release_reference_changed"));
    }
    let tree = git(
        root,
        &[
            "--no-replace-objects",
            "ls-tree",
            "-r",
            "-z",
            &snapshot.head,
        ],
        8 * 1024 * 1024,
    )
    .await?;
    let index = git(root, &["ls-files", "--stage", "-z"], 8 * 1024 * 1024).await?;
    match (git_blob_rows(&tree, false), git_blob_rows(&index, true)) {
        (Some(tree), Some(index)) if tree == index && tree == snapshot.entries => {}
        _ => return Err(CoreError::Refused("project_release_checkout_dirty")),
    }
    let current = git(root, &["rev-parse", "--verify", "HEAD"], 1024).await?;
    if current.strip_suffix(b"\n") != Some(snapshot.head.as_bytes())
        || reference(root).await? != expected_reference
    {
        return Err(CoreError::Refused("project_release_source_changed"));
    }
    let source = release::Source {
        commit: snapshot.head,
        workspace_digest: snapshot.digest,
    };
    let evidence = EvidenceSnapshot {
        project_digest: Some(source.workspace_digest.clone()),
        head: Some(source.commit.clone()),
        ..EvidenceSnapshot::default()
    };
    Ok((source, evidence))
}

fn git_blob_rows(rows: &[u8], index: bool) -> Option<std::collections::BTreeMap<String, String>> {
    let rows = std::str::from_utf8(rows).ok()?;
    if !rows.is_empty() && !rows.ends_with('\0') {
        return None;
    }
    let mut result = std::collections::BTreeMap::new();
    for row in rows.split_terminator('\0') {
        let (header, path) = row.split_once('\t')?;
        let (mode, rest) = header.split_once(' ')?;
        let oid = if index {
            rest.strip_suffix(" 0")?
        } else {
            rest.strip_prefix("blob ")?
        };
        if !matches!(mode, "100644" | "100755" | "120000")
            || !matches!(oid.len(), 40 | 64)
            || !oid.bytes().all(|byte| byte.is_ascii_hexdigit())
            || result
                .insert(path.to_owned(), format!("{mode} {oid}"))
                .is_some()
        {
            return None;
        }
    }
    Some(result)
}

async fn observations(
    root: &Path,
    policy: &release::PolicyDefinition,
    source: &release::Source,
    discovery: &Value,
) -> CoreResult<Vec<release::CheckObservation>> {
    let (_, repository) = origin(root).await?;
    let mut known_workflows = std::collections::BTreeMap::new();
    let repository_id = repository
        .lookup()
        .await
        .map_err(|e| CoreError::Refused(e.code()))?;
    for workflow in discovery["workflows"].as_array().into_iter().flatten() {
        let path = workflow["path"]
            .as_str()
            .ok_or(CoreError::Refused("project_release_workflow_unavailable"))?;
        let workflow = repository
            .workflow(repository_id, path)
            .await
            .map_err(|e| CoreError::Refused(e.code()))?;
        if known_workflows.insert(workflow.id, workflow.path).is_some() {
            return Err(CoreError::Refused("project_release_workflow_ambiguous"));
        }
    }
    let mut results = Vec::new();
    for check in &policy.checks {
        if check.repository_id != repository_id {
            return Err(CoreError::Refused("project_release_origin_changed"));
        }
        let path = known_workflows
            .get(&check.workflow_id)
            .ok_or(CoreError::Refused("project_release_workflow_changed"))?;
        let result = repository
            .observe(&Request {
                repository_id,
                workflow: Workflow {
                    id: check.workflow_id,
                    path: path.clone(),
                },
                reference: policy.reference.clone(),
                commit: source.commit.clone(),
                job: check.job.clone(),
                artifact: check.artifact.clone(),
            })
            .await
            .map_err(|e| CoreError::Refused(e.code()))?;
        results.push(release::CheckObservation {
            repository_id,
            workflow_id: check.workflow_id,
            job: result.job,
            job_id: result.job_id,
            run_id: result.run_id,
            attempt: result.attempt,
            commit: source.commit.clone(),
            reference: policy.reference.clone(),
            artifact: result.artifact.map(|artifact| release::Artifact {
                id: artifact.id,
                name: artifact.name,
                actions_archive_sha256: artifact.actions_archive_sha256,
            }),
        });
    }
    Ok(results)
}

async fn execute(root: &Path, project: &str, task: &str, run: bool) -> CoreResult<Value> {
    let store = store(
        root,
        if run {
            OpenMode::RuntimeValidate
        } else {
            OpenMode::LiveReadOnly
        },
    )?
    .ok_or(CoreError::Refused("project_release_task_unavailable"))?;
    let (runtime, owner, policy) = store.read(|db| {
        let (runtime, owner) = task_owner(db, project, task)?
            .ok_or(CoreError::Refused("project_release_task_unavailable"))?;
        let policy = release::policy_for(db, &runtime)?;
        Ok((runtime, owner, policy))
    })?;
    let Some(policy) = policy else {
        return Ok(json!({"qualification":null,"blocked":"project_release_not_designated"}));
    };
    if let Err(error) = validate_source_policy(root, &policy).await {
        return blocked_status(&store, &runtime, error.code());
    }
    let (source, snapshot) = match clean_snapshot(root, &policy.reference).await {
        Ok(source) => source,
        Err(error) => return blocked_status(&store, &runtime, error.code()),
    };
    let blocked = if run {
        let discovery = crate::release_discovery::discover(root).await?;
        let request = native_effects::identity()?;
        let intent =
            store.write(|db| release::begin_tx(db, &runtime, &owner, source.clone(), &request))?;
        let results = tokio::time::timeout(
            LOOKUP_DEADLINE,
            observations(root, &policy, &source, &discovery["observation"]),
        )
        .await;
        let (results, blocked) = match results {
            Ok(Ok(results)) => (results, None),
            Ok(Err(error)) => (Vec::new(), Some(error.code())),
            Err(_) => (Vec::new(), Some("project_release_lookup_timed_out")),
        };
        let (after, _) = match clean_snapshot(root, &policy.reference).await {
            Ok(after) => after,
            Err(error) => return blocked_status(&store, &runtime, error.code()),
        };
        if after != source || validate_source_policy(root, &policy).await.is_err() {
            return blocked_status(&store, &runtime, "project_release_source_changed");
        }
        let diagnostic = blocked.map(|reason| match reason {
            "ci_unsuccessful" => release::CiDiagnostic::Failed,
            "ci_pending" | "ci_incomplete" | "ci_missing" | "ci_ambiguous" => {
                release::CiDiagnostic::Incomplete
            }
            _ => release::CiDiagnostic::Unobservable,
        });
        store.write(|db| {
            release::record_with_diagnostic_tx(db, &runtime, &owner, intent, results, diagnostic)
        })?;
        blocked
    } else {
        None
    };
    Ok(
        json!({"qualification":store.read(|db| release::status(db, &runtime, &snapshot))?,"blocked":blocked}),
    )
}

fn blocked_status(store: &Store, task: &str, reason: &str) -> CoreResult<Value> {
    let evidence = EvidenceSnapshot::default();
    let mut qualification = store.read(|db| release::status(db, task, &evidence))?;
    if let Some(qualification) = qualification.as_mut() {
        qualification["state"] = json!("blocked");
        qualification["reason"] = json!(reason);
    }
    Ok(json!({"qualification":qualification,"blocked":reason}))
}

impl Service {
    async fn project_release_root(&self, project: &str) -> io::Result<PathBuf> {
        id(project)?;
        let state = self.state.lock().await;
        let root = &state
            .projects
            .iter()
            .find(|entry| entry.project_id == project)
            .ok_or_else(|| local::failure("project_not_found"))?
            .canonical_root;
        crate::project_path(&self.config.allowed_root, root)
    }

    pub(crate) async fn project_release_call(
        &self,
        method: &str,
        params: Value,
    ) -> io::Result<Value> {
        let response = match method {
            "projectRelease.propose" => {
                let request: Project = parse(params)?;
                let root = self.project_release_root(&request.project_id).await?;
                json!(proposal(&root, &request.project_id)
                    .await
                    .map_err(local::core_failure)?)
            }
            "projectRelease.show" => {
                let request: Project = parse(params)?;
                let root = self.project_release_root(&request.project_id).await?;
                let approved = match (
                    reference(&root).await.ok(),
                    store(&root, OpenMode::LiveReadOnly).map_err(local::core_failure)?,
                ) {
                    (Some(reference), Some(store)) => store
                        .read(|db| release::current_policy(db, &request.project_id, &reference))
                        .map_err(local::core_failure)?,
                    _ => None,
                };
                let (approved, changed) = match approved {
                    Some((designation, policy)) => {
                        let changed = validate_source_policy(&root, &policy).await.is_err();
                        (
                            Some(json!({"designation":designation,"policy":policy})),
                            changed,
                        )
                    }
                    None => (None, false),
                };
                json!({"proposal":null,"approved":approved,"changed":changed})
            }
            "projectRelease.approve" => {
                let request: Approval = parse(params)?;
                let root = self.project_release_root(&request.project_id).await?;
                let proposal = proposal(&root, &request.project_id)
                    .await
                    .map_err(local::core_failure)?;
                let Some(policy) = proposal.policy else {
                    return Err(local::failure("project_release_policy_unavailable"));
                };
                if proposal.revision.as_deref() != Some(&request.expected_revision) {
                    return Err(local::failure("project_release_proposal_changed"));
                }
                if !proposal.unmapped_rules.is_empty() && !request.acknowledge_unmapped_rules {
                    return Err(local::failure(
                        "project_release_unmapped_rules_require_approval",
                    ));
                }
                validate_source_policy(&root, &policy)
                    .await
                    .map_err(local::core_failure)?;
                let designation = register(
                    &root,
                    &request.project_id,
                    &policy,
                    proposal.expected_head.as_ref(),
                )
                .map_err(local::core_failure)?;
                self.project_changed(&request.project_id);
                json!({"designation":designation,"policy":policy})
            }
            "projectRelease.run" | "projectRelease.status" => {
                let request: Task = parse(params)?;
                id(&request.task_id)?;
                let root = self.project_release_root(&request.project_id).await?;
                let run = method == "projectRelease.run";
                let receipt = execute(&root, &request.project_id, &request.task_id, run)
                    .await
                    .map_err(local::core_failure)?;
                if run {
                    self.project_changed(&request.project_id);
                }
                receipt
            }
            _ => return Err(local::failure("unsupported_method")),
        };
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process::Command};

    fn git_fixture(root: &Path, args: &[&str]) {
        let result = Command::new("/usr/bin/git")
            .current_dir(root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{args:?}");
    }

    #[tokio::test]
    async fn clean_source_rejects_hidden_tracked_changes_and_a_dirty_index() {
        let root = std::env::temp_dir().join(format!(
            "project-release-{}",
            native_effects::identity().unwrap()
        ));
        fs::create_dir(&root).unwrap();
        let _cleanup = TestDirectory(root.clone());
        git_fixture(&root, &["init", "-b", "main", "-q"]);
        fs::write(root.join("release.txt"), b"approved\n").unwrap();
        git_fixture(&root, &["add", "release.txt"]);
        git_fixture(
            &root,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "commit",
                "-m",
                "Fixture",
                "-q",
            ],
        );
        assert!(clean_snapshot(&root, "refs/heads/main").await.is_ok());
        assert!(clean_snapshot(&root, "refs/heads/other").await.is_err());
        git_fixture(
            &root,
            &["update-index", "--assume-unchanged", "release.txt"],
        );
        fs::write(root.join("release.txt"), b"tampered\n").unwrap();
        assert_eq!(
            clean_snapshot(&root, "refs/heads/main")
                .await
                .err()
                .unwrap()
                .code(),
            "project_release_checkout_dirty"
        );

        git_fixture(
            &root,
            &["update-index", "--no-assume-unchanged", "release.txt"],
        );
        git_fixture(&root, &["add", "release.txt"]);
        fs::write(root.join("release.txt"), b"approved\n").unwrap();
        assert!(clean_snapshot(&root, "refs/heads/main").await.is_err());
    }

    struct TestDirectory(PathBuf);
    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
