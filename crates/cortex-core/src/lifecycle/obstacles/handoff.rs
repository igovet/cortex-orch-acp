use super::*;

/// A failed worker may identify work that belongs to another role.  This is a
/// localized handoff, rather than a failure of the whole graph.  Keep the
/// failed node and its dependents held, while allowing independent ready nodes
/// to be claimed by the scheduler during the coordinator turn.
pub fn has_local_handoff_failure(db: &Connection, task: &str) -> CoreResult<bool> {
    Ok(local_failed(db, task)?.is_some())
}

fn local_failed(db: &Connection, task: &str) -> CoreResult<Option<Failed>> {
    let parked = parked(db, task)?;
    let mut first = None;
    for failed in failed_nodes(db, task)? {
        if parked.iter().any(|(node, _, _)| node == &failed.node) {
            continue;
        }
        let classification = classified(db, task, &failed.assignment)?;
        if classification.as_ref().and_then(|c| c["rule"].as_str())
            != Some("blocker_other_role_work")
        {
            return Ok(None);
        }
        let spent: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM runtime_events e JOIN runtime_tasks t USING(task_id)
             WHERE e.task_id=? AND json_extract(e.payload_json,'$.revision')=t.revision
             AND json_extract(e.payload_json,'$.node')=? AND
             ((type='ASSIGNMENT_RETRIED' AND json_extract(e.payload_json,'$.handoff')=1)
               OR (type='HANDOFF_COORDINATOR_FALLBACK' AND json_extract(e.payload_json,'$.assignment_ref')=?)))",
            (task, &failed.node, &failed.assignment), |r| r.get(0))?;
        if spent {
            return Ok(None);
        }
        if first.is_none() {
            first = Some(failed);
        }
    }
    Ok(first)
}

/// Move the coordinator to a handoff turn while retaining independent pending
/// nodes. This is intentionally separate from `return_to_coordinator_tx`, whose
/// normal recovery semantics cancel every live assignment.
pub fn return_handoff_to_coordinator_tx(db: &Transaction<'_>, task: &str) -> CoreResult<bool> {
    let (state, revision) = domain::task_tx(db, task)?;
    if state != TaskState::Executing {
        return Ok(false);
    }
    let Some(candidate) = local_failed(db, task)? else {
        return Ok(false);
    };
    let failed = db.query_row(
        "SELECT n.node_id,n.assignment_ref,n.role,n.objective,n.scope_json,n.result_json FROM runtime_nodes n
         WHERE n.task_id=? AND n.revision=? AND n.status='failed' AND n.node_id=? AND n.assignment_ref=? AND n.stage='execution'",
        (task, revision, &candidate.node, &candidate.assignment),
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, Option<String>>(5)?)),
    )?;
    let already: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM runtime_events WHERE task_id=? AND type='HANDOFF_COORDINATOR_REQUIRED'
         AND json_extract(payload_json,'$.revision')=? AND json_extract(payload_json,'$.node')=?
         AND json_extract(payload_json,'$.assignment_ref')=?)",
        (task, revision, &failed.0, &failed.1), |r| r.get(0))?;
    if already {
        return Ok(false);
    }
    let scope_value: Value =
        serde_json::from_str(&failed.4).map_err(|_| CoreError::Refused("handoff_scope_invalid"))?;
    let result_value = failed
        .5
        .as_deref()
        .map(|raw| serde_json::from_str::<Value>(raw))
        .transpose()?
        .unwrap_or(Value::Null);
    event_tx(
        db,
        task,
        "HANDOFF_COORDINATOR_REQUIRED",
        json!({
            "reason":"worker_handoff", "revision":revision, "node": failed.0,
            "assignment_ref": failed.1, "channel_role":"coordinator", "role":failed.2,
            "objective":failed.3, "scope":scope_value,
            "blocker":result_value.get("blocker").cloned()
        }),
    )?;
    Ok(true)
}

/// Durable coordinator handoff trigger. Host session admission must bind the
/// coordinator channel to this exact node and assignment before exposing the
/// handoff tool.
#[derive(Debug, Clone)]
pub struct HandoffTrigger {
    pub revision: i64,
    pub node: String,
    pub assignment: String,
    pub role: String,
    pub objective: String,
    pub scope: Value,
    pub blocker: Value,
}

pub fn handoff_trigger(db: &Connection, task: &str) -> CoreResult<Option<HandoffTrigger>> {
    db.query_row(
        "SELECT json_extract(e.payload_json,'$.revision'),json_extract(e.payload_json,'$.node'),
                json_extract(e.payload_json,'$.assignment_ref'),json_extract(e.payload_json,'$.role'),
                json_extract(e.payload_json,'$.objective'),json_extract(e.payload_json,'$.scope'),
                json_extract(e.payload_json,'$.blocker')
         FROM runtime_events e JOIN runtime_tasks t ON t.task_id=e.task_id
         JOIN runtime_nodes n ON n.task_id=e.task_id AND n.node_id=json_extract(e.payload_json,'$.node')
           AND n.revision=json_extract(e.payload_json,'$.revision')
         WHERE e.task_id=? AND e.type='HANDOFF_COORDINATOR_REQUIRED' AND t.state='EXECUTING'
           AND n.revision=t.revision AND n.stage='execution' AND n.status='failed'
           AND n.assignment_ref=json_extract(e.payload_json,'$.assignment_ref')
           AND NOT EXISTS(SELECT 1 FROM runtime_events x WHERE x.task_id=t.task_id
             AND x.type='HANDOFF_COORDINATOR_FALLBACK' AND json_extract(x.payload_json,'$.revision')=t.revision
             AND json_extract(x.payload_json,'$.node')=n.node_id AND json_extract(x.payload_json,'$.assignment_ref')=n.assignment_ref)
         ORDER BY e.id DESC LIMIT 1",
        [task],
        |r| {
            let revision: i64 = r.get(0)?;
            Ok((revision, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get::<_, String>(5)?, r.get::<_, Option<String>>(6)?))
        },
    ).optional()?.map(|(revision, node, assignment, role, objective, scope, blocker)| {
        Ok(HandoffTrigger { revision, node, assignment, role, objective, scope: serde_json::from_str(&scope)?,
            blocker: blocker.as_deref().map(serde_json::from_str).transpose()?.unwrap_or(Value::Null) })
    }).transpose()
}

/// Apply one coordinator-approved role handoff to the failed node at the same
/// plan revision. The request ledger makes retries idempotent and the exact
/// failed assignment prevents replaying a replaced or unknown attempt.
pub fn coordinator_handoff_retry_tx(
    db: &Transaction<'_>,
    task: &str,
    channel: &str,
    key: &str,
    arguments: &Value,
) -> CoreResult<Value> {
    super::super::request_tx(db, task, channel, key, "handoff_retry", arguments, || {
        let node = arguments["node"].as_str().unwrap_or_default();
        let previous = arguments["previous_assignment"]
            .as_str()
            .unwrap_or_default();
        let requested_role = arguments["role"].as_str().unwrap_or_default();
        let objective = arguments["objective"].as_str().unwrap_or_default().trim();
        let scope = arguments["scope"]
            .as_array()
            .ok_or(CoreError::Refused("handoff_scope_required"))?;
        if node.is_empty()
            || previous.is_empty()
            || objective.is_empty()
            || scope.is_empty()
            || requested_role.is_empty()
        {
            return refuse("handoff_proposal_invalid");
        }
        let role = crate::lifecycle::plan::role(requested_role)?;
        if !crate::lifecycle::plan::PLANNABLE_ROLES
            .contains(&role.strip_prefix("worker-").unwrap_or(&role))
        {
            return refuse("handoff_role_not_plannable");
        }
        let (state, revision, current_role, current_scope, previous_report): (String, i64, String, String, Option<String>) = db.query_row(
            "SELECT t.state,n.revision,n.role,n.scope_json,json_extract(n.result_json,'$.report_ref') FROM runtime_nodes n JOIN runtime_tasks t USING(task_id)
             WHERE n.task_id=? AND n.node_id=? AND n.status='failed' AND n.assignment_ref=? AND n.revision=t.revision",
            (task, node, previous), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        ).optional()?.ok_or(CoreError::Refused("handoff_not_current"))?;
        if state != "EXECUTING" {
            return refuse("handoff_not_current");
        }
        let admitted: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM runtime_events e
             JOIN trusted_channels c ON c.channel_id=json_extract(e.payload_json,'$.channel_id') AND c.task_id=e.task_id
             JOIN task_owners o ON o.task_id=c.task_id AND o.epoch=c.owner_epoch
             WHERE e.task_id=? AND e.type='HANDOFF_COORDINATOR_STARTED'
               AND json_extract(e.payload_json,'$.revision')=? AND json_extract(e.payload_json,'$.node')=?
               AND json_extract(e.payload_json,'$.assignment_ref')=? AND c.channel_id=?
               AND c.role='coordinator' AND c.revoked_at IS NULL)",
            (task, revision, node, previous, channel), |r| r.get(0))?;
        if !admitted
            || handoff_trigger(db, task)?.is_none_or(|t| t.node != node || t.assignment != previous)
        {
            return refuse("handoff_not_admitted");
        }
        let repeated: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM runtime_events WHERE task_id=? AND type='ASSIGNMENT_RETRIED'
             AND json_extract(payload_json,'$.revision')=? AND json_extract(payload_json,'$.node')=?
             AND json_extract(payload_json,'$.handoff')=1)",
            (task, revision, node), |r| r.get(0))?;
        if repeated {
            return refuse("handoff_already_retried");
        }
        let current: Vec<String> = serde_json::from_str(&current_scope)
            .map_err(|_| CoreError::Refused("handoff_scope_invalid"))?;
        let mut requested = Vec::with_capacity(scope.len());
        for value in scope {
            let path = value
                .as_str()
                .filter(|p| !p.is_empty() && p.chars().count() <= 512)
                .ok_or(CoreError::Refused("handoff_scope_invalid"))?;
            if path.starts_with('/')
                || path.contains(['\\', '\0'])
                || path.split('/').any(|p| p == "..")
            {
                return refuse("handoff_scope_invalid");
            }
            requested.push(crate::scheduler::policy::canonical(path));
        }
        if requested.is_empty()
            || requested.iter().any(|path| {
                !current.iter().any(|allowed| {
                    let allowed = crate::scheduler::policy::canonical(allowed);
                    if allowed == "**" || allowed == "**/*" || path == &allowed {
                        return true;
                    }
                    if let Some(prefix) = allowed
                        .strip_suffix("/**")
                        .or_else(|| allowed.strip_suffix("/*"))
                    {
                        if !prefix.contains(['*', '?', '['])
                            && path
                                .strip_prefix(prefix)
                                .is_some_and(|suffix| suffix.starts_with('/'))
                        {
                            return true;
                        }
                    }
                    if allowed.contains(['*', '?', '[']) {
                        return false;
                    }
                    allowed == "."
                        || path == &allowed
                        || path
                            .strip_prefix(&allowed)
                            .is_some_and(|suffix| suffix.starts_with('/'))
                })
            })
        {
            return refuse("handoff_scope_outside_assignment");
        }
        // Keep the accepted-plan grant authoritative for the replacement.  The
        // node and its plan entry must describe the same role, objective and
        // scope before dispatch can reserve a route or capability.
        let raw_plan: String = db.query_row(
            "SELECT plan_json FROM runtime_tasks WHERE task_id=?",
            [task],
            |r| r.get(0),
        )?;
        let mut plan: Value = serde_json::from_str(&raw_plan)
            .map_err(|_| CoreError::Refused("handoff_plan_invalid"))?;
        let plan_node = plan["tasks"]
            .as_array_mut()
            .and_then(|tasks| tasks.iter_mut().find(|item| item["id"] == node))
            .ok_or(CoreError::Refused("handoff_plan_node_missing"))?;
        if crate::scheduler::policy::plan_node_read_only(plan_node) {
            plan_node["read_only"] = json!(true);
        }
        plan_node["role"] = json!(role);
        plan_node["objective"] = json!(objective);
        plan_node["scope"] = json!(requested.clone());
        if !crate::scheduler::policy::plan_node_read_only(plan_node) {
            let denials = super::super::steering::denials(db, task)?;
            if denials.iter().any(|p| {
                requested
                    .iter()
                    .any(|s| crate::scheduler::policy::overlaps(s, p))
            }) {
                return refuse("write_denied");
            }
        }
        super::super::sprint_planning::require_read_only_plan(db, task, &plan)?;
        let occupied: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM capacity_reservations WHERE task_id=? AND assignment_ref=? AND state!='released')",
            (task, previous), |r| r.get(0))?;
        if occupied {
            return refuse("handoff_effect_unsettled");
        }
        let mut receipts = db.prepare(
            "SELECT r.result_json FROM runtime_requests r JOIN trusted_channels c ON c.channel_id=r.actor AND c.task_id=r.task_id
             WHERE r.task_id=? AND c.assignment_id=? AND r.operation IN ('command_run','outside_command','outside_write',
               'project_write','project_edit','project_mkdir','project_delete','project_skill_link','external_call','draft_write')")?;
        for raw in receipts.query_map((task, previous), |r| r.get::<_, String>(0))? {
            let receipt = serde_json::from_str(&raw?)?;
            if !crate::scheduler::retry::action_outcome_known(&receipt) {
                return refuse("handoff_effect_unsettled");
            }
        }
        let changed = db.execute(
            "UPDATE runtime_nodes SET role=?,objective=?,scope_json=?,status='pending',assignment_ref=NULL,result_json=NULL
             WHERE task_id=? AND revision=? AND node_id=? AND status='failed' AND assignment_ref=?",
            (&role, &objective, serde_json::to_string(&requested)?, task, revision, node, previous),
        )?;
        if changed != 1 {
            return refuse("handoff_not_current");
        }
        let plan_json = plan.to_string();
        db.execute(
            "UPDATE runtime_tasks SET plan_json=? WHERE task_id=?",
            (&plan_json, task),
        )?;
        let strategy = crate::strategy::select_plan(db, task, &plan)?;
        event_tx(
            db,
            task,
            "PLAN_AMENDED",
            json!({
                "revision":revision, "plan":plan, "strategy":strategy, "source":"worker_handoff",
                "source_request":key, "nodes":{"changed":[node]}, "plan_digest":crate::digest(plan_json.as_bytes())
            }),
        )?;
        let retry: i64 = db.query_row(
            "SELECT count(*) FROM runtime_events WHERE task_id=? AND type='ASSIGNMENT_RETRIED' AND json_extract(payload_json,'$.node')=? AND json_extract(payload_json,'$.revision')=?",
            (task, node, revision), |r| r.get(0))?;
        event_tx(
            db,
            task,
            "ASSIGNMENT_RETRIED",
            json!({
                "node":node,"revision":revision,"retry":retry+1,"previous_assignment":previous,
                "previous_report":previous_report,"failure_class":"other_role_work","handoff":true,"channel_id":channel,
                "from_role":current_role,"role":role,"objective":objective,"scope":requested
            }),
        )?;
        Ok(json!({"node":node,"revision":revision,"status":"pending","handoff":true}))
    })
}
