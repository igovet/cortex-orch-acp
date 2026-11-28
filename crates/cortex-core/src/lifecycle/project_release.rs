//! Owner-approved project release policies and task-bound CI observations.
use super::{completion::EvidenceSnapshot, domain, TaskState};
use crate::{error::refuse, ownership::OwnerEpoch, CoreError, CoreResult};
use rusqlite::{Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;

const REGISTER: &str = "project_release.policy.register";
const BOUND: &str = "PROJECT_RELEASE_POLICY_BOUND";
const STARTED: &str = "PROJECT_RELEASE_OBSERVATION_STARTED";
const OBSERVED: &str = "PROJECT_RELEASE_OBSERVED";
const MAX_CHECKS: usize = 32;

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Check {
    pub repository_id: u64,
    pub workflow_id: u64,
    pub job: String,
    pub artifact: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PolicyDefinition {
    pub reference: String,
    pub source_version: String,
    pub checks: Vec<Check>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Designation {
    pub policy_id: String,
    pub policy_version: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Policy {
    designation: Designation,
    definition: PolicyDefinition,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Source {
    pub commit: String,
    pub workspace_digest: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Artifact {
    pub id: u64,
    pub name: String,
    /// Digest of the downloadable GitHub Actions archive.
    pub actions_archive_sha256: String,
}

/// Positive observations are returned only by the trusted CI reader after
/// checking run, attempt, ref and commit and every requested artifact binding.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CheckObservation {
    pub job_id: u64,
    pub repository_id: u64,
    pub workflow_id: u64,
    pub job: String,
    pub reference: String,
    pub run_id: u64,
    pub attempt: u64,
    pub commit: String,
    pub artifact: Option<Artifact>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Binding {
    project: String,
    policy: Policy,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Intent {
    event: i64,
    context: i64,
    revision: i64,
    epoch: i64,
    source: Source,
    policy: Designation,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CiDiagnostic {
    Failed,
    Incomplete,
    Unobservable,
}

#[derive(Deserialize, Serialize)]
struct Receipt {
    intent: Intent,
    checks: Vec<CheckObservation>,
    #[serde(default)]
    diagnostic: Option<CiDiagnostic>,
}

fn hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn label(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

fn validate(definition: &PolicyDefinition) -> CoreResult<()> {
    let valid_ref = definition
        .reference
        .strip_prefix("refs/heads/")
        .or_else(|| definition.reference.strip_prefix("refs/tags/"))
        .is_some_and(|tail| !tail.is_empty() && !tail.chars().any(char::is_whitespace));
    let mut identities = BTreeSet::new();
    if !valid_ref
        || !label(&definition.reference, 256)
        || !hex(&definition.source_version, 64)
        || definition.checks.is_empty()
        || definition.checks.len() > MAX_CHECKS
        || definition.checks.iter().any(|check| {
            check.repository_id == 0
                || check.workflow_id == 0
                || !label(&check.job, 256)
                || check
                    .artifact
                    .as_deref()
                    .is_some_and(|name| !label(name, 256))
                || !identities.insert((check.repository_id, check.workflow_id, &check.job))
        })
    {
        return refuse("invalid_project_release_policy");
    }
    Ok(())
}

fn current(db: &Connection, project: &str, reference: &str) -> CoreResult<Option<Policy>> {
    let data: Option<String> = db
        .query_row(
            "SELECT receipt_json FROM workspace_requests WHERE project_id=? AND operation=?
         AND json_extract(receipt_json,'$.definition.reference')=? ORDER BY rowid DESC LIMIT 1",
            (project, REGISTER, reference),
            |row| row.get(0),
        )
        .optional()?;
    data.map(|raw| serde_json::from_str(&raw).map_err(Into::into))
        .transpose()
}

pub fn current_policy(
    db: &Connection,
    project: &str,
    reference: &str,
) -> CoreResult<Option<(Designation, PolicyDefinition)>> {
    Ok(current(db, project, reference)?.map(|policy| (policy.designation, policy.definition)))
}

/// Keep every version for task history. Re-registering an identical historical
/// approval returns it without moving the current pointer back.
pub fn register_tx(
    db: &Transaction<'_>,
    project: &str,
    actor: &str,
    definition: &PolicyDefinition,
) -> CoreResult<Designation> {
    let definition = approved_definition(db, project, actor, definition)?;
    if let Some(former) = historical(db, project, &definition)? {
        if former.definition != definition {
            return refuse("project_release_policy_conflict");
        }
        return Ok(former.designation);
    }
    let head = current(db, project, &definition.reference)?;
    register_confirmed_tx(
        db,
        project,
        actor,
        &definition,
        head.as_ref().map(|policy| &policy.designation),
    )
}

fn historical(
    db: &Connection,
    project: &str,
    definition: &PolicyDefinition,
) -> CoreResult<Option<Policy>> {
    let former: Option<String> = db
        .query_row(
            "SELECT receipt_json FROM workspace_requests WHERE project_id=? AND operation=?
         AND json_extract(receipt_json,'$.definition.reference')=?
         AND json_extract(receipt_json,'$.definition.sourceVersion')=?
         ORDER BY rowid LIMIT 1",
            (
                project,
                REGISTER,
                &definition.reference,
                &definition.source_version,
            ),
            |row| row.get(0),
        )
        .optional()?;
    former
        .map(|raw| serde_json::from_str(&raw).map_err(Into::into))
        .transpose()
}

fn approved_definition(
    db: &Connection,
    project: &str,
    actor: &str,
    definition: &PolicyDefinition,
) -> CoreResult<PolicyDefinition> {
    let authorized: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM workspace_projects WHERE project_id=? AND activated_by=?)",
        (project, actor),
        |row| row.get(0),
    )?;
    if !authorized {
        return refuse("unauthorized");
    }
    validate(definition)?;
    let mut definition = definition.clone();
    definition.checks.sort();
    Ok(definition)
}

/// Compare-and-set the active approval. Explicit rollback creates a distinct
/// designation even when its approved source version matches a historical one.
pub fn register_confirmed_tx(
    db: &Transaction<'_>,
    project: &str,
    actor: &str,
    definition: &PolicyDefinition,
    expected_head: Option<&Designation>,
) -> CoreResult<Designation> {
    let definition = approved_definition(db, project, actor, definition)?;
    let head = current(db, project, &definition.reference)?;
    if head.as_ref().map(|policy| &policy.designation) != expected_head {
        return refuse("project_release_policy_stale");
    }
    if let Some(current) = &head {
        if current.definition == definition {
            return Ok(current.designation.clone());
        }
    }
    if let Some(former) = historical(db, project, &definition)? {
        if former.definition != definition {
            return refuse("project_release_policy_conflict");
        }
    }
    let approval = crate::digest(&serde_json::to_vec(&(project, expected_head, &definition))?);
    let designation = Designation {
        policy_id: format!("pr_{approval}"),
        policy_version: definition.source_version.clone(),
    };
    let policy = Policy {
        designation: designation.clone(),
        definition,
    };
    db.execute(
        "INSERT INTO workspace_requests (project_id,actor_id,request_id,operation,digest,receipt_json)
         VALUES (?,?,?,?,?,?)",
        (project, actor, format!("project-release-confirmed-{approval}"), REGISTER,
         &designation.policy_id, serde_json::to_string(&policy)?),
    )?;
    Ok(designation)
}

pub fn validate_designation(
    db: &Connection,
    project: &str,
    designation: &Designation,
) -> CoreResult<()> {
    resolve_policy(db, project, designation).map(|_| ())
}

pub fn draft_designation(
    db: &Connection,
    project: &str,
    draft: &str,
) -> CoreResult<Option<Designation>> {
    let raw: Option<String> = db
        .query_row(
            "SELECT json_extract(o.options_json,'$.projectReleaseQualification')
         FROM workspace_tasks t JOIN workspace_task_options o USING(task_id)
         WHERE t.project_id=? AND t.task_id=?",
            (project, draft),
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    raw.map(|raw| serde_json::from_str(&raw).map_err(Into::into))
        .transpose()
}

fn resolve_policy(db: &Connection, project: &str, designation: &Designation) -> CoreResult<Policy> {
    let data: String = db.query_row(
        "SELECT receipt_json FROM workspace_requests WHERE project_id=? AND operation=? AND digest=?",
        (project, REGISTER, &designation.policy_id), |row| row.get(0),
    ).optional()?.ok_or(CoreError::Refused("project_release_policy_unavailable"))?;
    let policy: Policy = serde_json::from_str(&data)?;
    if policy.designation != *designation
        || current(db, project, &policy.definition.reference)?.as_ref() != Some(&policy)
    {
        return refuse("project_release_policy_stale");
    }
    Ok(policy)
}

pub(crate) fn bind_task_tx(
    db: &Transaction<'_>,
    project: &str,
    task: &str,
    designation: &Designation,
) -> CoreResult<()> {
    if binding(db, task)?.is_some() {
        return refuse("project_release_policy_already_bound");
    }
    let policy = resolve_policy(db, project, designation)?;
    super::event_tx(
        db,
        task,
        BOUND,
        serde_json::to_value(Binding {
            project: project.into(),
            policy,
        })?,
    )?;
    Ok(())
}

fn latest<T: serde::de::DeserializeOwned>(
    db: &Connection,
    task: &str,
    kind: &str,
) -> CoreResult<Option<(i64, T)>> {
    let row: Option<(i64, String)> = db.query_row(
        "SELECT id,payload_json FROM runtime_events WHERE task_id=? AND type=? ORDER BY id DESC LIMIT 1",
        (task, kind), |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional()?;
    row.map(|(id, raw)| Ok((id, serde_json::from_str(&raw)?)))
        .transpose()
}

fn binding(db: &Connection, task: &str) -> CoreResult<Option<Binding>> {
    Ok(latest(db, task, BOUND)?.map(|(_, binding)| binding))
}

pub fn policy_for(db: &Connection, task: &str) -> CoreResult<Option<PolicyDefinition>> {
    Ok(binding(db, task)?.map(|binding| binding.policy.definition))
}

fn context(db: &Connection, task: &str) -> CoreResult<i64> {
    Ok(db.query_row("SELECT coalesce(max(id),0) FROM runtime_events WHERE task_id=?
        AND type IN ('PLAN_ACCEPTED','PLAN_AMENDED','VERIFICATION_REVISED','TASK_REOPENED','TASK_OWNER_REACQUIRED','OWNER_TASK_RESOLVED','USER_FORCE_FINISHED')",
        [task], |row| row.get(0))?)
}

fn latest_start(db: &Connection, task: &str) -> CoreResult<Option<i64>> {
    Ok(db.query_row(
        "SELECT max(id) FROM runtime_events WHERE task_id=? AND type=?",
        (task, STARTED),
        |row| row.get(0),
    )?)
}

pub fn begin_tx(
    db: &Transaction<'_>,
    task: &str,
    owner: &OwnerEpoch,
    source: Source,
    request_id: &str,
) -> CoreResult<Intent> {
    crate::ownership::check_tx(db, task, owner)?;
    let (state, revision) = domain::task_tx(db, task)?;
    if revision <= 0
        || !matches!(
            state,
            TaskState::Verifying | TaskState::Reconciling | TaskState::AnswerReady
        )
        || !label(request_id, 128)
        || !hex(&source.commit, 40)
        || !hex(&source.workspace_digest, 64)
    {
        return refuse("project_release_observation_unavailable");
    }
    let bound = binding(db, task)?.ok_or(CoreError::Refused(
        "project_release_observation_unavailable",
    ))?;
    resolve_policy(db, &bound.project, &bound.policy.designation)?;
    let replay: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM runtime_events WHERE task_id=? AND type=? AND json_extract(payload_json,'$.requestId')=?)",
        (task, STARTED, request_id), |row| row.get(0),
    )?;
    if replay {
        return refuse("project_release_observation_replayed");
    }
    let context = context(db, task)?;
    let event = super::event_tx(
        db,
        task,
        STARTED,
        json!({"requestId":request_id,"context":context,
        "revision":revision,"epoch":owner.epoch,"policy":bound.policy.designation,"source":source}),
    )?;
    Ok(Intent {
        event,
        context,
        revision,
        epoch: owner.epoch,
        source,
        policy: bound.policy.designation,
    })
}

fn matched(
    required: &Check,
    actual: &CheckObservation,
    definition: &PolicyDefinition,
    source: &Source,
) -> bool {
    required.repository_id == actual.repository_id
        && required.workflow_id == actual.workflow_id
        && required.job == actual.job
        && actual.reference == definition.reference
        && actual.commit == source.commit
        && actual.run_id > 0
        && actual.attempt > 0
        && actual.job_id > 0
        && match (&required.artifact, &actual.artifact) {
            (None, None) => true,
            (Some(name), Some(artifact)) => {
                artifact.id > 0
                    && name == &artifact.name
                    && hex(&artifact.actions_archive_sha256, 64)
            }
            _ => false,
        }
}

pub fn record_tx(
    db: &Transaction<'_>,
    task: &str,
    owner: &OwnerEpoch,
    intent: Intent,
    observations: Vec<CheckObservation>,
) -> CoreResult<()> {
    record_with_diagnostic_tx(db, task, owner, intent, observations, None)
}

pub fn record_with_diagnostic_tx(
    db: &Transaction<'_>,
    task: &str,
    owner: &OwnerEpoch,
    intent: Intent,
    observations: Vec<CheckObservation>,
    diagnostic: Option<CiDiagnostic>,
) -> CoreResult<()> {
    crate::ownership::check_tx(db, task, owner)?;
    let (state, revision) = domain::task_tx(db, task)?;
    let bound = binding(db, task)?.ok_or(CoreError::Refused("project_release_binding_changed"))?;
    resolve_policy(db, &bound.project, &intent.policy)?;
    if !matches!(
        state,
        TaskState::Verifying | TaskState::Reconciling | TaskState::AnswerReady
    ) || revision != intent.revision
        || owner.epoch != intent.epoch
        || context(db, task)? != intent.context
        || latest_start(db, task)? != Some(intent.event)
        || bound.policy.designation != intent.policy
        || latest::<Receipt>(db, task, OBSERVED)?
            .is_some_and(|(_, receipt)| receipt.intent.event == intent.event)
    {
        return refuse("project_release_binding_changed");
    }
    let mut checks = BTreeSet::new();
    if (diagnostic.is_some() && observations.len() == bound.policy.definition.checks.len())
        || observations.len() > bound.policy.definition.checks.len()
        || observations.iter().any(|observation| {
            !checks.insert((
                observation.repository_id,
                observation.workflow_id,
                &observation.job,
            )) || !bound.policy.definition.checks.iter().any(|required| {
                matched(
                    required,
                    observation,
                    &bound.policy.definition,
                    &intent.source,
                )
            })
        })
    {
        return refuse("invalid_project_release_observation");
    }
    super::event_tx(
        db,
        task,
        OBSERVED,
        serde_json::to_value(Receipt {
            intent,
            checks: observations,
            diagnostic,
        })?,
    )?;
    Ok(())
}

pub fn status(db: &Connection, task: &str, source: &EvidenceSnapshot) -> CoreResult<Option<Value>> {
    let Some(bound) = binding(db, task)? else {
        return Ok(None);
    };
    let (_, revision) = domain::task_tx(db, task)?;
    let epoch: Option<i64> = db
        .query_row(
            "SELECT epoch FROM task_owners WHERE task_id=?",
            [task],
            |row| row.get(0),
        )
        .optional()?;
    let context = context(db, task)?;
    let start = latest_start(db, task)?;
    let receipt = latest::<Receipt>(db, task, OBSERVED)?.map(|(_, receipt)| receipt);
    let current = current(db, &bound.project, &bound.policy.definition.reference)?;
    let reason = if current.as_ref() != Some(&bound.policy) {
        Some("policy_stale")
    } else if let Some(receipt) = &receipt {
        let intent = &receipt.intent;
        if intent.revision != revision
            || Some(intent.epoch) != epoch
            || intent.context != context
            || Some(intent.event) != start
            || intent.policy != bound.policy.designation
        {
            Some("binding_changed")
        } else if source.incomplete
            || source.cap_reached
            || source.metadata_only
            || source.head.is_none()
            || source.project_digest.is_none()
        {
            Some("source_unobservable")
        } else if source.head.as_deref() != Some(&intent.source.commit)
            || source.project_digest.as_deref() != Some(&intent.source.workspace_digest)
        {
            Some("source_changed")
        } else if receipt.checks.len() != bound.policy.definition.checks.len()
            || !bound.policy.definition.checks.iter().all(|required| {
                receipt.checks.iter().any(|observation| {
                    matched(
                        required,
                        observation,
                        &bound.policy.definition,
                        &intent.source,
                    )
                })
            })
        {
            Some("checks_required")
        } else {
            None
        }
    } else if start.is_some() {
        Some("checks_required")
    } else {
        Some("not_run")
    };
    let state = match reason {
        None => "qualified",
        Some("not_run") => "pending",
        Some(_) => "blocked",
    };
    let visible_receipt = receipt
        .as_ref()
        .filter(|_| matches!(reason, None | Some("checks_required")));
    let checks = bound.policy.definition.checks.iter().map(|check| {
        let observed = visible_receipt.and_then(|r| r.checks.iter()
            .find(|o| matched(check, o, &bound.policy.definition, &r.intent.source)));
        json!({"requirement":check,"status":if observed.is_some() { "passed" } else { "not_run" },"observation":observed})
    }).collect::<Vec<_>>();
    Ok(Some(
        json!({"profile":"project_ci_v1","policy":bound.policy.designation,
        "reference":bound.policy.definition.reference,"state":state,"reason":reason,
        "diagnostic":visible_receipt.and_then(|r| r.diagnostic),"checks":checks}),
    ))
}

pub fn require(db: &Connection, task: &str, source: &EvidenceSnapshot) -> CoreResult<()> {
    if status(db, task, source)?.is_some_and(|status| status["state"] != "qualified") {
        return refuse("release_qualification_required");
    }
    Ok(())
}
