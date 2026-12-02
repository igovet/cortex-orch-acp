//! Persistent, read-only desktop provider. The Python writer remains authoritative.
//! All facts in a reply are read in one SQLite snapshot on a blocking executor.
use crate::{
    error::refuse,
    events::{EventStream, StreamFrame, Subscription},
    CoreError, CoreResult, Store,
};
use rusqlite::{Connection, OptionalExtension, Params};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
};
use workspace_protocol::{
    core::{CoreCommand, CoreQuery, NativeBody, Protocol, Version},
    events::{DeltaBatch, DeltaOperation, EntityChange, EntityKind, PublicEntity, StreamKey},
    read::{FilesWait, QueryReply, ReadPage, ReadReply, TaskDescription, TaskProjection},
};

pub(super) fn row(db: &Connection, sql: &str, params: impl Params) -> CoreResult<Option<Value>> {
    let mut stmt = db.prepare(sql)?;
    let names = stmt
        .column_names()
        .map(|s| s.to_string())
        .collect::<Vec<_>>();
    Ok(stmt
        .query_row(params, |r| {
            let mut value = serde_json::Map::new();
            for (i, name) in names.iter().enumerate() {
                use rusqlite::types::ValueRef;
                value.insert(
                    name.clone(),
                    match r.get_ref(i)? {
                        ValueRef::Null => Value::Null,
                        ValueRef::Integer(n) => json!(n),
                        ValueRef::Real(n) => json!(n),
                        ValueRef::Text(s) => json!(String::from_utf8_lossy(s)),
                        ValueRef::Blob(_) => Value::Null,
                    },
                );
            }
            Ok(Value::Object(value))
        })
        .optional()?)
}
fn field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v[key].as_str()
}
fn ver(n: i64) -> CoreResult<Version> {
    Version::new(n).map_err(CoreError::Refused)
}
fn number(v: &Value, key: &str) -> i64 {
    v[key].as_i64().unwrap_or(0)
}
fn lifecycle(state: &str) -> (&'static str, &'static str) {
    match state {
        "CREATED" => ("planning", "starting"),
        "PLANNING" | "PLAN_READY" => ("planning", "running"),
        "EXECUTING" => ("execution", "running"),
        "REVIEWING" => ("review", "running"),
        "VERIFYING" => ("verification", "running"),
        "RECONCILING" | "ANSWER_READY" => ("finalizing", "running"),
        "WAITING_USER" => ("waiting", "waiting_user"),
        "RECOVERING" => ("recovery", "recovering"),
        "BLOCKED" => ("blocked", "blocked"),
        "FAILED" => ("failed", "failed"),
        "CANCELLED" => ("stopped", "stopped"),
        "COMPLETED" => ("result", "result"),
        "PAUSED" => ("paused", "paused"),
        _ => ("unknown", "unknown"),
    }
}

pub(crate) const CLOSE_UNCONFIRMED: &str = "tasks.close_unconfirmed";
pub(crate) const CLOSED_UNCONFIRMED: &str = "owner_closed_unconfirmed";
pub(crate) const CONTRADICTORY_EVIDENCE: &str = "contradictory_evidence";

// Internal request identities are not accepted as client request IDs. The receipt
// belongs to the Workspace task and execution pointer, not to a disputed runtime owner.
pub(crate) fn unconfirmed_close_key(
    db: &Connection,
    task: &str,
    execution: &str,
) -> CoreResult<String> {
    let generation: Option<i64> = db.query_row(
        "SELECT max(v.id) FROM workspace_executions e JOIN runtime_events v ON v.task_id=e.runtime_task_id
         WHERE e.execution_id=? AND e.task_id=? AND v.type='TASK_REOPENED'
         AND json_extract(v.payload_json,'$.origin')='owner_rework'",
        (execution, task), |r| r.get(0),
    )?;
    // The wire Identity allows any string up to 128 characters.
    let generation = generation.map(|id| id.to_string()).unwrap_or_default();
    Ok(format!("/close-unconfirmed/{task}/{generation:0>129}"))
}

pub(crate) fn unconfirmed_close_at(
    db: &Connection,
    project: &str,
    root: &str,
    id: &str,
    execution: &str,
) -> CoreResult<Option<String>> {
    let close = row(
        db,
        "SELECT json_extract(w.receipt_json,'$.closedAt') AS closed_at
         FROM workspace_requests w JOIN workspace_projects p USING(project_id)
         WHERE w.project_id=? AND p.project_root=? AND w.actor_id=p.activated_by
         AND w.request_id=? AND w.operation=?
         AND json_extract(w.receipt_json,'$.executionId')=?",
        (project, root, unconfirmed_close_key(db, id, execution)?, CLOSE_UNCONFIRMED, execution),
    )?;
    Ok(close.as_ref().and_then(|v| field(v, "closed_at")).map(str::to_owned))
}

pub fn task_records(
    db: &Connection,
    project: &str,
    root: &str,
    id: &str,
) -> CoreResult<Option<TaskProjection>> {
    task_with_disposition(db, project, root, id, true, false)
}

/// The bounded task detail and state reads include the waiting branches.
pub fn task_detail(
    db: &Connection,
    project: &str,
    root: &str,
    id: &str,
) -> CoreResult<Option<TaskProjection>> {
    task_with_disposition(db, project, root, id, true, true)
}

fn read_orchestration_waits(
    db: &Connection,
    task: &str,
    revision: i64,
) -> CoreResult<Vec<workspace_protocol::read::OrchestrationWait>> {
    use workspace_protocol::read::OrchestrationWait;
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    // A terminal task is historical evidence, not an actionable wait.  Guard
    // the whole reconstruction so a late event or an unfinished node cannot
    // leak a stale branch into the detail projection after settlement.
    let active: bool = db.query_row(
        "SELECT state NOT IN ('COMPLETED','FAILED','CANCELLED') FROM runtime_tasks WHERE task_id=? AND revision=?",
        (task, revision),
        |r| r.get(0),
    )?;
    if !active {
        return Ok(out);
    }
    let mut add = |node: Option<String>, assignment: Option<String>, rev: i64, reason: &str,
                   actor: &str, resume: &str, recheck_at: Option<String>| {
        // A wait names a branch of an accepted plan. Before the first plan revision there is none, and the wire
        // schema (`PositiveDecimal`) refuses revision 0: one such row would make the whole board read invalid.
        if rev < 1 {
            return;
        }
        let key = format!("{}|{}|{}", node.as_deref().unwrap_or(""), assignment.as_deref().unwrap_or(""), reason);
        if !seen.insert(key) {
            return;
        }
        out.push(OrchestrationWait {
            node,
            revision: ver(rev.max(0)).expect("nonnegative revision"),
            assignment_ref: assignment,
            reason: reason.into(),
            next_actor: actor.into(),
            resume_when: resume.into(),
            recheck_at,
        });
    };
    let mut stmt = db.prepare(
        "SELECT json_extract(e.payload_json,'$.node'),json_extract(e.payload_json,'$.assignment_ref')
         FROM runtime_events e JOIN runtime_nodes n ON n.task_id=e.task_id
          AND n.revision=?2 AND n.node_id=json_extract(e.payload_json,'$.node')
         WHERE e.task_id=?1 AND e.type='NATIVE_WRITE_CONFLICT_WAITING' AND n.status='pending'
         AND (json_extract(e.payload_json,'$.holder_task') IS NULL OR EXISTS (SELECT 1 FROM runtime_tasks h
           WHERE h.task_id=json_extract(e.payload_json,'$.holder_task') AND h.state NOT IN ('COMPLETED','FAILED','CANCELLED')))
         AND e.id>coalesce((SELECT max(p.id) FROM runtime_events p WHERE p.task_id=e.task_id
           AND ((p.type='PLAN_ACCEPTED' AND json_extract(p.payload_json,'$.revision')=?2)
             OR p.type='NATIVE_WRITE_CONFLICT_WAIT_ENDED')),0)
         ORDER BY e.id DESC",
    )?;
    for row in stmt.query_map((task, revision), |r| {
        Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?))
    })? {
        let (node, assignment) = row?;
        add(node, assignment, revision, "file_scope", "runtime", "file_holder_releases", None);
    }
    let mut stmt = db.prepare(
        "SELECT json_extract(e.payload_json,'$.node'),json_extract(e.payload_json,'$.assignment_ref')
         FROM runtime_events e JOIN runtime_nodes n ON n.task_id=e.task_id
          AND n.revision=?2 AND n.assignment_ref=json_extract(e.payload_json,'$.assignment_ref')
         WHERE e.task_id=?1 AND e.type='NATIVE_WORKER_CAPACITY_WAITING' AND n.status='running'
         AND NOT EXISTS(SELECT 1 FROM runtime_events x WHERE x.task_id=e.task_id AND x.id>e.id
           AND x.type='NATIVE_WORKER_CAPACITY_WAIT_ENDED'
           AND json_extract(x.payload_json,'$.assignment_ref')=json_extract(e.payload_json,'$.assignment_ref'))
         ORDER BY e.id DESC",
    )?;
    for row in stmt.query_map((task, revision), |r| {
        Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?))
    })? {
        let (node, assignment) = row?;
        add(node, assignment, revision, "engine_capacity", "runtime", "engine_slot_released", None);
    }
    for (node, assignment, reason) in resource_waits(db, task)? {
        let resume = if reason.starts_with("memory_") { "memory_recovers" } else { "resource_slot_released" };
        add(node, assignment, revision, &reason, "runtime", resume, None);
    }
    // A pending node whose predecessor is not complete is a real graph wait.
    // Keep the predecessor id in the reason so the detail view names the branch
    // that will release it. Independent ready/running nodes are never included.
    let mut stmt = db.prepare(
        "SELECT n.node_id,dep.value
         FROM runtime_nodes n JOIN runtime_tasks t ON t.task_id=n.task_id AND t.revision=n.revision
         JOIN json_each(n.dependencies_json) dep
         LEFT JOIN runtime_nodes p ON p.task_id=n.task_id AND p.revision=n.revision
           AND p.node_id=dep.value
         WHERE n.task_id=?1 AND n.revision=?2 AND n.status='pending'
           AND (p.node_id IS NULL OR p.status!='completed')
         ORDER BY n.rowid")?;
    for row in stmt.query_map((task, revision), |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })? {
        let (node, predecessor) = row?;
        add(Some(node), None, revision, &format!("dependency:{predecessor}"), "task", "dependency_completed", None);
    }
    // A handoff is an open, node-local runtime decision. It disappears after
    // the exact assignment is retried or after the task reaches a terminal state.
    let mut stmt = db.prepare(
        "SELECT json_extract(e.payload_json,'$.node'),json_extract(e.payload_json,'$.assignment_ref')
         FROM runtime_events e JOIN runtime_tasks t ON t.task_id=e.task_id
         JOIN runtime_nodes n ON n.task_id=e.task_id AND n.revision=t.revision
           AND n.node_id=json_extract(e.payload_json,'$.node')
           AND n.assignment_ref=json_extract(e.payload_json,'$.assignment_ref')
         WHERE e.task_id=?1 AND t.revision=?2 AND t.state='EXECUTING'
           AND e.type='HANDOFF_COORDINATOR_REQUIRED' AND n.status='failed'
           AND NOT EXISTS (SELECT 1 FROM runtime_events x WHERE x.task_id=e.task_id AND x.id>e.id
             AND x.type='ASSIGNMENT_RETRIED'
             AND json_extract(x.payload_json,'$.node')=json_extract(e.payload_json,'$.node')
             AND json_extract(x.payload_json,'$.revision')=?2)
           AND NOT EXISTS (SELECT 1 FROM runtime_events x WHERE x.task_id=e.task_id AND x.id>e.id
             AND x.type='HANDOFF_COORDINATOR_FALLBACK'
             AND json_extract(x.payload_json,'$.node')=json_extract(e.payload_json,'$.node')
             AND json_extract(x.payload_json,'$.revision')=?2
             AND json_extract(x.payload_json,'$.assignment_ref')=json_extract(e.payload_json,'$.assignment_ref'))
         ORDER BY e.id DESC")?;
    for row in stmt.query_map((task, revision), |r| {
        Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?))
    })? {
        let (node, assignment) = row?;
        add(node, assignment, revision, "handoff", "runtime", "coordinator_handoff", None);
    }
    let mut stmt = db.prepare(
        "SELECT json_extract(e.payload_json,'$.node'),json_extract(e.payload_json,'$.assignment_ref'),json_extract(e.payload_json,'$.reason')
         FROM runtime_events e
         WHERE e.task_id=?1 AND e.type='NATIVE_PROVIDER_ROUTE_WAITING'
         AND EXISTS (SELECT 1 FROM runtime_tasks t WHERE t.task_id=e.task_id AND
             (json_extract(e.payload_json,'$.revision') IS NULL OR json_extract(e.payload_json,'$.revision')=t.revision) AND
             EXISTS (SELECT 1 FROM task_owners o WHERE o.task_id=t.task_id AND
                 (json_extract(e.payload_json,'$.owner_epoch') IS NULL OR json_extract(e.payload_json,'$.owner_epoch')=o.epoch)))
         AND NOT EXISTS(SELECT 1 FROM runtime_events x WHERE x.task_id=e.task_id AND x.id>e.id
           AND x.type='NATIVE_PROVIDER_ROUTE_WAIT_ENDED' AND json_extract(x.payload_json,'$.wait_id')=json_extract(e.payload_json,'$.wait_id'))
         ORDER BY e.id DESC",
    )?;
    for row in stmt.query_map([task], |r| {
        Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?))
    })? {
        let (node, assignment, reason) = row?;
        add(node, assignment, revision, reason.as_deref().unwrap_or("provider_capacity"), "runtime", "provider_recheck", None);
    }
    for wait in crate::lifecycle::obstacles::open_actions(db, task)? {
        let node = wait["node"].as_str().map(str::to_owned);
        let assignment = wait["assignment_ref"].as_str().map(str::to_owned);
        add(node, assignment, wait["revision"].as_i64().unwrap_or(revision), wait["kind"].as_str().unwrap_or("owner_action"), "owner", "owner_action", None);
    }
    for wait in crate::lifecycle::obstacles::open_decisions(db, task)? {
        let node = wait["node"].as_str().map(str::to_owned);
        let assignment = wait["assignment_ref"].as_str().map(str::to_owned);
        add(node, assignment, wait["revision"].as_i64().unwrap_or(revision), "owner_decision", "owner", "owner_decision", None);
    }
    let mut stmt = db.prepare(
        "SELECT n.node_id,n.assignment_ref FROM pending_questions q
         LEFT JOIN runtime_nodes n ON n.task_id=q.task_id AND n.assignment_ref=q.assignment_ref
         WHERE q.task_id=?1 AND q.status='open' ORDER BY q.id",
    )?;
    for row in stmt.query_map([task], |r| {
        Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?))
    })? {
        let (node, assignment) = row?;
        add(node, assignment, revision, "owner_question", "owner", "owner_answer", None);
    }
    for wait in crate::lifecycle::obstacles::open_waits(db, task)? {
        if wait["revision"].as_i64().is_some_and(|wait_revision| wait_revision != revision) {
            continue;
        }
        let at = wait["next_check_at"].as_i64().and_then(|seconds| {
            chrono::DateTime::from_timestamp(seconds, 0).map(|d| d.to_rfc3339())
        });
        add(wait["node"].as_str().map(str::to_owned), None, wait["revision"].as_i64().unwrap_or(revision), "external_outage", "runtime", "external_recheck", at);
    }
    if !crate::lifecycle::automatic::unknown_effects(db, task)?.is_empty() {
        add(None, None, revision, "effect_uncertain", "runtime", "effect_settlement", None);
    }
    Ok(out)
}

pub(super) fn task(
    db: &Connection,
    project: &str,
    root: &str,
    id: &str,
) -> CoreResult<Option<TaskProjection>> {
    task_with_disposition(db, project, root, id, true, false)
}

/// The task as the Workspace window reads it: the board, the task pages and the live deltas.
/// The waiting branches (named wait, who acts, what resumes it) travel with the
/// listed task itself. A terminal task lists none, and the
/// task version moves with every event that opens or ends a wait, so a delta reaches the
/// window when its waits change.
pub(super) fn listed_task(
    db: &Connection,
    project: &str,
    root: &str,
    id: &str,
) -> CoreResult<Option<TaskProjection>> {
    task_with_disposition(db, project, root, id, true, true)
}

pub(crate) fn task_with_disposition(
    db: &Connection,
    project: &str,
    root: &str,
    id: &str,
    include_unconfirmed_close: bool,
    include_waits: bool,
) -> CoreResult<Option<TaskProjection>> {
    let Some(t) = row(
        db,
        "SELECT t.*, json_extract(o.options_json, '$.planningSprintId') AS planning_sprint_id
         FROM workspace_tasks t LEFT JOIN workspace_task_options o USING(task_id)
         WHERE t.project_id=? AND t.task_id=?",
        [project, id],
    )?
    else {
        return Ok(None);
    };
    let mut phase = "not_started";
    let mut state = "not_started";
    let mut runtime_state = None;
    let mut reason = None;
    let mut files_wait_context = None;
    let mut orchestration_waits = Vec::new();
    let mut at = field(&t, "created_at").map(str::to_owned);
    let mut warnings = Vec::new();
    let mut route = None;
    let mut automatic_continuation = None;
    let mut draft_binding = None;
    if let Some(execution) = field(&t, "execution_id") {
        phase = "unknown";
        state = "unknown";
        let e = row(
            db,
            "SELECT * FROM workspace_executions WHERE execution_id=? AND task_id=?",
            [execution, id],
        )?;
        if let Some(e) = e {
            let runtime = field(&e, "runtime_task_id").unwrap_or("");
            let r = row(db,"SELECT r.*,t.project_root FROM runtime_tasks r JOIN tasks t ON t.id=r.task_id WHERE r.task_id=?", [runtime])?;
            let session = row(
                db,
                "SELECT * FROM acp_host_sessions WHERE session_id=?",
                [field(&e, "acp_session_id").unwrap_or("")],
            )?;
            let owner = row(
                db,
                "SELECT epoch FROM task_owners WHERE task_id=?",
                [runtime],
            )?;
            let start = row(
                db,
                "SELECT state FROM workspace_starts WHERE execution_id=?",
                [execution],
            )?;
            let valid_binding = session.as_ref().is_some_and(|s| {
                field(s, "project_root") == Some(root) && field(s, "task_id") == Some(runtime)
            });
            let epoch = owner.as_ref().map(|o| number(o, "epoch")).unwrap_or(0);
            if valid_binding && epoch > 0 && epoch == number(&e, "owner_epoch") {
                if let Some(session_id) = field(&e, "acp_session_id") {
                    draft_binding = Some(workspace_protocol::read::DraftBinding {
                        runtime_task_id: runtime.to_owned(),
                        session_id: session_id.to_owned(),
                        owner_epoch: ver(epoch)?,
                    });
                }
            }
            if let Some(r) = &r {
                let raw = field(r, "state").unwrap_or("");
                let mapped = lifecycle(raw);
                let valid = valid_binding
                    && field(r, "project_root") == Some(root)
                    && epoch == number(&e, "owner_epoch")
                    && number(r, "revision") >= 0
                    && !(raw == "COMPLETED" && field(r, "blocker").is_some_and(|s| !s.is_empty()))
                    && !start
                        .as_ref()
                        .is_some_and(|s| field(s, "state") == Some("unknown"));
                if valid {
                    (phase, state) = mapped;
                    if include_waits {
                        orchestration_waits = read_orchestration_waits(db, runtime, number(r, "revision"))?;
                    }
                    automatic_continuation = crate::lifecycle::automatic::projection(db, runtime)?;
                    if let Some(value) = automatic_continuation.as_mut() {
                        automatic_facts(db, runtime, value)?;
                    }
                    if automatic_continuation
                        .as_ref()
                        .is_some_and(|v| v["pause"].is_object())
                    {
                        (phase, state) = ("paused", "paused");
                    }
                    // Close task commits the owner's cancellation at admission with this
                    // exact blocker; its finish receipt (and OWNER_TASK_RESOLVED) can still
                    // be refused while an engine exit is unconfirmed. The closed task is the
                    // owner's decision either way, never a run that is waiting for them.
                    // So is Finish chosen on the runtime's stop question (or "finish the
                    // task" given as its answer): `USER_FORCE_FINISHED` closes it as is.
                    if raw=="CANCELLED" && (matches!(field(r, "blocker"), Some("owner_resolved_without_certification" | "user_force_finished"))
                        || crate::workspace::control::owner_resolution_current(db, runtime)?) {
                        warnings.push("owner_resolved_without_certification".into());
                        if row(db, "SELECT 1 FROM runtime_events v WHERE v.task_id=? AND v.type='OWNER_TASK_RESOLVED'
                            AND json_extract(v.payload_json,'$.disposition')='external'
                            AND v.id>coalesce((SELECT max(id) FROM runtime_events WHERE task_id=v.task_id
                                AND type='TASK_REOPENED'),0) LIMIT 1", [runtime])?.is_some() {
                            warnings.push("owner_completed_externally".into());
                        }
                    }
                } else {
                    warnings.push("contradictory_evidence".into());
                }
                if mapped.0 != "unknown" {
                    runtime_state = Some(raw.to_owned());
                }
                at = field(r, "updated_at").map(str::to_owned);
                if state != "unknown" {
                    reason = row(
                        db,
                        "SELECT wait_reason FROM task_orchestration WHERE task_id=?",
                        [runtime],
                    )?
                    .and_then(|v| field(&v, "wait_reason").map(str::to_owned));
                    if let Some(pause) = automatic_continuation
                        .as_ref()
                        .and_then(|v| v["pause"]["reason"].as_str())
                    {
                        reason = Some(pause.to_owned());
                    }
                    if reason.is_none() && raw == "RECOVERING" {
                        reason = native_recovery_reason(db, runtime, r)?;
                        if reason.is_none() {
                            if let Some(hold) = native_exit_hold(db, runtime)? {
                                warnings.push(hold.into());
                                // A replan cancelled a live worker and waits for its session to stop:
                                // the same hold, named for the owner with the worker's role.
                                if hold == "process_exit_pending" {
                                    if let Some(roles) = cancelled_worker_stopping(db, runtime)? {
                                        warnings.push("cancelled_worker_stopping".into());
                                        reason = Some(format!("cancelled_worker_stopping:{roles}"));
                                    }
                                }
                            }
                        }
                    }
                    if raw == "PAUSED" {
                        if let Some((role, reference)) = crate::workspace::control::external_close_blocker(db, runtime)? {
                            warnings.push("external_close_waiting_for_exit".into());
                            reason = Some(reference.map_or(role.clone(), |reference| format!("{role} ({reference})")));
                        }
                    }
                    // A step queued behind a writer or the owner's Code edit
                    // waits visibly for the affected files; it is not stopped.
                    if matches!(raw, "EXECUTING" | "REVIEWING")
                        || (raw == "RECOVERING" && reason.as_deref() == Some("automatic_continuation_pending")) {
                        if reason.is_none() || reason.as_deref() == Some("automatic_continuation_pending") {
                            if let Some((message, context)) = files_wait(
                                db,
                                project,
                                runtime,
                                field(r, "project_root").unwrap_or(""),
                            )? {
                                reason = Some(message);
                                files_wait_context = context;
                                warnings.push("waiting_for_files".into());
                            }
                        }
                    }
                    if state != "paused" && valid && matches!(raw, "PLANNING" | "EXECUTING" | "REVIEWING" | "VERIFYING" | "RECONCILING") {
                        if let Some((_, _, code)) = resource_waits(db, runtime)?.into_iter().next() {
                            let (warning, message) = resource_notice(db, runtime, &code)?;
                            warnings.push(warning.into());
                            if reason.is_none() {
                                reason = Some(message.into());
                            }
                        }
                    }
                    if state != "paused" {
                        if let Some(wait) = provider_route_wait(db, runtime)? {
                            warnings.push("waiting_for_provider_capacity".into());
                            if reason.is_none() {
                                reason = Some(wait.into());
                            }
                        }
                    }
                    if matches!(raw, "EXECUTING" | "REVIEWING") {
                        if worker_capacity_wait(db, runtime)? {
                            warnings.push("waiting_for_engine_capacity".into());
                            if reason.is_none() {
                                reason = Some(engine_capacity_notice(db, runtime)?.into());
                            }
                        }
                    }
                }
            } else if valid_binding
                && epoch >= number(&e, "owner_epoch")
                && start
                    .as_ref()
                    .is_some_and(|s| matches!(field(s, "state"), Some("claimed" | "dispatched")))
            {
                let base = row(db, "SELECT project_root FROM tasks WHERE id=?", [runtime])?;
                if base
                    .as_ref()
                    .is_some_and(|v| field(v, "project_root") == Some(root))
                {
                    (phase, state) = ("planning", "starting");
                    if row(db,"SELECT task_id FROM task_stopped WHERE task_id=?", [runtime])?.is_some() {
                        (phase,state)=("stopped","stopped");
                    } else if let Some(notice)=row(db,"SELECT payload_json FROM task_events WHERE task_id=? AND event_type='progress' AND assignment_ref IS NULL AND json_valid(payload_json) AND json_extract(payload_json,'$.message_key') IN ('engine_retry.launch','engine_retry.gave_up','engine_retry.recovered') ORDER BY id DESC LIMIT 1", [runtime])? {
                        let value: Value=serde_json::from_str(field(&notice,"payload_json").unwrap_or("{}"))?;
                        match field(&value,"message_key") {
                            Some("engine_retry.launch") => warnings.push("engine_launch_retrying".into()),
                            Some("engine_retry.gave_up") => { (phase,state)=("blocked","blocked"); warnings.push("engine_launch_failed".into()); },
                            _ => (),
                        }
                        if !warnings.is_empty() { reason=field(&value,"note").map(|s|s.chars().take(1000).collect()); }
                    }
                }
            }
            route = observed_route(db, runtime)?;
            if let Some(effective) = fallback_route(db, runtime)? {
                route = Some(effective);
            }
        }
        if state == "unknown" && warnings.is_empty() {
            warnings.push("contradictory_evidence".into());
        }
        if let Some(closed_at) = if include_unconfirmed_close {
            unconfirmed_close_at(db, project, root, id, execution)?
        } else {
            None
        } {
            // Close the card, not a process we cannot safely identify.
            (phase, state) = ("unknown", "unknown");
            runtime_state = None;
            reason = None;
            files_wait_context = None;
            at = Some(closed_at);
            route = None;
            automatic_continuation = None;
            warnings = vec![CONTRADICTORY_EVIDENCE.into(), CLOSED_UNCONFIRMED.into()];
        }
    }
    let mut result = TaskProjection {
        task_id: id.into(),
        planning_sprint_id: field(&t, "planning_sprint_id").map(str::to_owned),
        description: field(&t, "description").unwrap_or("").into(),
        title: None,
        title_availability: "not_connected".into(),
        version: ver(number(&t, "version"))?,
        execution_id: field(&t, "execution_id").map(str::to_owned),
        draft_binding,
        phase: phase.into(),
        runtime_state,
        execution_state: state.into(),
        wait_reason: reason,
        orchestration_waits,
        files_wait: files_wait_context,
        last_confirmed_at: at,
        coordinator_route: route,
        automatic_continuation,
        warnings,
        description_availability: None,
        description_preview: None,
    };
    const TASK_ROW_BYTES: usize = 58_000;
    if result.description.len() > TASK_ROW_BYTES || serde_json::to_vec(&result)?.len() > TASK_ROW_BYTES {
        const PREVIEW_BYTES: usize = 160;
        let mut end = result.description.len().min(PREVIEW_BYTES);
        while !result.description.is_char_boundary(end) {
            end -= 1;
        }
        let preview = result.description[..end].to_owned();
        // Keep the editable field empty for clients that do not know about detail hydration.
        result.description = String::new();
        result.description_availability = Some("unavailable".into());
        result.warnings.push("description_unavailable:page_limit".into());
        if !preview.is_empty() {
            result.description_preview = Some(preview);
            if serde_json::to_vec(&result)?.len() > TASK_ROW_BYTES {
                result.description_preview = None;
            }
        }
    }
    Ok(Some(result))
}
/// The project's tasks whose runtime record is the owner's close as is (Finish on the
/// runtime's stop question, or a Close task whose saved disposition was not written),
/// with when the runtime last confirmed it in milliseconds. It is the same rule the task
/// projection applies (`owner_resolved_without_certification` on a bound, consistent
/// CANCELLED record), so the owner's records and the board can never disagree.
pub fn owner_closed(
    db: &Connection,
    project: &str,
    root: &str,
) -> CoreResult<Vec<(String, Option<i64>, bool)>> {
    let mut query = db.prepare(
        "SELECT t.task_id FROM workspace_tasks t
         JOIN workspace_executions e ON e.execution_id=t.execution_id AND e.task_id=t.task_id
         JOIN runtime_tasks r ON r.task_id=e.runtime_task_id
         WHERE t.project_id=? AND r.state='CANCELLED' ORDER BY t.sequence LIMIT 10001",
    )?;
    let ids = query
        .query_map([project], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    if ids.len() > 10000 {
        return Err(CoreError::Refused("machine_reply_too_large"));
    }
    let mut out = Vec::new();
    for id in ids {
        let Some(t) = task(db, project, root, &id)? else {
            continue;
        };
        if t.phase == "stopped"
            && t.runtime_state.as_deref() == Some("CANCELLED")
            && t.warnings
                .iter()
                .any(|w| w == "owner_resolved_without_certification")
            && !t.warnings.iter().any(|w| w == "contradictory_evidence")
        {
            let at = t
                .last_confirmed_at
                .as_deref()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|d| d.timestamp_millis());
            out.push((id, at, t.warnings.iter().any(|warning| warning == "owner_completed_externally")));
        }
    }
    Ok(out)
}
/// Resource waits are observational. Reject old owners, replaced claims and
/// stopped tasks even if a process died before recording the end of its wait.
type ResourceWait = (Option<String>, Option<String>, String);

fn resource_waits(db: &Connection, task: &str) -> CoreResult<Vec<ResourceWait>> {
    let mut statement = db.prepare(
        "SELECT n.node_id, n.assignment_ref, json_extract(e.payload_json,'$.reason') AS reason
         FROM runtime_events e JOIN runtime_tasks t USING(task_id)
         JOIN task_owners o ON o.task_id=t.task_id AND o.epoch=json_extract(e.payload_json,'$.owner_epoch')
         LEFT JOIN runtime_nodes n ON n.task_id=e.task_id AND n.revision=t.revision
           AND n.assignment_ref=json_extract(e.payload_json,'$.assignment_ref') AND n.status='running'
         WHERE e.task_id=? AND e.type='NATIVE_RESOURCE_WAITING'
           AND t.revision=json_extract(e.payload_json,'$.revision')
           AND t.state IN ('PLANNING','EXECUTING','REVIEWING','VERIFYING','RECONCILING')
           AND (json_extract(e.payload_json,'$.assignment_ref') IS NULL OR n.assignment_ref IS NOT NULL)
           AND NOT EXISTS(SELECT 1 FROM task_stopped s WHERE s.task_id=e.task_id)
           AND NOT EXISTS(SELECT 1 FROM runtime_events x WHERE x.task_id=e.task_id AND x.id>e.id
               AND x.type='NATIVE_RESOURCE_WAIT_ENDED'
               AND json_extract(x.payload_json,'$.wait_id')=json_extract(e.payload_json,'$.wait_id'))
           AND reason IN ('memory_critical','memory_headroom','heavy_command_slot','engine_start_slot')
         ORDER BY reason LIKE 'memory_%' DESC, e.id DESC LIMIT 32",
    )?;
    let rows = statement.query_map([task], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn resource_notice(db: &Connection, task: &str, code: &str) -> CoreResult<(&'static str, &'static str)> {
    let ru = crate::lifecycle::domain::task_language_tx(db, task)? == "ru";
    Ok(match (code, ru) {
        ("heavy_command_slot", false) => ("waiting_for_heavy_command_slot", "Waiting for another heavy command to finish"),
        ("heavy_command_slot", true) => ("waiting_for_heavy_command_slot", "Ожидаем завершения другой ресурсоёмкой команды"),
        ("engine_start_slot", false) => ("waiting_for_engine_start_slot", "Waiting for another engine to start"),
        ("engine_start_slot", true) => ("waiting_for_engine_start_slot", "Ожидаем запуска другого движка"),
        (_, false) => ("waiting_for_memory", "Waiting for memory"),
        (_, true) => ("waiting_for_memory", "Ожидаем освобождения памяти"),
    })
}

/// Observational only: an active native claim is waiting for its exact route.
pub fn provider_route_wait(db: &Connection, task: &str) -> CoreResult<Option<&'static str>> {
    let wait = row(db,
        "SELECT json_extract(e.payload_json,'$.reason') AS reason
         FROM runtime_events e JOIN runtime_tasks t USING(task_id)
         WHERE e.task_id=? AND e.type='NATIVE_PROVIDER_ROUTE_WAITING'
         AND EXISTS(SELECT 1 FROM task_owners o WHERE o.task_id=t.task_id
           AND o.epoch=json_extract(e.payload_json,'$.owner_epoch'))
         AND NOT EXISTS(SELECT 1 FROM task_stopped s WHERE s.task_id=e.task_id)
         AND ((json_extract(e.payload_json,'$.assignment_ref') IS NULL AND t.state IN ('PLANNING','RECONCILING'))
         OR EXISTS(SELECT 1 FROM runtime_nodes n WHERE n.task_id=t.task_id AND n.revision=t.revision
           AND n.assignment_ref=json_extract(e.payload_json,'$.assignment_ref') AND n.status='running'
           AND n.result_json IS NULL AND ((t.state='EXECUTING' AND n.stage='execution')
           OR (t.state='REVIEWING' AND n.stage='review'))))
         AND NOT EXISTS(SELECT 1 FROM runtime_events x WHERE x.task_id=e.task_id AND x.id>e.id
           AND x.type='NATIVE_PROVIDER_ROUTE_WAIT_ENDED'
           AND json_extract(x.payload_json,'$.wait_id')=json_extract(e.payload_json,'$.wait_id'))
         ORDER BY e.id DESC LIMIT 1", [task])?;
    let Some(reason) = wait.as_ref().and_then(|value| field(value, "reason")) else {
        return Ok(None);
    };
    let ru = crate::lifecycle::domain::task_language_tx(db, task)? == "ru";
    Ok(match (reason, ru) {
        ("provider_rate_limited", false) => Some("Waiting for the provider's rate limit to reset"),
        ("provider_rate_limited", true) => Some("Ожидаем сброса ограничения частоты запросов у провайдера"),
        ("provider_quota_limited", false) => Some("Waiting for the provider's usage quota to reset"),
        ("provider_quota_limited", true) => Some("Ожидаем сброса квоты использования у провайдера"),
        _ => None,
    })
}

fn engine_capacity_notice(db: &Connection, task: &str) -> CoreResult<&'static str> {
    Ok(if crate::lifecycle::domain::task_language_tx(db, task)? == "ru" {
        "Ожидаем свободного места для подключения к движку"
    } else {
        "Waiting for an engine connection slot"
    })
}

/// Observational only: the current claim of the active stage has an engine
/// capacity wait that has not ended (admission ends it in the reserving
/// transaction). This never changes task state or worker authority.
pub fn worker_capacity_wait(db: &Connection, task: &str) -> CoreResult<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM runtime_nodes n JOIN runtime_tasks t USING(task_id)
         JOIN runtime_events e ON e.task_id=n.task_id AND e.type='NATIVE_WORKER_CAPACITY_WAITING'
            AND json_extract(e.payload_json,'$.assignment_ref')=n.assignment_ref
         WHERE n.task_id=?1 AND n.revision=t.revision AND n.status='running' AND n.result_json IS NULL
         AND ((t.state='EXECUTING' AND n.stage='execution') OR (t.state='REVIEWING' AND n.stage='review'))
         AND NOT EXISTS(SELECT 1 FROM task_stopped WHERE task_id=n.task_id)
         AND NOT EXISTS(SELECT 1 FROM runtime_events x WHERE x.task_id=n.task_id AND x.id>e.id
            AND x.type='NATIVE_WORKER_CAPACITY_WAIT_ENDED' AND json_extract(x.payload_json,'$.assignment_ref')=n.assignment_ref))",
        [task],
        |r| r.get(0),
    )?)
}

/// Native hosts never write task_orchestration. A recovery with a recorded
/// blocker states its reason; one whose owned processes all settled is an
/// ended turn waiting for the owner. Anything else stays unconfirmed.
/// The recorded wait of a ready step for another unfinished task's files, as one
/// sentence naming that task and the files, while no later plan, owner message or
/// claimed step has ended it.
fn files_wait(
    db: &Connection,
    project: &str,
    runtime: &str,
    root: &str,
) -> CoreResult<Option<(String, Option<FilesWait>)>> {
    // A historical wait can survive a policy change or the end of its writer.
    // In review, only a live checkout conflict can still justify showing it.
    let reviewing: bool = db.query_row(
        "SELECT state='REVIEWING' FROM runtime_tasks WHERE task_id=?",
        [runtime],
        |r| r.get(0),
    )?;
    let review_holder = if reviewing {
        let Some(wait) = crate::scheduler::policy::review_writer_tx(db, runtime)? else {
            return Ok(None);
        };
        wait["holder_task"].as_str().map(str::to_owned)
    } else {
        None
    };
    let recorded_owner_wait: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM runtime_events e WHERE e.task_id=?1
           AND e.type='NATIVE_WRITE_CONFLICT_WAITING'
           AND json_extract(e.payload_json,'$.reason')='owner_file_lease_held'
           AND e.id>coalesce((SELECT max(id) FROM runtime_events WHERE task_id=?1 AND type IN
               ('PLAN_ACCEPTED','USER_STEERING','USER_ANSWER_RECEIVED','ASSIGNMENT_CREATED','NATIVE_WRITE_CONFLICT_WAIT_ENDED')),0))",
        [runtime],
        |r| r.get(0),
    )?;
    if recorded_owner_wait {
        // The event establishes that the step waited; it is not evidence that
        // the lease is still active. Recheck its current scope and deadline.
        if let Some(wait) = crate::scheduler::policy::write_conflict(db, runtime)?
            .filter(|w| w["reason"] == "owner_file_lease_held")
        {
            let ru = crate::lifecycle::domain::task_language_tx(db, runtime)? == "ru";
            let message = match (wait["paths"][0].as_str(), ru) {
                (Some(path), true) => format!("Ожидаем, пока вы закончите редактировать {path} в Code"),
                (Some(path), false) => format!("Waiting for you to finish editing {path} in Code"),
                (None, true) => "Ожидаем, пока вы освободите файл в Code".into(),
                (None, false) => "Waiting for you to release the file in Code".into(),
            };
            return Ok(Some((message, None)));
        }
    }
    let Some(w) = row(
        db,
        "SELECT json_extract(e.payload_json,'$.paths') AS paths,
            json_extract(e.payload_json,'$.holder_node') AS holder_node,
            json_extract(e.payload_json,'$.holder_assignment') AS holder_assignment,
            h.task_id AS runtime_holder,
            (SELECT d.task_id FROM workspace_tasks d JOIN workspace_executions x USING(task_id)
             WHERE x.runtime_task_id=h.task_id AND d.project_id=?2 AND d.execution_id=x.execution_id) AS workspace_holder,
            coalesce((SELECT d.description FROM workspace_tasks d JOIN workspace_executions x USING(task_id) WHERE x.runtime_task_id=h.task_id),h.goal) AS title
         FROM runtime_events e JOIN runtime_tasks h ON h.task_id=json_extract(e.payload_json,'$.holder_task')
         WHERE e.task_id=?1 AND e.type='NATIVE_WRITE_CONFLICT_WAITING' AND h.state NOT IN ('COMPLETED','CANCELLED','FAILED')
         AND (?3 IS NULL OR (h.task_id=?3 AND json_extract(e.payload_json,'$.node')='review'))
         AND e.id>coalesce((SELECT max(id) FROM runtime_events WHERE task_id=?1 AND type IN
            ('PLAN_ACCEPTED','USER_STEERING','USER_ANSWER_RECEIVED','ASSIGNMENT_CREATED','NATIVE_WRITE_CONFLICT_WAIT_ENDED')),0)
         ORDER BY e.id DESC LIMIT 1",
        (runtime, project, review_holder),
    )?
    else {
        return Ok(None);
    };
    if let Some(node) = field(&w, "holder_node") {
        // New events name the reservation, so an open record cannot keep
        // naming a departed worker until the next driver poll.
        let current = crate::scheduler::policy::write_conflict(db, runtime)?;
        if current.as_ref().is_none_or(|current| {
            current["holder_task"].as_str() != field(&w, "runtime_holder")
                || current["holder_node"].as_str() != Some(node)
                || current["holder_assignment"].as_str() != field(&w, "holder_assignment")
        }) {
            return Ok(None);
        }
    }
    let first = field(&w, "title")
        .unwrap_or("")
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let title: String = if first.chars().count() > 60 {
        format!("{}…", first.chars().take(60).collect::<String>())
    } else {
        first.to_owned()
    };
    let paths: Vec<String> = serde_json::from_str::<Value>(field(&w, "paths").unwrap_or("[]"))
        .ok()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_str)
        .map(|p| {
            p.strip_prefix(root)
                .map(|s| s.trim_start_matches('/'))
                .unwrap_or(p)
                .to_owned()
        })
        .collect();
    let ru = crate::lifecycle::domain::task_language_tx(db, runtime)? == "ru";
    let shown = paths.len().min(3);
    let files = paths[..shown].join(", ");
    let more = paths.len() - shown;
    // Workspace inserts this fragment into its own English sentence.
    let release_target = if files.is_empty() {
        "the files this step needs".into()
    } else if more > 0 {
        format!("{files} and {more} more")
    } else {
        files.clone()
    };
    let node = field(&w, "holder_node").filter(|s| !s.is_empty());
    let message = if ru {
        let target = if files.is_empty() {
            "файлы, нужные на этом шаге".into()
        } else if more > 0 {
            format!("{files} и ещё {more}")
        } else {
            files
        };
        let detail = node.map_or_else(String::new, |node| format!(" (шаг {node})"));
        format!("Ожидаем, пока задача «{title}» освободит {target}{detail}")
    } else {
        let detail = node.map_or_else(String::new, |node| format!(" (step {node})"));
        format!("Waiting for the task “{title}” to release {release_target}{detail}")
    };
    let context = field(&w, "workspace_holder").map(|holder| FilesWait {
        holder_task_id: holder.into(),
        release_target: node.map_or(release_target.clone(), |node| format!("{release_target} (step {node})")),
    });
    Ok(Some((message, context)))
}
fn native_recovery_reason(db: &Connection, runtime: &str, r: &Value) -> CoreResult<Option<String>> {
    let native = row(
        db,
        "SELECT 1 AS native FROM runtime_events WHERE task_id=? AND type IN ('TASK_CREATED','NATIVE_TASK_ADOPTED')
         AND json_extract(payload_json,'$.execution_host')='rust' LIMIT 1",
        [runtime],
    )?
    .is_some();
    if !native {
        return Ok(None);
    }
    if let Some(blocker) = field(r, "blocker").filter(|b| !b.is_empty()) {
        return Ok(Some(blocker.chars().take(1000).collect()));
    }
    let live = row(
        db,
        "SELECT 1 AS live WHERE EXISTS(SELECT 1 FROM delegation_provisioning WHERE task_id=?1 AND status!='terminated')
         OR EXISTS(SELECT 1 FROM capacity_reservations WHERE task_id=?1 AND state!='released')",
        [runtime],
    )?
    .is_some();
    Ok((!live).then(|| "turn_interrupted".to_owned()))
}
/// Why a native recovery without a recorded reason is still not an ended turn: some
/// owned process of the task is not confirmed gone. The task stays unconfirmed; this
/// only names which of two observable cases holds, so the owner is never left without
/// a way out:
///
/// - `process_exit_pending`: a session is still being stopped (its provisioning or
///   reservation is still live). Its shutdown observation settles it, and the settled
///   reservation republishes the task, so the runtime decides by itself.
/// - `process_exit_unconfirmed`: every remaining row is this host's own recorded
///   unconfirmed exit (`ambiguous`). The running service re-checks it on its
///   scheduler passes with startup recovery's process evidence, and a settlement
///   republishes the task. While that evidence stays inconclusive only the owner can
///   end the task (Close as is, which replays nothing).
fn native_exit_hold(db: &Connection, runtime: &str) -> CoreResult<Option<&'static str>> {
    let native = row(
        db,
        "SELECT 1 AS native FROM runtime_events WHERE task_id=? AND type IN ('TASK_CREATED','NATIVE_TASK_ADOPTED')
         AND json_extract(payload_json,'$.execution_host')='rust' LIMIT 1",
        [runtime],
    )?
    .is_some();
    if !native {
        return Ok(None);
    }
    let Some(held) = row(
        db,
        "SELECT EXISTS(SELECT 1 FROM delegation_provisioning WHERE task_id=?1 AND status NOT IN ('terminated','ambiguous'))
            OR EXISTS(SELECT 1 FROM capacity_reservations WHERE task_id=?1 AND state NOT IN ('released','ambiguous')) AS live,
         EXISTS(SELECT 1 FROM delegation_provisioning WHERE task_id=?1 AND status!='terminated')
            OR EXISTS(SELECT 1 FROM capacity_reservations WHERE task_id=?1 AND state!='released') AS held",
        [runtime],
    )?
    else {
        return Ok(None);
    };
    Ok(
        match (number(&held, "held") != 0, number(&held, "live") != 0) {
            (false, _) => None,
            (true, true) => Some("process_exit_pending"),
            (true, false) => Some("process_exit_unconfirmed"),
        },
    )
}
/// The roles (comma-separated, `worker-` dropped) of the workers a replan cancelled whose
/// sessions are still being stopped: the newest `LIVE_ASSIGNMENTS_CANCELLED` for replanning
/// that no `LIVE_CANCELLATIONS_SETTLED` covers yet, with a provisioning or reservation of one
/// of its assignments still live. Presentation only: the hold itself stays
/// `process_exit_pending`, and the runtime settles it by itself.
fn cancelled_worker_stopping(db: &Connection, runtime: &str) -> CoreResult<Option<String>> {
    let Some(cancel) = row(
        db,
        "SELECT payload_json FROM runtime_events c WHERE c.task_id=?1 AND c.type='LIVE_ASSIGNMENTS_CANCELLED'
            AND json_valid(c.payload_json) AND json_extract(c.payload_json,'$.reason')='replanning'
            AND NOT EXISTS(SELECT 1 FROM runtime_events s WHERE s.task_id=?1 AND s.type='LIVE_CANCELLATIONS_SETTLED'
                AND s.id>c.id AND coalesce(json_extract(s.payload_json,'$.through'),s.id)>=c.id)
         ORDER BY c.id DESC LIMIT 1",
        [runtime],
    )?
    else {
        return Ok(None);
    };
    let roles = row(
        db,
        "SELECT group_concat(role, ',') AS roles FROM (SELECT DISTINCT
            CASE WHEN p.role_id LIKE 'worker-%' THEN substr(p.role_id, 8) ELSE p.role_id END AS role
         FROM json_each(?2, '$.assignment_refs') j
         JOIN delegation_provisioning p ON p.task_id=?1 AND p.idempotency_key=j.value
         WHERE p.status NOT IN ('terminated','ambiguous')
            OR EXISTS(SELECT 1 FROM capacity_reservations r WHERE r.task_id=?1 AND r.assignment_ref=j.value
                AND r.state NOT IN ('released','ambiguous'))
         ORDER BY role)",
        rusqlite::params![runtime, field(&cancel, "payload_json").unwrap_or("{}")],
    )?;
    Ok(roles
        .as_ref()
        .and_then(|r| field(r, "roles"))
        .filter(|r| !r.is_empty())
        .map(|r| r.chars().take(200).collect()))
}
/// Owner-facing facts beside the automatic continuation projection, from recorded events
/// only; nothing here decides or holds anything:
/// - `spentOn`: the stop reasons of the continuations counted against the current budget
///   (since the owner last renewed it, or the task was reopened), most frequent first.
/// - `reviewDeadEnd`: an item that the reviewer reported it cannot reach with its tools
///   (`tool_unavailable`) in at least two dead-end reviews since the budget was renewed, the task
///   resumed or reopened, while the newest dead end still names it (`repeated_review_dead_end`,
///   the same rule that moves the continuation to the `reassign` rung). Items compare by their
///   name before any detail.
fn automatic_facts(db: &Connection, runtime: &str, value: &mut Value) -> CoreResult<()> {
    let since: i64 = db.query_row(
        "SELECT coalesce(max(id),0) FROM runtime_events WHERE task_id=?
         AND type IN ('AUTOMATIC_CAP_RENEWED','TASK_REOPENED')",
        [runtime],
        |r| r.get(0),
    )?;
    let spent = db
        .prepare(
            "SELECT json_extract(payload_json,'$.reason'),count(*) FROM runtime_events
             WHERE task_id=? AND type='AUTOMATIC_CONTINUATION' AND id>? AND json_valid(payload_json)
             AND json_type(payload_json,'$.reason')='text' GROUP BY 1 ORDER BY 2 DESC,min(id) LIMIT 8",
        )?
        .query_map((runtime, since), |r| {
            Ok(json!({"reason":r.get::<_, String>(0)?,"count":r.get::<_, i64>(1)?}))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if !spent.is_empty() {
        value["spentOn"] = json!(spent);
    }
    // The same rule the runtime uses to change approach (one definition).
    if let Some((item, count)) = crate::lifecycle::automatic::repeated_review_dead_end(db, runtime)?
    {
        value["reviewDeadEnd"] = json!({"item":item,"count":count});
    }
    Ok(())
}
/// The route a task actually runs on after its stored choice stopped being allowed
/// (`NATIVE_ROUTE_FALLBACK`), unless the owner chose again since.
fn fallback_route(
    db: &Connection,
    runtime: &str,
) -> CoreResult<Option<workspace_protocol::read::RouteLabel>> {
    let Some(r) = row(db, "SELECT payload_json,id FROM runtime_events WHERE task_id=?1 AND type='NATIVE_ROUTE_FALLBACK' \
        AND id>coalesce((SELECT max(id) FROM runtime_events WHERE task_id=?1 AND type='NATIVE_TASK_SETTINGS' \
        AND json_extract(payload_json,'$.settings.model') IS NOT NULL AND json_extract(payload_json,'$.settings.model')!=''),0) \
        ORDER BY id DESC LIMIT 1", [runtime])? else { return Ok(None) };
    let payload: Value = serde_json::from_str(field(&r, "payload_json").unwrap_or("{}")).unwrap_or(json!({}));
    let Some(model) = payload["to"]["model"].as_str().filter(|m| !m.is_empty()) else { return Ok(None) };
    let effort = match payload["to"]["parameters"]["thought_level"].as_str().unwrap_or("") {
        "engine_default" | "" => String::new(),
        "low" => "Low".into(),
        "medium" => "Medium".into(),
        "high" => "High".into(),
        "xhigh" => "Extra high".into(),
        "minimal" => "Minimal".into(),
        "max" => "Max".into(),
        "none" => "None".into(),
        s => s.replace('_', " "),
    };
    Ok(Some(workspace_protocol::read::RouteLabel { model: model.to_owned(), effort }))
}
fn observed_route(
    db: &Connection,
    runtime: &str,
) -> CoreResult<Option<workspace_protocol::read::RouteLabel>> {
    let Some(c)=row(db,"SELECT c.*,x.route_model FROM configuration_revisions c JOIN configuration_route_extras x ON x.revision_id=c.id AND x.task_id=c.task_id WHERE c.task_id=? AND c.state='active' AND c.confirmation_evidence_ref IS NOT NULL ORDER BY c.revision DESC LIMIT 1", [runtime])? else {return Ok(None);};
    if field(&c, "confirmation_evidence_ref").is_none_or(str::is_empty) {
        return Ok(None);
    }
    if row(db,"SELECT 1 FROM configuration_revisions WHERE task_id=? AND revision>? AND state IN ('pending_next_use','indeterminate') LIMIT 1", rusqlite::params![runtime,number(&c,"revision")])?.is_some() {return Ok(None);}
    let current = row(
        db,
        "SELECT coordinator_attempt_ref FROM task_orchestration WHERE task_id=?",
        [runtime],
    )?;
    let audit = if let Some(attempt) = current
        .as_ref()
        .and_then(|v| field(v, "coordinator_attempt_ref"))
        .filter(|s| !s.is_empty())
    {
        let a=row(db,"SELECT * FROM attempt_route_audit WHERE task_id=? AND attempt_id=? ORDER BY recorded_at DESC,rowid DESC LIMIT 1", [runtime,attempt])?;
        if !a.as_ref().is_some_and(|a| {
            field(a, "model") == field(&c, "route_model")
                && field(a, "engine") == field(&c, "route_engine")
                && field(a, "connection_id") == field(&c, "route_connection_id")
                && field(a, "config_revision_id") == field(&c, "id")
        }) {
            return Ok(None);
        }
        a
    } else {
        row(db,"SELECT * FROM attempt_route_audit WHERE task_id=? AND role='coordinator' AND config_revision_id=? AND model=? ORDER BY recorded_at DESC,rowid DESC LIMIT 1", [runtime,field(&c,"id").unwrap_or(""),field(&c,"route_model").unwrap_or("")])?
    };
    let Some(model) = field(&c, "route_model").filter(|s| !s.is_empty() && *s != "unknown") else {
        return Ok(None);
    };
    let detail: Value = serde_json::from_str(
        audit
            .as_ref()
            .and_then(|a| field(a, "decision_detail_json"))
            .unwrap_or("{}"),
    )
    .unwrap_or(json!({}));
    let parameters: Value =
        serde_json::from_str(field(&c, "parameters").unwrap_or("{}")).unwrap_or(json!({}));
    let effort = ["effort", "reasoning_effort", "thought_level"]
        .iter()
        .find_map(|k| field(&parameters, k).filter(|s| !s.is_empty()))
        .unwrap_or("");
    let effort = match effort {
        "engine_default" => "".into(),
        "low" => "Low".into(),
        "medium" => "Medium".into(),
        "high" => "High".into(),
        "xhigh" => "Extra high".into(),
        "minimal" => "Minimal".into(),
        "max" => "Max".into(),
        "none" => "None".into(),
        s => s.replace('_', " "),
    };
    Ok(Some(workspace_protocol::read::RouteLabel {
        model: field(&detail, "model_name")
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or(format!("{model} (alias)")),
        effort,
    }))
}

struct Model {
    stream: EventStream,
    versions: BTreeMap<String, Version>,
    project_version: Version,
    history_heads: Vec<workspace_protocol::read::HistoryHead>,
}
pub struct ProjectionReader {
    store: Store,
    project: String,
    actor: String,
    model: Mutex<Model>,
}

pub struct HistoryFollowRead {
    pub generation: String,
    pub through: Version,
    pub page: workspace_protocol::read::ReadPage<workspace_protocol::read::HistoryRow>,
    pub decisions: Option<Value>,
}
impl ProjectionReader {
    pub fn stream_position(&self) -> CoreResult<(String, Version)> {
        let model = self.model.lock().map_err(|_| CoreError::Refused("storage_unavailable"))?;
        Ok((model.stream.generation().into(), model.stream.high_watermark()))
    }

    pub fn follow_history(
        &self,
        request: &workspace_protocol::read::HistoryFollowRequest,
        previous_decision: Option<&str>,
    ) -> CoreResult<HistoryFollowRead> {
        request.validate().map_err(CoreError::Refused)?;
        if request.project_id != self.project {
            return refuse("invalid_project");
        }
        let (generation, published) = self.stream_position()?;
        if request.generation.as_ref().is_some_and(|expected| expected != &generation) {
            return refuse("history_reset");
        }
        let root = self.store.key().checkout_root().to_string_lossy();
        self.store.read_transaction(|db| {
            project_row(db, &self.project, &self.actor, &root)?;
            let (through, floor) = position(db, &self.project)?;
            if published < floor || published > through {
                return refuse("history_reset");
            }
            let exact = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM workspace_tasks
                  WHERE project_id=? AND task_id=? AND execution_id=?)",
                (&self.project, &request.task_id, &request.execution_id),
                |row| row.get::<_, bool>(0),
            )?;
            if !exact {
                return refuse("native_execution_binding_invalid");
            }
            let selector = workspace_protocol::core::Page {
                target: request.task_id.clone(),
                cursor: request.cursor.clone(),
                limit: request.limit,
            };
            let mut page = if selector.cursor.is_some() {
                history::page(db, &self.project, &selector)?
            } else {
                history::earlier(db, &self.project, &selector)?
            };
            if page.next_cursor.is_some() || page.tail_cursor.is_none() {
                return refuse("history_follow_backlog");
            }
            let (revision, decisions) = crate::workspace::control::history_follow_decisions(
                db, &root, &self.project, &self.actor, &request.task_id, &request.execution_id,
                through, previous_decision,
            )?;
            page.decision_revision = Some(revision);
            let value = serde_json::to_value(&page)?;
            workspace_protocol::validate("HistoryPage", &value)
                .map_err(|_| CoreError::Refused("invalid_history_page"))?;
            Ok(HistoryFollowRead { generation, through, page, decisions })
        })
    }
    pub fn new(store: Store, project: String, actor: String) -> CoreResult<Self> {
        let (high, versions) = store.read(|db| {
            project_row(
                db,
                &project,
                &actor,
                store.key().checkout_root().to_str().unwrap_or(""),
            )?;
            let (high, _) = position(db, &project)?;
            let versions = db
                .prepare("SELECT task_id,version FROM workspace_tasks WHERE project_id=?")?
                .query_map([&project], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .map(|(id, v)| Ok((id, ver(v)?)))
                .collect::<CoreResult<_>>()?;
            Ok((high, versions))
        })?;
        Ok(Self {
            store,
            project: project.clone(),
            actor,
            model: Mutex::new(Model {
                stream: EventStream::new(
                    StreamKey::Project {
                        project_id: project,
                    },
                    high,
                ),
                versions,
                project_version: ver(0)?,
                history_heads: Vec::new(),
            }),
        })
    }
    pub fn query(&self, query: CoreQuery) -> CoreResult<ReadReply> {
        query.validate_body().map_err(CoreError::Refused)?;
        // Serialize stream publication and snapshot creation: neither can race past the other's watermark.
        let mut model = self
            .model
            .lock()
            .map_err(|_| CoreError::Refused("storage_unavailable"))?;
        self.poll_model(&mut model)?;
        let generation = model.stream.generation().to_owned();
        self.store.read_transaction(|db| {
            let p=project_row(db,&self.project,&self.actor,self.store.key().checkout_root().to_str().unwrap_or(""))?;
            let (high,_)=position(db,&self.project)?;
            if high!=model.stream.high_watermark() {return refuse("snapshot_expired");}
            let version=ver(number(&p,"version"))?;
            let data=match query {
                CoreQuery::TasksBoard(target)=>{
                    if target.id!=self.project {return refuse("invalid_project");}
                    let ids=db.prepare("SELECT task_id FROM workspace_tasks WHERE project_id=? ORDER BY sequence LIMIT 1001")?
                        .query_map([&self.project],|r|r.get::<_,String>(0))?.collect::<Result<Vec<_>,_>>()?;
                    if ids.len()>1000 {return refuse("board_too_large");}
                    let items=ids.iter().map(|id|listed_task(db,&self.project,self.store.key().checkout_root().to_str().unwrap_or(""),id)?
                        .ok_or(CoreError::Refused("snapshot_expired"))).collect::<CoreResult<Vec<_>>>()?;
                    QueryReply::Board(ReadPage {items,next_cursor:None,high_watermark:high,tail_cursor:None,prev_cursor:None,decision_revision:None})
                },
                CoreQuery::ProjectSnapshot(page)|CoreQuery::TasksPage(page)=>{
                    if page.target!=self.project {return refuse("invalid_project");}
                    let binding=crate::digest(serde_json::to_string(&json!([generation,self.project,version,high,page.limit]))?.as_bytes());
                    let after=parse_cursor(page.cursor.as_deref(),"nt2",&binding)?;
                    let rows=db.prepare("SELECT sequence,task_id FROM workspace_tasks WHERE project_id=? AND sequence>? ORDER BY sequence LIMIT ?")?
                        .query_map(rusqlite::params![self.project,after,page.limit+1],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?)))?
                        .collect::<Result<Vec<_>,_>>()?;
                    let mut items=Vec::new(); let mut consumed=after; let mut bytes=0;
                    for (seq,id) in rows.iter().take(page.limit as usize) {
                        let t=listed_task(db,&self.project,self.store.key().checkout_root().to_str().unwrap_or(""),id)?.ok_or(CoreError::Refused("snapshot_expired"))?;
                        let size=serde_json::to_vec(&t)?.len()+1;
                        if !items.is_empty() && bytes+size>58_000 {break;}
                        bytes+=size;
                        items.push(t); consumed=*seq;
                    }
                    let next_cursor=if rows.len()>items.len(){Some(format!("nt2.{binding}.{consumed}"))}else{None};
                    QueryReply::Tasks(ReadPage {items,next_cursor,high_watermark:high,tail_cursor:None,prev_cursor:None,decision_revision:None})
                },
                CoreQuery::TaskGet(t)=>{
                    let value=task_detail(db,&self.project,self.store.key().checkout_root().to_str().unwrap_or(""),&t.id)?.ok_or(CoreError::Refused("not_found"))?;
                    QueryReply::Task(value)
                },
                CoreQuery::TaskDescription(t) => {
                    let (description, version) = db.query_row(
                        "SELECT description, version FROM workspace_tasks WHERE project_id=? AND task_id=?",
                        (&self.project, &t.id),
                        |row| Ok((row.get(0)?, row.get::<_, i64>(1)?)),
                    ).optional()?.ok_or(CoreError::Refused("not_found"))?;
                    QueryReply::TaskDescription(TaskDescription { task_id: t.id, version: ver(version)?, description })
                },
                CoreQuery::TaskState(t)=>QueryReply::State(task_detail(db,&self.project,self.store.key().checkout_root().to_str().unwrap_or(""),&t.id)?.ok_or(CoreError::Refused("not_found"))?),
                op @ (CoreQuery::History(_) | CoreQuery::HistoryEarlier(_)) => {
                    let (mut page, target) = match op {
                        CoreQuery::History(p) => (history::page(db, &self.project, &p)?, p.target),
                        CoreQuery::HistoryEarlier(p) => (history::earlier(db, &self.project, &p)?, p.target),
                        _ => unreachable!(),
                    };
                    page.decision_revision = crate::workspace::control::history_decision_revision(
                        db, &self.store.key().checkout_root().to_string_lossy(), &self.project, &self.actor, &target,
                    )?;
                    QueryReply::History(page)
                },
                _=>return refuse("unsupported_operation"),
            };
            let reply=ReadReply {protocol:Protocol::default(),generation,project_id:self.project.clone(),version,high_watermark:high,data};
            reply.validate().map_err(CoreError::Refused)?; Ok(reply)
        })
    }
    pub fn subscribe(&self, generation: &str, after: Version) -> CoreResult<Subscription> {
        let mut model = self
            .model
            .lock()
            .map_err(|_| CoreError::Refused("storage_unavailable"))?;
        Ok(model.stream.subscribe(generation, after))
    }
    pub fn poll(&self) -> CoreResult<()> {
        let mut model = self
            .model
            .lock()
            .map_err(|_| CoreError::Refused("storage_unavailable"))?;
        self.poll_model(&mut model)
    }
    /// Only the latest batch can carry the optional metadata captured in its
    /// own SQLite snapshot. A queued older batch falls back to ordinary reads.
    pub fn history_heads(
        &self,
        generation: &str,
        through: Version,
    ) -> Vec<workspace_protocol::read::HistoryHead> {
        self.model.lock().ok().filter(|model| {
            model.stream.generation() == generation && model.stream.high_watermark() == through
        }).map(|model| model.history_heads.clone()).unwrap_or_default()
    }
    fn poll_model(&self, model: &mut Model) -> CoreResult<()> {
        let after = model.stream.high_watermark();
        #[cfg(feature = "test-observations")]
        let mut timings = crate::test_observations::observing(Some(self.store.key().checkout_root()))
            .then(Vec::new);
        let (high,changes,history_heads)=self.store.read(|db| {
            project_row(db,&self.project,&self.actor,self.store.key().checkout_root().to_str().unwrap_or(""))?;
            let (high,floor)=position(db,&self.project)?;
            if after<floor || after>high {return refuse("resync_required");}
            if high==after {return Ok((high,Vec::new(),Vec::new()));}
            let entries=db.prepare("SELECT sequence,entity_id,kind FROM workspace_outbox WHERE project_id=? AND sequence>? ORDER BY sequence LIMIT 10001")?
                .query_map(rusqlite::params![self.project,after.get()],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)))?
                .collect::<Result<Vec<_>,_>>()?;
            if entries.len()>10000 || entries.first().map(|r|r.0)!=Some(after.get()+1) || entries.last().map(|r|r.0)!=Some(high.get()) || entries.windows(2).any(|w| w[1].0!=w[0].0+1) {return refuse("resync_required");}
            let ids=entries.iter().filter(|r|r.2=="task").map(|r|r.1.clone()).collect::<BTreeSet<_>>();
            let mut changes=Vec::new();
            for id in ids {
                #[cfg(feature = "test-observations")]
                let started = timings.as_ref().map(|_| std::time::Instant::now());
                let base_version=model.versions.get(&id).copied().unwrap_or(ver(0)?);
                let current=listed_task(db,&self.project,self.store.key().checkout_root().to_str().unwrap_or(""),&id)?;
                let (new_version,operation)=match current {
                    Some(t) if t.version>base_version=>(t.version,DeltaOperation::Upsert(PublicEntity::TaskProjection(t))),
                    Some(_)=>continue,
                    None=>(ver(base_version.get().checked_add(1).ok_or(CoreError::Refused("resync_required"))?)?,DeltaOperation::Remove),
                };
                changes.push(EntityChange {kind:EntityKind::Task,id,base_version,new_version,operation});
                #[cfg(feature = "test-observations")]
                if let (Some(timings), Some(started)) = (&mut timings, started) {
                    timings.push(started.elapsed());
                }
            }
            if changes.is_empty() {
                #[cfg(feature = "test-observations")]
                let started = timings.as_ref().map(|_| std::time::Instant::now());
                changes.push(EntityChange {kind:EntityKind::Project,id:self.project.clone(),base_version:model.project_version,new_version:high,operation:DeltaOperation::Invalidate});
                #[cfg(feature = "test-observations")]
                if let (Some(timings), Some(started)) = (&mut timings, started) {
                    timings.push(started.elapsed());
                }
            }
            let head_ids = changes.iter().filter_map(|change| match &change.operation {
                DeltaOperation::Upsert(PublicEntity::TaskProjection(task))
                    if task.execution_id.is_some() && task.phase != "unknown" => Some(change.id.as_str()),
                _ => None,
            }).take(workspace_protocol::read::HISTORY_HEAD_LIMIT + 1).collect::<Vec<_>>();
            // A missing optimization hint never prevents the durable delta
            // or changes what it authorizes.
            let history_heads = history::heads(db, &self.project, self.store.key().checkout_root().to_str().unwrap_or(""), &head_ids)
                .unwrap_or_default();
            Ok((high,changes,history_heads))
        })?;
        if high == after {
            return Ok(());
        }
        let batch = DeltaBatch {
            generation: model.stream.generation().into(),
            stream_key: StreamKey::Project {
                project_id: self.project.clone(),
            },
            from_sequence: ver(after.get() + 1)?,
            through_sequence: high,
            changes,
        };
        model.stream.publish(batch.clone())?;
        model.history_heads = history_heads;
        #[cfg(feature = "test-observations")]
        if let Some(timings) = timings {
            use crate::test_observations::{record, Batch, Change, Observation};
            record(Observation::Projection {
                batch: Batch {
                    project: self.project.clone(),
                    generation: batch.generation.clone(),
                    from: batch.from_sequence.get(),
                    through: batch.through_sequence.get(),
                },
                depth: (high.get() - after.get()) as usize,
                changes: batch
                    .changes
                    .iter()
                    .zip(timings)
                    .map(|(change, duration)| {
                        let kind = if change.kind == EntityKind::Task { "task" } else { "project" };
                        (Change {
                            kind: kind.into(),
                            id: change.id.clone(),
                            version: change.new_version.get(),
                        }, duration)
                    })
                    .collect(),
            });
        }
        for c in batch.changes {
            if c.kind == EntityKind::Task {
                model.versions.insert(c.id, c.new_version);
            } else if c.kind == EntityKind::Project {
                model.project_version = c.new_version;
            }
        }
        Ok(())
    }
    pub fn drain(subscription: &Subscription) -> Vec<StreamFrame> {
        std::iter::from_fn(|| subscription.next()).collect()
    }
}
impl crate::ports::CoreMachinePort for ProjectionReader {
    fn query(&self, q: CoreQuery) -> CoreResult<ReadReply> {
        self.query(q)
    }
    fn command(&self, _: CoreCommand) -> CoreResult<workspace_protocol::core::MutationReceipt> {
        refuse("read_only_provider")
    }
}
fn project_row(db: &Connection, project: &str, actor: &str, root: &str) -> CoreResult<Value> {
    let p = row(
        db,
        "SELECT * FROM workspace_projects WHERE project_id=?",
        [project],
    )?
    .ok_or(CoreError::Refused("project_inactive"))?;
    if field(&p, "project_root") != Some(root) || field(&p, "activated_by") != Some(actor) {
        return refuse("unauthorized");
    }
    Ok(p)
}
fn position(db: &Connection, project: &str) -> CoreResult<(Version, Version)> {
    let p = row(
        db,
        "SELECT high_watermark,retained_floor FROM workspace_outbox_state WHERE project_id=?",
        [project],
    )?;
    Ok(match p {
        Some(p) => (
            ver(number(&p, "high_watermark"))?,
            ver(number(&p, "retained_floor"))?,
        ),
        None => (ver(0)?, ver(0)?),
    })
}
pub(super) fn parse_cursor(cursor: Option<&str>, prefix: &str, binding: &str) -> CoreResult<i64> {
    let Some(cursor) = cursor else {
        return Ok(0);
    };
    let fields: Vec<_> = cursor.split('.').collect();
    if fields.len() != 3 || fields[0] != prefix || fields[1] != binding {
        return refuse("snapshot_expired");
    }
    let value = fields[2]
        .parse::<i64>()
        .map_err(|_| CoreError::Refused("invalid_cursor"))?;
    if value < 0 || value.to_string() != fields[2] {
        return refuse("invalid_cursor");
    }
    Ok(value)
}
mod history;
pub use history::{is_legacy_language_notice, retained_command_text, tool_step, tool_step_from};

#[cfg(test)]
mod latency_diagnostic {
    use super::*;
    #[test]
    #[ignore = "explicit read-only measurement of an authorized database copy"]
    fn copied_store_board_and_eager_history() {
        let path = std::env::var("CORTEX_BENCH_COPY").expect("authorized copy path required");
        let db =
            Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        db.pragma_update(None, "query_only", "ON").unwrap();
        let (project, root): (String, String) = db
            .query_row(
                "SELECT project_id,project_root FROM workspace_projects LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let ids = db
            .prepare("SELECT task_id FROM workspace_tasks WHERE project_id=? ORDER BY sequence")
            .unwrap()
            .query_map([&project], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let start = std::time::Instant::now();
        let items = ids
            .iter()
            .map(|id| task(&db, &project, &root, id).unwrap().unwrap())
            .collect::<Vec<_>>();
        let board = start.elapsed();
        let bytes = serde_json::to_vec(&items).unwrap().len();
        let mut pages = 0;
        let mut rows = 0;
        for t in items.iter().filter(|t| t.execution_id.is_some()) {
            let mut cursor = None;
            loop {
                let p = history::page(
                    &db,
                    &project,
                    &workspace_protocol::core::Page {
                        target: t.task_id.clone(),
                        cursor,
                        limit: 100,
                    },
                )
                .unwrap();
                pages += 1;
                rows += p.items.len();
                cursor = p.next_cursor;
                if cursor.is_none() {
                    break;
                }
                assert!(pages < 10000);
            }
        }
        eprintln!("copied_store tasks={} bytes={} board_ms={:.3} eager_board_plus_history_ms={:.3} history_pages={} visible_history_rows={}",
            items.len(),bytes,board.as_secs_f64()*1000.,start.elapsed().as_secs_f64()*1000.,pages,rows);
    }
}
#[cfg(test)]
mod files_wait_tests {
    use crate::{lifecycle, store::Store};
    use serde_json::json;
    #[test]
    fn projected_capacity_notices_follow_the_task_language() {
        let root = std::env::temp_dir().join(format!("capacity-language-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let store = Store::open(
            crate::ProjectKey::new(&root, crate::StoreChannel::Dev).unwrap(),
            crate::OpenMode::Initialize,
        ).unwrap();
        lifecycle::TaskMachine::new(&store).create("t", "g", "o").unwrap();
        store.write(|db| {
            db.execute("UPDATE runtime_tasks SET state='PLANNING' WHERE task_id='t'", [])?;
            for (language, engine, rate, quota) in [
                (
                    "en", "Waiting for an engine connection slot",
                    "Waiting for the provider's rate limit to reset", "Waiting for the provider's usage quota to reset",
                ),
                (
                    "ru", "Ожидаем свободного места для подключения к движку",
                    "Ожидаем сброса ограничения частоты запросов у провайдера", "Ожидаем сброса квоты использования у провайдера",
                ),
            ] {
                lifecycle::event_tx(db, "t", "NATIVE_TASK_SETTINGS", json!({"settings":{"language":language}}))?;
                assert_eq!(super::engine_capacity_notice(db, "t")?, engine);
                for (code, expected) in [("provider_rate_limited", rate), ("provider_quota_limited", quota)] {
                    lifecycle::event_tx(db, "t", "NATIVE_PROVIDER_ROUTE_WAITING",
                        json!({"reason":code,"owner_epoch":1,"wait_id":format!("{language}:{code}")}))?;
                    assert_eq!(super::provider_route_wait(db, "t")?, Some(expected));
                }
            }
            Ok(())
        }).unwrap();
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn recovering_file_wait_projection_clears_and_can_open_again() {
        let root = std::env::temp_dir().join(format!("recovering-files-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let store = Store::open(crate::ProjectKey::new(&root, crate::StoreChannel::Dev).unwrap(), crate::OpenMode::Initialize).unwrap();
        let machine = lifecycle::TaskMachine::new(&store);
        machine.create("t", "Work", "owner").unwrap();
        machine.create("h", "Holding", "owner").unwrap();
        let base = root.to_str().unwrap();
        store.write(|db| {
            db.execute("INSERT INTO workspace_projects VALUES ('p',?,'owner','now',1)", [base])?;
            db.execute("INSERT INTO acp_host_sessions VALUES ('s',?,'t','{}','{}','[]','now',NULL)", [base])?;
            db.execute("INSERT INTO workspace_tasks(task_id,project_id,description,execution_id,created_at) VALUES ('card','p','Work','e','now')", [])?;
            db.execute("INSERT INTO workspace_executions VALUES ('e','card','t','s',1,1,'now')", [])?;
            db.execute("UPDATE runtime_tasks SET state='RECOVERING',blocker='automatic_continuation_pending',revision=1 WHERE task_id='t'", [])?;
            lifecycle::event_tx(db, "t", "NATIVE_TASK_ADOPTED", json!({"execution_host":"rust"}))?;
            db.execute("UPDATE runtime_tasks SET state='EXECUTING',revision=1 WHERE task_id='h'", [])?;
            db.execute("INSERT INTO runtime_nodes VALUES ('t',1,'n','worker-backend-dev','Work','[]','[]','execution','pending',NULL,NULL)", [])?;
            let waiting = |db: &rusqlite::Connection| lifecycle::event_tx(db, "t", "NATIVE_WRITE_CONFLICT_WAITING", json!({"node":"n","holder_task":"h","paths":["a.rs"]}));
            waiting(db)?;
            let read = |db: &rusqlite::Connection| super::task(db, "p", base, "card").map(|v| v.unwrap());
            assert!(read(db)?.warnings.iter().any(|w| w == "waiting_for_files"));
            assert!(super::read_orchestration_waits(db, "t", 1)?.iter().any(|w| w.reason == "file_scope"));
            lifecycle::event_tx(db, "t", "NATIVE_WRITE_CONFLICT_WAIT_ENDED", json!({}))?;
            assert!(!read(db)?.warnings.iter().any(|w| w == "waiting_for_files"));
            assert!(!super::read_orchestration_waits(db, "t", 1)?.iter().any(|w| w.reason == "file_scope"));
            waiting(db)?;
            assert!(read(db)?.warnings.iter().any(|w| w == "waiting_for_files"));
            db.execute("UPDATE runtime_tasks SET blocker='turn_interrupted' WHERE task_id='t'", [])?;
            assert!(!read(db)?.warnings.iter().any(|w| w == "waiting_for_files"));
            Ok(())
        }).unwrap();
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// A step queued behind another unfinished task's files reads as waiting for that
    /// task by name, until the holder finishes or this task claims a step.
    #[test]
    fn a_step_queued_behind_another_tasks_files_names_the_holder() {
        let root = std::env::temp_dir().join(format!("files-wait-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let store = Store::open(
            crate::ProjectKey::new(&root, crate::StoreChannel::Dev).unwrap(),
            crate::OpenMode::Initialize,
        )
        .unwrap();
        let machine = lifecycle::TaskMachine::new(&store);
        machine.create("t", "g", "o").unwrap();
        machine
            .create("h", "Format all tests\nwith the new style", "o")
            .unwrap();
        let base = root.to_string_lossy().into_owned();
        store
            .write(|db| {
                db.execute("UPDATE runtime_tasks SET state='EXECUTING',revision=1", [])?;
                lifecycle::event_tx(db, "t", "ASSIGNMENT_CREATED", json!({}))?;
                lifecycle::event_tx(
                    db,
                    "t",
                    "NATIVE_WRITE_CONFLICT_WAITING",
                    json!({"node":"reset","holder_task":"h","paths":[format!("{base}/test/a.js")]}),
                )?;
                let fallback = super::files_wait(db, "p", "t", &base)?.unwrap();
                assert_eq!(
                    fallback.0,
                    "Waiting for the task “Format all tests” to release test/a.js",
                );
                assert!(fallback.1.is_none());
                db.execute("INSERT INTO task_language VALUES ('t','ru')", [])?;
                assert_eq!(
                    super::files_wait(db, "p", "t", &base)?.unwrap().0,
                    "Ожидаем, пока задача «Format all tests» освободит test/a.js",
                );
                db.execute("UPDATE task_language SET language='en' WHERE task_id='t'", [])?;
                db.execute(
                    "INSERT INTO workspace_projects VALUES ('p',?1,'owner','now',1)",
                    [&base],
                )?;
                db.execute(
                    "INSERT INTO workspace_tasks(task_id,project_id,description,execution_id,created_at)
                     VALUES ('holder-card','p','Description differs from title','holder-run','now')",
                    [],
                )?;
                db.execute(
                    "INSERT INTO workspace_executions VALUES ('holder-run','holder-card','h','s',1,1,'now')",
                    [],
                )?;
                let (message, context) = super::files_wait(db, "p", "t", &base)?.unwrap();
                assert_eq!(
                    message,
                    "Waiting for the task “Description differs from title” to release test/a.js",
                );
                assert_eq!(
                    context,
                    Some(super::FilesWait {
                        holder_task_id: "holder-card".into(),
                        release_target: "test/a.js".into(),
                    }),
                );
                assert!(super::files_wait(db, "other", "t", &base)?.unwrap().1.is_none());
                for (paths, english, russian) in [
                    (
                        ["a.rs", "b.rs", "c.rs", "d.rs", "e.rs"].as_slice(),
                        "a.rs, b.rs, c.rs and 2 more",
                        "a.rs, b.rs, c.rs и ещё 2",
                    ),
                    (&[], "the files this step needs", "файлы, нужные на этом шаге"),
                ] {
                    lifecycle::event_tx(
                        db,
                        "t",
                        "NATIVE_WRITE_CONFLICT_WAITING",
                        json!({"node":"reset","holder_task":"h","paths":paths}),
                    )?;
                    for (language, expected_message) in [
                        (
                            "ru",
                            format!("Ожидаем, пока задача «Description differs from title» освободит {russian}"),
                        ),
                        (
                            "en",
                            format!("Waiting for the task “Description differs from title” to release {english}"),
                        ),
                    ] {
                        db.execute("UPDATE task_language SET language=?1 WHERE task_id='t'", [language])?;
                        let (message, context) = super::files_wait(db, "p", "t", &base)?.unwrap();
                        assert_eq!(message, expected_message);
                        assert_eq!(context.unwrap().release_target, english);
                    }
                }
                db.execute(
                    "UPDATE runtime_tasks SET state='COMPLETED' WHERE task_id='h'",
                    [],
                )?;
                assert_eq!(super::files_wait(db, "p", "t", &base)?, None);
                db.execute(
                    "UPDATE runtime_tasks SET state='EXECUTING' WHERE task_id='h'",
                    [],
                )?;
                lifecycle::event_tx(db, "t", "ASSIGNMENT_CREATED", json!({}))?;
                assert_eq!(super::files_wait(db, "p", "t", &base)?, None);
                Ok(())
            })
            .unwrap();
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_sprint_plan_review_does_not_project_a_stale_writer_wait() {
        let root = std::env::temp_dir().join(format!("plan-review-wait-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let store = Store::open(
            crate::ProjectKey::new(&root, crate::StoreChannel::Dev).unwrap(),
            crate::OpenMode::Initialize,
        ).unwrap();
        let machine = lifecycle::TaskMachine::new(&store);
        machine.create("t", "Plan", "o").unwrap();
        machine.create("h", "Write docs", "o").unwrap();
        store.write(|db| {
            db.execute("UPDATE runtime_tasks SET state='REVIEWING',revision=1 WHERE task_id='t'", [])?;
            db.execute("UPDATE runtime_tasks SET state='EXECUTING',revision=1 WHERE task_id='h'", [])?;
            db.execute("INSERT INTO runtime_nodes VALUES ('t',1,'_plan_review_1','worker-code-reviewer','Review','[]','[\"**\"]','review','pending',NULL,NULL)", [])?;
            db.execute("INSERT INTO runtime_nodes VALUES ('h',1,'write','worker-backend-dev','Write','[]','[\"docs/\"]','execution','running','writer',NULL)", [])?;
            lifecycle::event_tx(db, "t", "NATIVE_WRITE_CONFLICT_WAITING",
                json!({"node":"review","holder_task":"h","paths":[root.join("docs")]}))?;
            assert_eq!(super::files_wait(db, "p", "t", root.to_str().unwrap())?, None);

            // The same retained wait is still visible for a change review while the writer is live.
            db.execute("UPDATE runtime_nodes SET node_id='_review_1' WHERE task_id='t'", [])?;
            lifecycle::event_tx(db, "t", "NATIVE_PROJECT_WRITTEN", json!({"path":"src/lib.rs"}))?;
            assert!(super::files_wait(db, "p", "t", root.to_str().unwrap())?.is_some());
            Ok(())
        }).unwrap();
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_owner_file_wait_is_named_only_while_the_lease_is_live() {
        use crate::store::owner_file_leases as leases;
        let root = std::env::temp_dir().join(format!("owner-file-wait-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let store = Store::open(
            crate::ProjectKey::new(&root, crate::StoreChannel::Dev).unwrap(),
            crate::OpenMode::Initialize,
        ).unwrap();
        lifecycle::TaskMachine::new(&store).create("t", "g", "o").unwrap();
        let checkout = leases::Checkout::identify(&root).unwrap();
        let path = leases::RelativePath::new("file.txt").unwrap();
        let epoch = leases::EditorEpoch::new();
        let editor = leases::Editor { epoch: &epoch, session: "fixture-owner" };
        store.write(|db| {
            leases::activate_editor_tx(db, &epoch)?;
            let token = leases::acquire_tx(db, editor, &checkout, &path)?;
            db.execute("UPDATE runtime_tasks SET state='EXECUTING',revision=1", [])?;
            db.execute("INSERT INTO runtime_nodes VALUES ('t',1,'write','worker-backend-dev','Write','[]','[\"file.txt\"]','execution','pending',NULL,NULL)", [])?;
            lifecycle::event_tx(db, "t", "NATIVE_WRITE_CONFLICT_WAITING",
                json!({"node":"write","reason":"owner_file_lease_held","paths":["file.txt"]}))?;
            let root = root.to_str().unwrap();
            let wait = super::files_wait(db, "p", "t", root)?.unwrap();
            assert_eq!(wait.0, "Waiting for you to finish editing file.txt in Code");
            assert!(wait.1.is_none());
            db.execute("INSERT INTO task_language VALUES ('t','ru')", [])?;
            assert_eq!(
                super::files_wait(db, "p", "t", root)?.unwrap().0,
                "Ожидаем, пока вы закончите редактировать file.txt в Code",
            );
            leases::release_tx(db, editor, &checkout, &path, token.expose())?;
            assert_eq!(super::files_wait(db, "p", "t", root)?, None);
            leases::acquire_tx(db, editor, &checkout, &path)?;
            db.execute("UPDATE code_owner_file_leases SET expires_at=0", [])?;
            assert_eq!(super::files_wait(db, "p", "t", root)?, None);
            Ok(())
        }).unwrap();
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// A claimed worker waiting for an engine connection slot reads as waiting only
    /// while its latest wait is open, its claim is current and the stage is active;
    /// a later wait of the same claim is visible again.
    #[test]
    fn a_worker_waiting_for_an_engine_slot_is_visible_only_while_its_wait_is_open() {
        let root = std::env::temp_dir().join(format!("capacity-wait-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let store = Store::open(
            crate::ProjectKey::new(&root, crate::StoreChannel::Dev).unwrap(),
            crate::OpenMode::Initialize,
        )
        .unwrap();
        lifecycle::TaskMachine::new(&store).create("t", "g", "o").unwrap();
        store
            .write(|db| {
                db.execute("UPDATE runtime_tasks SET state='EXECUTING',revision=1", [])?;
                db.execute("INSERT INTO runtime_nodes VALUES ('t',1,'n','worker-backend-dev','Work','[]','[]','execution','running','a1',NULL)", [])?;
                let wait = |db: &rusqlite::Connection| super::worker_capacity_wait(db, "t");
                assert!(!wait(db)?);
                let event = |db: &rusqlite::Connection, kind: &str, assignment: &str| {
                    lifecycle::event_tx(db, "t", kind, json!({"assignment_ref":assignment}))
                };
                event(db, "NATIVE_WORKER_CAPACITY_WAITING", "a1")?;
                assert!(wait(db)?);
                // Another claim's end does not close this one.
                event(db, "NATIVE_WORKER_CAPACITY_WAIT_ENDED", "a0")?;
                assert!(wait(db)?);
                db.execute("UPDATE runtime_tasks SET state='PAUSED'", [])?;
                assert!(!wait(db)?);
                db.execute("UPDATE runtime_tasks SET state='EXECUTING'", [])?;
                event(db, "NATIVE_WORKER_CAPACITY_WAIT_ENDED", "a1")?;
                assert!(!wait(db)?);
                event(db, "NATIVE_WORKER_CAPACITY_WAITING", "a1")?;
                assert!(wait(db)?);
                // A replaced claim (new assignment) no longer reads as waiting.
                db.execute("UPDATE runtime_nodes SET assignment_ref='a2'", [])?;
                assert!(!wait(db)?);
                Ok(())
            })
            .unwrap();
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod fallback_route_tests {
    use super::*;

    #[test]
    fn the_effective_route_after_a_fallback_replaces_the_stale_choice_until_the_owner_chooses_again() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE runtime_events(id INTEGER PRIMARY KEY,task_id TEXT,type TEXT,payload_json TEXT);").unwrap();
        let add = |kind: &str, payload: Value| {
            db.execute("INSERT INTO runtime_events(task_id,type,payload_json) VALUES ('t',?,?)", [kind, &payload.to_string()]).unwrap();
        };
        add("NATIVE_TASK_SETTINGS", json!({"settings":{"model":"xr_removed","effort":"high"}}));
        assert_eq!(fallback_route(&db, "t").unwrap(), None);
        add("NATIVE_ROUTE_FALLBACK", json!({"to":{"model":"Opus","parameters":{"thought_level":"high"}}}));
        let label = fallback_route(&db, "t").unwrap().unwrap();
        assert_eq!((label.model.as_str(), label.effort.as_str()), ("Opus", "High"));
        add("NATIVE_TASK_SETTINGS", json!({"settings":{"model":"xr_new","effort":"low"}}));
        assert_eq!(fallback_route(&db, "t").unwrap(), None);
    }
}

#[cfg(test)]
mod orchestration_wait_tests {
    use super::*;

    #[test]
    fn assignment_waits_keep_node_scope_and_external_recheck_after_restart() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE runtime_events(id INTEGER PRIMARY KEY AUTOINCREMENT,task_id TEXT,type TEXT,payload_json TEXT);
             CREATE TABLE runtime_nodes(task_id TEXT,revision INTEGER,node_id TEXT,assignment_ref TEXT,status TEXT,dependencies_json TEXT DEFAULT '[]');
             CREATE TABLE runtime_tasks(task_id TEXT,revision INTEGER,state TEXT);
             CREATE TABLE task_owners(task_id TEXT,epoch INTEGER);
             CREATE TABLE task_stopped(task_id TEXT);
             CREATE TABLE pending_questions(id TEXT,task_id TEXT,assignment_ref TEXT,dedup_key TEXT,status TEXT);
             CREATE TABLE runtime_requests(task_id TEXT,request_key TEXT,operation TEXT,result_json TEXT);
             INSERT INTO runtime_tasks VALUES ('t',2,'EXECUTING');
             INSERT INTO runtime_nodes VALUES ('t',2,'a','asg-a','running','[]');
             INSERT INTO runtime_nodes VALUES ('t',2,'b','asg-b','running','[]');
             INSERT INTO runtime_events(task_id,type,payload_json) VALUES
               ('t','PLAN_ACCEPTED','{\"revision\":2}'),
               ('t','NATIVE_WORKER_CAPACITY_WAITING','{\"node\":\"a\",\"assignment_ref\":\"asg-a\"}'),
               ('t','EXTERNAL_WAIT_STARTED','{\"id\":\"ew-1\",\"node\":\"b\",\"revision\":2,\"next_check_at\":4102444800}');",
        ).unwrap();
        let waits = read_orchestration_waits(&db, "t", 2).unwrap();
        assert_eq!(waits.len(), 2);
        assert_eq!(waits[0].node.as_deref(), Some("a"));
        assert_eq!(waits[0].resume_when, "engine_slot_released");
        assert_eq!(waits[1].node.as_deref(), Some("b"));
        assert_eq!(waits[1].resume_when, "external_recheck");
        assert!(waits[1].recheck_at.as_deref().is_some_and(|at| at.starts_with("2100-01-01")));
    }

    #[test]
    fn host_memory_admission_waits_match_the_current_owner_and_assignment() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE runtime_events(id INTEGER PRIMARY KEY AUTOINCREMENT,task_id TEXT,type TEXT,payload_json TEXT);
             CREATE TABLE runtime_nodes(task_id TEXT,revision INTEGER,node_id TEXT,assignment_ref TEXT,status TEXT);
             CREATE TABLE runtime_tasks(task_id TEXT,revision INTEGER,state TEXT);
             CREATE TABLE task_owners(task_id TEXT,epoch INTEGER);
             CREATE TABLE task_stopped(task_id TEXT);
             INSERT INTO runtime_tasks VALUES ('t',2,'EXECUTING');
             INSERT INTO task_owners VALUES ('t',7);
             INSERT INTO runtime_nodes VALUES ('t',2,'compile','a','running');
             INSERT INTO runtime_events(task_id,type,payload_json) VALUES
              ('t','NATIVE_RESOURCE_WAITING','{\"wait_id\":\"w\",\"revision\":2,\"owner_epoch\":7,\"assignment_ref\":\"a\",\"reason\":\"memory_critical\"}'),
              ('t','NATIVE_RESOURCE_WAITING','{\"wait_id\":\"other\",\"revision\":2,\"owner_epoch\":6,\"assignment_ref\":null,\"reason\":\"memory_headroom\"}');",
        ).unwrap();
        assert_eq!(resource_waits(&db, "t").unwrap(), [(Some("compile".into()), Some("a".into()), "memory_critical".into())]);
        db.execute("INSERT INTO task_stopped VALUES ('t')", []).unwrap();
        assert!(resource_waits(&db, "t").unwrap().is_empty());
        db.execute("DELETE FROM task_stopped", []).unwrap();
        db.execute("UPDATE runtime_nodes SET assignment_ref='replacement'", []).unwrap();
        assert!(resource_waits(&db, "t").unwrap().is_empty());
        db.execute("UPDATE runtime_nodes SET assignment_ref='a'", []).unwrap();
        db.execute("INSERT INTO runtime_events(task_id,type,payload_json) VALUES ('t','NATIVE_RESOURCE_WAIT_ENDED','{\"wait_id\":\"w\"}')", []).unwrap();
        assert!(resource_waits(&db, "t").unwrap().is_empty());
    }

    /// The board and the task pages now carry the waits of every listed task. A task still planning (plan
    /// revision 0) with an open owner question must list none: its revision would be 0, which the wire schema
    /// refuses, and one refused task fails the read of the whole board.
    #[test]
    fn a_task_before_its_first_plan_revision_lists_no_waits() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE runtime_events(id INTEGER PRIMARY KEY AUTOINCREMENT,task_id TEXT,type TEXT,payload_json TEXT);
             CREATE TABLE runtime_nodes(task_id TEXT,revision INTEGER,node_id TEXT,assignment_ref TEXT,status TEXT,dependencies_json TEXT DEFAULT '[]');
             CREATE TABLE runtime_tasks(task_id TEXT,revision INTEGER,state TEXT);
             CREATE TABLE task_owners(task_id TEXT,epoch INTEGER);
             CREATE TABLE task_stopped(task_id TEXT);
             CREATE TABLE pending_questions(id TEXT,task_id TEXT,assignment_ref TEXT,dedup_key TEXT,status TEXT);
             CREATE TABLE runtime_requests(task_id TEXT,request_key TEXT,operation TEXT,result_json TEXT);
             INSERT INTO runtime_tasks VALUES ('t',0,'PLANNING');
             INSERT INTO pending_questions VALUES ('q','t',NULL,'k','open');",
        ).unwrap();
        assert!(read_orchestration_waits(&db, "t", 0).unwrap().is_empty());
        // The same question after the first plan revision is an ordinary owner wait.
        db.execute("UPDATE runtime_tasks SET revision=1 WHERE task_id='t'", []).unwrap();
        let waits = read_orchestration_waits(&db, "t", 1).unwrap();
        assert_eq!(waits.len(), 1);
        assert_eq!((waits[0].reason.as_str(), waits[0].next_actor.as_str()), ("owner_question", "owner"));
    }

    #[test]
    fn unscheduled_waits_have_no_recheck_time_and_disappear_when_resolved() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE runtime_events(id INTEGER PRIMARY KEY AUTOINCREMENT,task_id TEXT,type TEXT,payload_json TEXT);
             CREATE TABLE runtime_nodes(task_id TEXT,revision INTEGER,node_id TEXT,assignment_ref TEXT,status TEXT,dependencies_json TEXT DEFAULT '[]');
             CREATE TABLE runtime_tasks(task_id TEXT,revision INTEGER,state TEXT);
             CREATE TABLE task_owners(task_id TEXT,epoch INTEGER);
             CREATE TABLE task_stopped(task_id TEXT);
             CREATE TABLE pending_questions(id TEXT,task_id TEXT,assignment_ref TEXT,dedup_key TEXT,status TEXT);
             CREATE TABLE runtime_requests(task_id TEXT,request_key TEXT,operation TEXT,result_json TEXT);
             INSERT INTO runtime_tasks VALUES ('t',2,'EXECUTING');
             INSERT INTO runtime_nodes VALUES ('t',2,'a','asg-a','running','[]');
             INSERT INTO runtime_events(task_id,type,payload_json) VALUES
               ('t','NATIVE_WORKER_CAPACITY_WAITING','{\"node\":\"a\",\"assignment_ref\":\"asg-a\"}');",
        ).unwrap();
        // A fresh read of the same rows is what a restarted service performs.
        for _ in 0..2 {
            let waits = read_orchestration_waits(&db, "t", 2).unwrap();
            assert_eq!(waits.len(), 1);
            assert_eq!(waits[0].reason, "engine_capacity");
            assert_eq!(waits[0].resume_when, "engine_slot_released");
            assert!(waits[0].recheck_at.is_none(), "no next-check time unless one is scheduled");
        }
        db.execute("INSERT INTO runtime_events(task_id,type,payload_json) VALUES ('t','NATIVE_WORKER_CAPACITY_WAIT_ENDED','{\"assignment_ref\":\"asg-a\"}')", []).unwrap();
        assert!(read_orchestration_waits(&db, "t", 2).unwrap().is_empty());
    }

    /// Waits are rebuilt from durable rows only. Close the store file and open it
    /// again (a real service restart, not a second read of one connection): the
    /// same branches are listed, and each one disappears only when its own
    /// durable end event is written.
    #[test]
    fn waits_are_rebuilt_from_a_reopened_store_file() {
        use crate::{lifecycle, OpenMode, ProjectKey, Store, StoreChannel};
        let root = std::env::temp_dir().join(format!("wait-restart-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let key = ProjectKey::new(&root, StoreChannel::Dev).unwrap();
        let summary = |store: &Store| -> Vec<(String, String, String, bool)> {
            store.read(|db| {
                Ok(read_orchestration_waits(db, "t", 1)?.into_iter()
                    .map(|w| (w.node.clone().unwrap_or_default(), w.reason.clone(), w.resume_when.clone(), w.recheck_at.is_some()))
                    .collect())
            }).unwrap()
        };
        // The exact wire rows the Workspace UI receives. The UI test
        // (`orchestration-owner-view.test.tsx`) renders these same fixture rows as its
        // post-restart snapshot, so both sides are bound to one artifact.
        let fixture: serde_json::Value = serde_json::from_str(include_str!("../tests/fixtures/orchestration-waits-after-restart.json")).unwrap();
        let wire = |store: &Store| -> serde_json::Value {
            store.read(|db| Ok(serde_json::to_value(read_orchestration_waits(db, "t", 1)?).unwrap())).unwrap()
        };
        let store = Store::open(key.clone(), OpenMode::Initialize).unwrap();
        lifecycle::TaskMachine::new(&store).create("t", "g", "o").unwrap();
        store.write(|db| {
            db.execute("UPDATE runtime_tasks SET state='EXECUTING',revision=1 WHERE task_id='t'", [])?;
            // A failed (handoff), B waits for A, C runs independently, D waits for an engine slot.
            db.execute("INSERT INTO runtime_nodes VALUES ('t',1,'a','worker-explorer','A','[]','[\"a.txt\"]','execution','failed','asg-a',NULL)", [])?;
            db.execute("INSERT INTO runtime_nodes VALUES ('t',1,'b','worker-general','B','[\"a\"]','[\"b.txt\"]','execution','pending',NULL,NULL)", [])?;
            db.execute("INSERT INTO runtime_nodes VALUES ('t',1,'c','worker-general','C','[]','[\"c.txt\"]','execution','running','asg-c',NULL)", [])?;
            db.execute("INSERT INTO runtime_nodes VALUES ('t',1,'d','worker-general','D','[]','[\"d.txt\"]','execution','running','asg-d',NULL)", [])?;
            lifecycle::event_tx(db, "t", "HANDOFF_COORDINATOR_REQUIRED", json!({"revision":1,"node":"a","assignment_ref":"asg-a"}))?;
            lifecycle::event_tx(db, "t", "NATIVE_WORKER_CAPACITY_WAITING", json!({"node":"d","assignment_ref":"asg-d"}))?;
            Ok(())
        }).unwrap();
        let live = summary(&store);
        assert!(live.iter().any(|w| w.0 == "a" && w.1 == "handoff" && w.2 == "coordinator_handoff"), "{live:?}");
        assert!(live.iter().any(|w| w.0 == "b" && w.1 == "dependency:a"), "{live:?}");
        assert!(live.iter().any(|w| w.0 == "d" && w.1 == "engine_capacity" && !w.3), "{live:?}");
        assert!(!live.iter().any(|w| w.0 == "c"), "the independent running node is never a wait: {live:?}");
        drop(store);
        let reopened = Store::open(key.clone(), OpenMode::Initialize).unwrap();
        assert_eq!(summary(&reopened), live, "a restart must not change or lose any wait");
        assert_eq!(wire(&reopened), fixture["reopened"], "wire rows after the restart: {}", wire(&reopened));
        // Each end event is durable: reopen again and the wait stays gone.
        reopened.write(|db| {
            lifecycle::event_tx(db, "t", "NATIVE_WORKER_CAPACITY_WAIT_ENDED", json!({"assignment_ref":"asg-d"}))?;
            lifecycle::event_tx(db, "t", "HANDOFF_COORDINATOR_FALLBACK", json!({"revision":1,"node":"a","assignment_ref":"asg-a"}))?;
            Ok(())
        }).unwrap();
        drop(reopened);
        let again = Store::open(key.clone(), OpenMode::Initialize).unwrap();
        let after = summary(&again);
        assert!(!after.iter().any(|w| w.1 == "handoff" || w.1 == "engine_capacity"), "{after:?}");
        assert!(after.iter().any(|w| w.0 == "b" && w.1 == "dependency:a"), "{after:?}");
        assert_eq!(wire(&again), fixture["afterEnds"], "wire rows after the end events: {}", wire(&again));
        again.write(|db| { db.execute("UPDATE runtime_tasks SET state='COMPLETED' WHERE task_id='t'", [])?; Ok(()) }).unwrap();
        drop(again);
        let last = Store::open(key, OpenMode::Initialize).unwrap();
        assert!(summary(&last).is_empty());
        drop(last);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn dependency_and_handoff_waits_name_blocked_branches_but_omit_ready_sibling() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE runtime_events(id INTEGER PRIMARY KEY AUTOINCREMENT,task_id TEXT,type TEXT,payload_json TEXT);
             CREATE TABLE runtime_nodes(task_id TEXT,revision INTEGER,node_id TEXT,assignment_ref TEXT,status TEXT,dependencies_json TEXT);
             CREATE TABLE runtime_tasks(task_id TEXT,revision INTEGER,state TEXT);
             CREATE TABLE task_owners(task_id TEXT,epoch INTEGER);
             CREATE TABLE task_stopped(task_id TEXT);
             CREATE TABLE pending_questions(id TEXT,task_id TEXT,assignment_ref TEXT,dedup_key TEXT,status TEXT);
             CREATE TABLE runtime_requests(task_id TEXT,request_key TEXT,operation TEXT,result_json TEXT);
             INSERT INTO runtime_tasks VALUES ('t',3,'EXECUTING');
             INSERT INTO runtime_nodes VALUES ('t',3,'a','asg-a','failed','[]');
             INSERT INTO runtime_nodes VALUES ('t',3,'b',NULL,'pending','[\"a\"]');
             INSERT INTO runtime_nodes VALUES ('t',3,'c','asg-c','running','[]');
             INSERT INTO runtime_events(task_id,type,payload_json) VALUES
               ('t','HANDOFF_COORDINATOR_REQUIRED','{\"revision\":3,\"node\":\"a\",\"assignment_ref\":\"asg-a\"}');",
        ).unwrap();
        let waits = read_orchestration_waits(&db, "t", 3).unwrap();
        assert!(waits.iter().any(|w| w.node.as_deref() == Some("a") && w.reason == "handoff"));
        assert!(waits.iter().any(|w| w.node.as_deref() == Some("b") && w.reason == "dependency:a"));
        assert!(!waits.iter().any(|w| w.node.as_deref() == Some("c")));

        db.execute("INSERT INTO runtime_events(task_id,type,payload_json) VALUES ('t','ASSIGNMENT_RETRIED','{\"revision\":3,\"node\":\"a\"}')", []).unwrap();
        let waits = read_orchestration_waits(&db, "t", 3).unwrap();
        assert!(!waits.iter().any(|w| w.reason == "handoff"));
        assert!(waits.iter().any(|w| w.reason == "dependency:a"));

        // A bounded coordinator fallback also settles only the handoff branch;
        // unrelated graph waits remain truthful until their predecessor settles.
        db.execute("UPDATE runtime_nodes SET status='failed', assignment_ref='asg-a' WHERE node_id='a'", []).unwrap();
        db.execute("INSERT INTO runtime_events(task_id,type,payload_json) VALUES ('t','HANDOFF_COORDINATOR_REQUIRED','{\"revision\":3,\"node\":\"a\",\"assignment_ref\":\"asg-a\"}'), ('t','HANDOFF_COORDINATOR_FALLBACK','{\"revision\":3,\"node\":\"a\",\"assignment_ref\":\"asg-a\"}')", []).unwrap();
        let waits = read_orchestration_waits(&db, "t", 3).unwrap();
        assert!(!waits.iter().any(|w| w.reason == "handoff"));
        assert!(waits.iter().any(|w| w.reason == "dependency:a"));

        // Settlement clears every branch, including a dependency that never
        // became runnable.  This protects restart/replay from stale waits.
        db.execute("UPDATE runtime_tasks SET state='COMPLETED' WHERE task_id='t'", []).unwrap();
        assert!(read_orchestration_waits(&db, "t", 3).unwrap().is_empty());
    }
}
