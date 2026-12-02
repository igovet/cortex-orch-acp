//! Native scope reservations, access FIFO, denial and persisted retry policy.
//! Python oracle: orchestration/state.py:1611-1788, access.py:44-309,
//! policy.py:42-58, project_paths.py:11-27. This coordinates cooperative writers;
//! it is NOT an OS filesystem grant or hostile-code containment.
use super::SchedulingPolicy;
use crate::{
    error::refuse,
    lifecycle::{domain, event_tx, reconciliation, request_tx, sprint_planning, waits},
    store::owner_file_leases as leases,
    CoreError, CoreResult,
};
use rusqlite::{Connection, OptionalExtension, Transaction};
use serde_json::{json, Value};
use std::{collections::BTreeSet, os::unix::fs::MetadataExt, path::Path};

mod coordination;
pub use coordination::{shared_file_coordination, SHARED_FILE_COORDINATION};

pub fn read_only(role: &str, stage: &str) -> bool {
    stage == "review"
        || [
            "worker-architect",
            "worker-ux-designer",
            "worker-code-reviewer",
            "worker-senior-consultant",
            "senior-consultant",
            "worker-explorer",
            "worker-planner",
            "worker-security-auditor",
            "worker-accessibility-auditor",
            "worker-database-architect",
            "worker-performance-engineer",
            "worker-build-verification",
        ]
        .contains(&role)
}
pub fn plan_node_read_only(node: &Value) -> bool {
    node["read_only"] == true || read_only(node["role"].as_str().unwrap_or(""), "execution")
}

/// Keep the original plan's authority for live attempts from older revisions.
pub fn node_read_only(
    db: &Connection, task: &str, revision: i64, node: &str, role: &str, stage: &str,
) -> CoreResult<bool> {
    if read_only(role, stage) {
        return Ok(true);
    }
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM runtime_events e, json_each(e.payload_json,'$.plan.tasks') n
         WHERE e.id=(SELECT max(p.id) FROM runtime_events p WHERE p.task_id=?1
            AND p.type IN ('PLAN_ACCEPTED','PLAN_AMENDED') AND json_extract(p.payload_json,'$.revision')=?2)
           AND json_extract(n.value,'$.id')=? AND json_extract(n.value,'$.read_only')=1)",
        (task, revision, node), |r| r.get(0),
    )?)
}
pub fn canonical(path: &str) -> String {
    let absolute = path.starts_with('/');
    let p = path
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect::<Vec<_>>()
        .join("/");
    if absolute {
        format!("/{p}")
    } else if p.is_empty() {
        ".".into()
    } else {
        p
    }
}
fn scope_prefix(scope: &str) -> (String, bool) {
    let scope = canonical(scope);
    let idx = scope.find(['*', '?', '[']);
    let prefix = scope[..idx.unwrap_or(scope.len())].trim_end_matches('/');
    (if prefix == "." { String::new() } else { prefix.into() }, idx.is_some())
}
fn prefix_overlaps((a, aw): &(String, bool), (b, bw): &(String, bool)) -> bool {
    a.is_empty()
        || b.is_empty()
        || a == b
        || a.strip_prefix(b.as_str()).is_some_and(|suffix| suffix.starts_with('/'))
        || b.strip_prefix(a.as_str()).is_some_and(|suffix| suffix.starts_with('/'))
        || *aw && b.starts_with(a)
        || *bw && a.starts_with(b)
}
pub fn overlaps(left: &str, right: &str) -> bool {
    prefix_overlaps(&scope_prefix(left), &scope_prefix(right))
}
fn strings(v: &Value) -> CoreResult<Vec<String>> {
    v.as_array()
        .ok_or(CoreError::Refused("invalid_scope"))?
        .iter()
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or(CoreError::Refused("invalid_scope"))
        })
        .collect()
}
pub(crate) fn root_tx(db: &Connection, task: &str) -> CoreResult<String> {
    Ok(db.query_row("SELECT coalesce((SELECT workspace_root FROM task_workspaces WHERE task_id=t.id),project_root) FROM tasks t WHERE id=?",
        [task],|r|r.get(0))?)
}
// The lease side is a literal path, not a glob. Scope patterns retain the
// reservation policy's conservative static-prefix semantics.
fn overlaps_file(scope: &str, file: &Path) -> bool {
    let scope = canonical(scope);
    let glob = scope.find(['*', '?', '[']);
    let prefix = scope[..glob.unwrap_or(scope.len())].trim_end_matches('/');
    let p = Path::new(prefix);
    file.starts_with(p)
        || p.starts_with(file)
        || glob.is_some() && file.to_str().is_some_and(|s| s.starts_with(prefix))
}

fn owner_blocker_tx(
    db: &Connection,
    root: &str,
    scope: &[String],
) -> CoreResult<Option<leases::OwnerBlocker>> {
    leases::scheduler_blocker(db, Path::new(root), |lease_root, path| {
        let file = lease_root.join(path.as_str());
        scope.iter().any(|s| overlaps_file(s, &file))
    })
}

pub(crate) fn file_write_holder(
    db: &Connection,
    root: &Path,
    path: &str,
) -> CoreResult<Option<String>> {
    let file = root.join(path);
    Ok(holdings_tx(db)?
        .into_iter()
        .filter(|h| h.paths.iter().any(|s| overlaps_file(s, &file)))
        .map(|h| h.task)
        .min())
}
fn absolute(root: &str, paths: &[String]) -> Vec<String> {
    paths
        .iter()
        .map(|p| {
            if canonical(p) == "." {
                root.trim_end_matches('/').into()
            } else {
                format!("{}/{}", root.trim_end_matches('/'), canonical(p))
            }
        })
        .collect()
}
pub fn effective_scope_tx(
    db: &Connection,
    task: &str,
    assignment: Option<&str>,
    scope: &str,
) -> CoreResult<Vec<String>> {
    let mut scopes = strings(&serde_json::from_str(scope)?)?;
    if let Some(a) = assignment {
        let grants = db
            .prepare(
                "SELECT payload_json FROM runtime_events WHERE task_id=? AND type='ACCESS_GRANTED'
            AND json_extract(payload_json,'$.assignment_ref')=? ORDER BY id",
            )?
            .query_map((task, a), |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        for s in grants {
            scopes.extend(strings(&serde_json::from_str::<Value>(&s)?["added_paths"])?);
        }
    }
    Ok(scopes
        .into_iter()
        .map(|s| canonical(&s))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect())
}
struct Holding {
    task: String,
    assignment: Option<String>,
    node: String,
    role: String,
    root: Option<String>,
    paths: Vec<String>,
}
impl Holding {
    fn identify(&self, value: &mut Value) {
        value["holder_task"] = json!(self.task);
        value["holder_assignment"] = json!(self.assignment);
        value["holder_node"] = json!(self.node);
        value["holder_role"] = json!(self.role);
    }
}
/// The write scopes other work must not overlap. A node holds its files while its
/// task is unfinished and its worker may still write: never for a finished
/// (completed, cancelled or failed) task or one being deleted, whose channels are
/// revoked and whose nodes are never claimed again, and never for an attempt whose
/// every delegation row is terminated with no reservation left unreleased. Rows
/// written by earlier builds are read the same way.
fn holdings_tx(db: &Connection) -> CoreResult<Vec<Holding>> {
    let rows=db.prepare("SELECT n.task_id,n.assignment_ref,n.scope_json,n.role,n.stage,n.revision,n.node_id FROM runtime_nodes n JOIN runtime_tasks t USING(task_id)
        WHERE t.state NOT IN ('COMPLETED','CANCELLED','FAILED')
        AND EXISTS(SELECT 1 FROM tasks b WHERE b.id=n.task_id)
        AND NOT EXISTS(SELECT 1 FROM pending_deletions d WHERE d.task_id=n.task_id)
        AND NOT (n.assignment_ref IS NOT NULL
            AND EXISTS(SELECT 1 FROM delegation_provisioning p WHERE p.task_id=n.task_id AND p.idempotency_key=n.assignment_ref)
            AND NOT EXISTS(SELECT 1 FROM delegation_provisioning p WHERE p.task_id=n.task_id AND p.idempotency_key=n.assignment_ref
                AND p.status!='terminated')
            AND NOT EXISTS(SELECT 1 FROM delegation_provisioning p JOIN capacity_reservations a ON a.attempt_id=p.attempt_id
                WHERE p.task_id=n.task_id AND p.idempotency_key=n.assignment_ref AND a.state IN ('reserved','ambiguous')))
        AND (n.assignment_ref IS NOT NULL OR n.revision=t.revision)
        AND (n.assignment_ref IS NULL OR NOT EXISTS(SELECT 1 FROM runtime_events e WHERE e.task_id=n.task_id
            AND e.type='WORKER_RELEASED' AND json_extract(e.payload_json,'$.assignment_ref')=n.assignment_ref))
        AND NOT EXISTS(SELECT 1 FROM delegation_provisioning p JOIN capacity_reservations r ON r.attempt_id=p.attempt_id
            AND r.kind='worker' AND r.state='released' WHERE p.task_id=n.task_id AND p.idempotency_key=n.assignment_ref
            AND NOT EXISTS(SELECT 1 FROM capacity_reservations a WHERE a.attempt_id=p.attempt_id AND a.state IN ('reserved','ambiguous')))
        AND ((n.status='running' AND t.state IN ('EXECUTING','REVIEWING')) OR EXISTS(
            SELECT 1 FROM delegation_provisioning p WHERE p.task_id=n.task_id AND p.idempotency_key=n.assignment_ref))")?
        .query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,i64>(5)?,r.get::<_,String>(6)?)))?
        .collect::<Result<Vec<_>,_>>()?;
    let mut out = Vec::new();
    for (task, a, scope, role, stage, revision, node) in rows {
        if !node_read_only(db, &task, revision, &node, &role, &stage)? {
            use crate::workspace::worktrees::assignments;
            let logical_root = root_tx(db, &task)?;
            let isolated = a.as_deref().map(|assignment| assignments::root_on(db, &task, assignment)).transpose()?.flatten();
            let root = match isolated {
                Some(path) => Some(path.into_os_string().into_string().map_err(|_| crate::CoreError::Refused("invalid_project"))?),
                None if a.as_deref().map(|assignment| assignments::selected(db, &task, assignment)).transpose()?.unwrap_or(false) => None,
                None => Some(logical_root.clone()),
            };
            out.push(Holding {
                paths: absolute(
                    &logical_root,
                    &effective_scope_tx(db, &task, a.as_deref(), &scope)?,
                ),
                task,
                assignment: a,
                node,
                role,
                root,
            });
        }
    }
    Ok(out)
}
enum ReviewCheckout {
    Entry,
    Holder,
}

fn review_needs_checkout(
    db: &Connection,
    task: &str,
    state: &str,
    revision: i64,
    purpose: ReviewCheckout,
) -> CoreResult<bool> {
    match state {
        "REVIEWING" => {
            let review: Option<(String, bool)> = db
                .query_row(
                    "SELECT n.node_id, coalesce((
                        SELECT coalesce(json_extract(e.payload_json,'$.binding'),'checkout')='checkout'
                        FROM runtime_events e WHERE e.task_id=n.task_id AND e.type='REVIEW_STARTED'
                        AND json_extract(e.payload_json,'$.assignment_ref')=n.assignment_ref
                        ORDER BY e.id DESC LIMIT 1
                     ),0) FROM runtime_nodes n
                     WHERE n.task_id=? AND n.revision=? AND n.stage='review'
                     ORDER BY n.rowid DESC LIMIT 1",
                    (task, revision),
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((node, checkout_bound)) = review {
                if sprint_planning::is_plan_review(&node) {
                    // A proposal review never waits for the checkout. It can
                    // preserve the hold from host verification while the
                    // verified revision is still on its way to completion.
                    if matches!(purpose, ReviewCheckout::Entry) {
                        return Ok(false);
                    }
                    let verified: bool = db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM runtime_events WHERE task_id=?
                         AND type='VERIFICATION_PASSED' AND json_extract(payload_json,'$.revision')=?)",
                        (task, revision),
                        |r| r.get(0),
                    )?;
                    return Ok(verified && !sprint_planning::uses_runtime_verification(db, task)?);
                }
                // In-flight reviews from an older build can already bind the
                // whole checkout even without a complete history of writes.
                if checkout_bound {
                    return Ok(true);
                }
            }
        }
        // Host check commands can read the live checkout even without write
        // effects. Only verification of a plan without host checks is exempt.
        "VERIFYING" | "RECONCILING" | "ANSWER_READY" => {
            return Ok(!sprint_planning::uses_runtime_verification(db, task)?);
        }
        _ => {}
    }
    Ok(!sprint_planning::enabled(db, task)? && reconciliation::has_checkout_changes(db, task)?)
}

/// Change review and host verification hold a stable checkout through reconciliation.
pub(crate) fn review_holder_tx(db: &Connection, task: &str) -> CoreResult<Option<String>> {
    let root = root_tx(db, task)?;
    let mut query = db.prepare("SELECT t.task_id,t.state,t.revision FROM runtime_tasks t JOIN tasks b ON b.id=t.task_id
        LEFT JOIN task_workspaces w ON w.task_id=t.task_id
        WHERE t.task_id!=? AND coalesce(w.workspace_root,b.project_root)=?
        AND (t.state='VERIFYING' OR (t.state='REVIEWING' AND NOT EXISTS(
            SELECT 1 FROM runtime_nodes n WHERE n.rowid=(SELECT max(r.rowid) FROM runtime_nodes r
                WHERE r.task_id=t.task_id AND r.revision=t.revision AND r.stage='review')
            AND n.status='failed' AND EXISTS(SELECT 1 FROM runtime_events f
                WHERE f.task_id=t.task_id AND f.type='FAILURE_CLASSIFIED'
                AND json_extract(f.payload_json,'$.assignment_ref')=n.assignment_ref
                AND json_extract(f.payload_json,'$.class')='access')
            AND NOT EXISTS(SELECT 1 FROM capacity_reservations c
                WHERE c.task_id=t.task_id AND c.assignment_ref=n.assignment_ref AND c.state!='released')
        )) OR (t.state IN ('RECONCILING','ANSWER_READY')
          AND EXISTS(SELECT 1 FROM runtime_events e WHERE e.task_id=t.task_id
            AND e.type='VERIFICATION_PASSED' AND json_extract(e.payload_json,'$.revision')=t.revision)) OR (t.state='EXECUTING'
          AND EXISTS(SELECT 1 FROM runtime_nodes n WHERE n.task_id=t.task_id AND n.revision=t.revision)
          AND NOT EXISTS(SELECT 1 FROM runtime_nodes n WHERE n.task_id=t.task_id AND n.revision=t.revision AND n.status!='completed')))
        AND NOT EXISTS(SELECT 1 FROM pending_deletions d WHERE d.task_id=t.task_id)
        ORDER BY t.task_id")?;
    let rows = query.query_map((task, root), |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))
    })?;
    for row in rows {
        let (candidate, state, revision) = row?;
        if review_needs_checkout(db, &candidate, &state, revision, ReviewCheckout::Holder)? {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

/// Integration changes the shared checkout. Reuse its review and writer
/// reservations and check every path against a live owner file lease.
pub(crate) fn require_assignment_integration(
    db: &Connection,
    task: &str,
    root: &str,
    scope: &[String],
) -> CoreResult<()> {
    if root_tx(db, task)? != root
        || review_holder_tx(db, task)?.is_some()
        || holdings_tx(db)?.iter().any(|h| h.root.as_deref() == Some(root))
        || owner_blocker_tx(db, root, &absolute(root, scope))?.is_some()
    {
        return crate::error::refuse("assignment_worktree_target_busy");
    }
    Ok(())
}

/// Check before entering review, in the same transaction that reserves the checkout.
pub fn review_writer_tx(db: &Connection, task: &str) -> CoreResult<Option<Value>> {
    let (state, revision): (String, i64) = db.query_row(
        "SELECT state,revision FROM runtime_tasks WHERE task_id=?",
        [task],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if !review_needs_checkout(db, task, &state, revision, ReviewCheckout::Entry)? {
        return Ok(None);
    }
    let root = root_tx(db, task)?;
    if let Some(holder) = crate::workspace::worktrees::assignments::integration_holder(db, &root)? {
        return Ok(Some(json!({"node":"review","holder_task":holder,"paths":[root]})));
    }
    for h in holdings_tx(db)? {
        if h.task != task && h.root.as_deref() == Some(&root) {
            let mut conflict = json!({"node":"review","paths":h.paths});
            h.identify(&mut conflict);
            return Ok(Some(conflict));
        }
    }
    Ok(None)
}
/// Explain contention at intake. Reservations are still granted by the
/// transactional claim path because a current holder can change at any time.
pub fn plan_scope_warnings(db: &Connection, task: &str, plan: &Value) -> CoreResult<Vec<Value>> {
    let root = root_tx(db, task)?;
    let holdings = holdings_tx(db)?;
    let review_holder = review_holder_tx(db, task)?;
    let Some(nodes) = plan["tasks"].as_array() else { return Ok(Vec::new()); };
    let dependencies: std::collections::BTreeMap<&str, Vec<&str>> = nodes.iter().filter_map(|n| {
        Some((n["id"].as_str()?, n["dependencies"].as_array()?.iter().filter_map(Value::as_str).collect()))
    }).collect();
    let ancestors = |node| {
        let mut pending = vec![node];
        let mut seen = BTreeSet::new();
        while let Some(id) = pending.pop() {
            if seen.insert(id) {
                pending.extend(dependencies.get(id).into_iter().flatten().copied());
            }
        }
        seen
    };
    let mut writers = Vec::new();
    let mut warnings = Vec::new();
    let mut omitted = 0;
    let mut warn = |warning| {
        if warnings.len() < 64 {
            warnings.push(warning);
        } else {
            omitted += 1;
        }
    };
    for node in nodes.iter().filter(|n| !plan_node_read_only(n)) {
        let id = node["id"].as_str().ok_or(CoreError::Refused("invalid_plan_node"))?;
        let scope = strings(&node["scope"])?;
        let paths = absolute(&root, &scope);
        if let Some(held) = owner_blocker_tx(db, &root, &paths)? {
            warn(json!({"reason":"owner_file_lease_held","node":id,"paths":[held.path]}));
        }
        if let Some(holder) = &review_holder {
            warn(json!({"reason":"checkout_review_held","node":id,"holder_task":holder}));
        }
        if let Some(holder) = holdings.iter().find(|h| h.task != task
            && paths.iter().any(|a| h.paths.iter().any(|b| overlaps(a, b))))
        {
            warn(json!({"reason":"write_scope_held","node":id,"holder_task":holder.task}));
        }
        let scopes = scope.into_iter().map(|s| {
            let prefix = scope_prefix(&s);
            (s, prefix)
        }).collect::<Vec<_>>();
        writers.push((id, scopes, ancestors(id)));
    }
    for (index, (id, scope, parents)) in writers.iter().enumerate() {
        for (peer, other, peer_parents) in &writers[..index] {
            if parents.contains(peer) || peer_parents.contains(id) {
                continue;
            }
            if let Some((left, right)) = scope.iter().find_map(|(left, prefix)| {
                other.iter().find(|(_, other)| prefix_overlaps(prefix, other))
                    .map(|(right, _)| (left, right))
            }) {
                warn(json!({"reason":"independent_write_scope_overlap",
                    "node":id,"peer_node":peer,"paths":[left,right]}));
            }
        }
    }
    if omitted != 0 {
        warnings.push(json!({"reason":"additional_scope_warnings","count":omitted}));
    }
    Ok(warnings)
}
fn pending_tx(db: &Connection) -> CoreResult<Vec<Value>> {
    let tasks = db
        .prepare("SELECT DISTINCT task_id FROM runtime_events WHERE type='WORKER_WAIT_CHANGED'")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let mut out = Vec::new();
    for task in tasks {
        for w in waits::projection_tx(db, &task)? {
            if w["kind"] == "access"
                && w["status"] == "open"
                && w["reason"] == "active_writer_conflict"
                && waits::valid_tx(db, &w)?
            {
                out.push(w);
            }
        }
    }
    out.sort_by_key(|w| w["created_at"].as_str().unwrap_or("").to_owned());
    Ok(out)
}
/// Peer identities can be disclosed only across the same owner's concrete
/// checkout. Logical scope reservations alone may span isolated worktrees.
fn coordinates_with(db: &Connection, h: &Holding, task: &str, assignment: &str) -> CoreResult<bool> {
    use crate::workspace::worktrees::assignments;
    let task_root = root_tx(db, task)?;
    let root = assignments::root_on(db, task, assignment)?;
    if root.is_none() && assignments::selected(db, task, assignment)? {
        return Ok(false);
    }
    let root = root.as_deref().map(std::path::Path::to_str).unwrap_or(Some(task_root.as_str()));
    let Some(holding_assignment) = h.assignment.as_deref() else {
        return Ok(false);
    };
    if root.is_none() || h.root.as_deref() != root {
        return Ok(false);
    }
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_owners a JOIN task_owners b ON a.owner_ref=b.owner_ref
         WHERE a.task_id=?1 AND b.task_id=?2 AND
         EXISTS(SELECT 1 FROM runtime_nodes n JOIN runtime_tasks t USING(task_id)
             JOIN delegation_provisioning p ON p.task_id=n.task_id AND p.idempotency_key=n.assignment_ref
             JOIN trusted_channels c ON c.channel_id=p.channel_id AND c.task_id=n.task_id AND c.attempt_id=p.attempt_id
             WHERE n.task_id=b.task_id AND n.assignment_ref=?3 AND n.revision=t.revision
               AND t.state='EXECUTING' AND n.status='running' AND n.result_json IS NULL
               AND p.status='ready' AND p.owner_epoch=b.epoch AND c.owner_epoch=b.epoch
               AND c.role='worker' AND c.revoked_at IS NULL AND (c.expires_at IS NULL OR c.expires_at>?4)) AND
         (SELECT d.project_id FROM workspace_executions x JOIN workspace_tasks d
          ON d.task_id=x.task_id AND d.execution_id=x.execution_id WHERE x.runtime_task_id=a.task_id)
         IS
         (SELECT d.project_id FROM workspace_executions x JOIN workspace_tasks d
          ON d.task_id=x.task_id AND d.execution_id=x.execution_id WHERE x.runtime_task_id=b.task_id))",
        (task, &h.task, holding_assignment, crate::now()),
        |r| r.get(0),
    )?)
}

fn access_holders(db: &Connection, wait: &Value, paths: &[String]) -> CoreResult<Vec<Value>> {
    let task = waits::field(wait, "task_id")?;
    let assignment = waits::field(wait, "assignment_ref")?;
    let root = root_tx(db, task)?;
    let mut peers = Vec::new();
    for holder in holdings_tx(db)? {
        if holder.task == task && holder.assignment.as_deref() == Some(assignment) {
            continue;
        }
        let overlap: Vec<_> = paths.iter().filter(|path| {
            let path = format!("{}/{}", root.trim_end_matches('/'), canonical(path));
            holder.paths.iter().any(|held| overlaps(&path, held))
        }).take(8).collect();
        if !overlap.is_empty() && coordinates_with(db, &holder, task, assignment)? {
            let mut peer = json!({"paths":overlap});
            holder.identify(&mut peer);
            peers.push(peer);
            if peers.len() == 8 {
                break;
            }
        }
    }
    Ok(peers)
}

/// Return bounded, current hand-off notices for a file the holding assignment
/// has just read. The requested path, rather than a peer's scope or text, is
/// the entire file context delivered to this worker.
pub fn shared_file_waiters(
    db: &Connection,
    task: &str,
    assignment: &str,
    path: &str,
) -> CoreResult<Vec<Value>> {
    let path = canonical(path);
    // Narrow the history lookup to this path and the current owner. The
    // latest event check excludes released and superseded requests in SQL.
    let candidates = db.prepare(
        "SELECT e.payload_json FROM task_owners own
         JOIN task_owners peer ON peer.owner_ref=own.owner_ref
         JOIN runtime_events e ON e.task_id=peer.task_id AND e.type='WORKER_WAIT_CHANGED'
         WHERE own.task_id=?1 AND json_extract(e.payload_json,'$.kind')='access'
           AND json_extract(e.payload_json,'$.status')='open'
           AND json_extract(e.payload_json,'$.reason')='active_writer_conflict'
           AND EXISTS(SELECT 1 FROM json_each(e.payload_json,'$.paths') p WHERE p.value=?2)
           AND NOT EXISTS(SELECT 1 FROM runtime_events later WHERE later.task_id=e.task_id
              AND later.type='WORKER_WAIT_CHANGED' AND later.id>e.id
              AND json_extract(later.payload_json,'$.wait_id')=json_extract(e.payload_json,'$.wait_id'))
         ORDER BY e.id DESC LIMIT 32",
    )?.query_map((task, &path), |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let Some(holder) = holdings_tx(db)?.into_iter().find(|h| {
        h.task == task && h.assignment.as_deref() == Some(assignment)
    }) else {
        return Ok(Vec::new());
    };
    let path_on = format!("{}/{}", root_tx(db, task)?.trim_end_matches('/'), path);
    if !holder.paths.iter().any(|held| overlaps(&path_on, held)) {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for candidate in candidates {
        let wait: Value = serde_json::from_str(&candidate)?;
        let waiting_task = waits::field(&wait, "task_id")?;
        let waiting_assignment = waits::field(&wait, "assignment_ref")?;
        if (waiting_task == task && waiting_assignment == assignment)
            || !waits::valid_tx(db, &wait)?
            || !coordinates_with(db, &holder, waiting_task, waiting_assignment)?
        {
            continue;
        }
        out.push(json!({"task_id":waiting_task,"assignment_ref":waiting_assignment,"path":path}));
        if out.len() == 8 {
            break;
        }
    }
    Ok(out)
}
/// The owner's write denials in force (lifted ones excluded).
fn denied_tx(db: &Transaction<'_>, task: &str) -> CoreResult<Vec<String>> {
    crate::lifecycle::steering::denials(db, task)
}
/// Always applied by claim_ready, even when the adapter supplies extra policy.
pub struct NativePolicy {
    pub now_seconds: f64,
}
impl Default for NativePolicy {
    fn default() -> Self {
        Self {
            now_seconds: chrono::Utc::now().timestamp_micros() as f64 / 1_000_000.0,
        }
    }
}
impl SchedulingPolicy for NativePolicy {
    fn may_claim(&self, db: &Transaction<'_>, task: &str, node: &str) -> CoreResult<bool> {
        self.may_claim_with_checkout(db, task, node, false)
    }
}
impl NativePolicy {
    pub(crate) fn may_claim_with_checkout(&self, db: &Transaction<'_>, task: &str, node: &str, isolated: bool) -> CoreResult<bool> {
        let (role,stage,scope,assignment,revision):(String,String,String,Option<String>,i64)=db.query_row(
            "SELECT role,stage,scope_json,assignment_ref,revision FROM runtime_nodes WHERE task_id=? AND revision=(SELECT revision FROM runtime_tasks WHERE task_id=?) AND node_id=?",
            (task,task,node),|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?;
        let held:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM runtime_events e JOIN runtime_tasks t USING(task_id)
            WHERE e.task_id=? AND e.type='ASSIGNMENT_RETRIED' AND json_extract(e.payload_json,'$.revision')=t.revision
            AND json_extract(e.payload_json,'$.node')=? AND json_extract(e.payload_json,'$.retry_not_before')>?
            AND e.id>coalesce((SELECT max(o.id) FROM runtime_events o WHERE o.task_id=e.task_id AND o.type='OWNER_RETRY_REQUESTED'),0))",
            (task,node,self.now_seconds),|r|r.get(0))?;
        if held {
            return Ok(false);
        }
        if crate::workspace::worktrees::assignments::integration_holder(db, &root_tx(db, task)?)?.is_some() {
            return Ok(false);
        }
        if stage == "review" {
            return Ok(review_writer_tx(db, task)?.is_none());
        }
        if node_read_only(db, task, revision, node, &role, &stage)? {
            return Ok(true);
        }
        if !isolated && review_holder_tx(db, task)?.is_some() {
            return Ok(false);
        }
        let scope = effective_scope_tx(db, task, assignment.as_deref(), &scope)?;
        let denied = denied_tx(db, task)?;
        if scope.iter().any(|a| denied.iter().any(|b| overlaps(a, b))) {
            return Ok(false);
        }
        let root = root_tx(db, task)?;
        let paths = absolute(&root, &scope);
        if owner_blocker_tx(db, &root, &paths)?.is_some() {
            return Ok(false);
        }
        for h in holdings_tx(db)? {
            if paths.iter().any(|a| h.paths.iter().any(|b| overlaps(a, b))) {
                return Ok(false);
            }
        }
        for w in pending_tx(db)? {
            let p = absolute(
                &root_tx(db, waits::field(&w, "task_id")?)?,
                &strings(&w["paths"])?,
            );
            if paths.iter().any(|a| p.iter().any(|b| overlaps(a, b))) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
/// First ready node blocked by a worker holding or owner lease (in claim order).
/// Owner waits carry a reason and expiry hint instead of a holder task. The node
/// stays queued; this query never records or changes lifecycle state.
pub fn write_conflict_tx(db: &Transaction<'_>, task: &str) -> CoreResult<Option<Value>> {
    write_conflict(db, task)
}

/// Read-only view of the same live blocker used by the runtime's wait loop.
pub(crate) fn write_conflict(db: &Connection, task: &str) -> CoreResult<Option<Value>> {
    let Some((state, revision)): Option<(String, i64)> = db
        .query_row(
            "SELECT state,revision FROM runtime_tasks WHERE task_id=?",
            [task],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
    else {
        return Ok(None);
    };
    if matches!(state.as_str(), "REVIEWING" | "VERIFYING") {
        if let Some(conflict) = review_writer_tx(db, task)? {
            return Ok(Some(conflict));
        }
    }
    let stage = match state.as_str() {
        "EXECUTING" => "execution",
        "REVIEWING" => "review",
        _ => return Ok(None),
    };
    let nodes = db
        .prepare("SELECT node_id,stage,status,dependencies_json FROM runtime_nodes WHERE task_id=? AND revision=? ORDER BY rowid")?
        .query_map((task, revision), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?))
        })?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .map(|(id, stage, status, deps)| {
            Ok(super::Node { id, stage, status, dependencies: serde_json::from_str(&deps)? })
        })
        .collect::<CoreResult<Vec<_>>>()?;
    let ready = super::dependency_ready(&nodes, stage)?;
    if ready.is_empty() {
        if state == "EXECUTING"
            && !nodes.is_empty()
            && nodes.iter().all(|n| n.status == "completed")
        {
            return review_writer_tx(db, task);
        }
        return Ok(None);
    }
    let holdings = holdings_tx(db)?;
    let root = root_tx(db, task)?;
    for node in ready {
        let (role, node_stage, scope, assignment): (String, String, String, Option<String>) = db.query_row(
            "SELECT role,stage,scope_json,assignment_ref FROM runtime_nodes WHERE task_id=? AND revision=? AND node_id=?",
            (task, revision, &node),
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        if node_read_only(db, task, revision, &node, &role, &node_stage)? {
            continue;
        }
        if let Some(holder) = review_holder_tx(db, task)? {
            return Ok(Some(
                json!({"node":node,"holder_task":holder,"paths":[root]}),
            ));
        }
        let paths = absolute(
            &root,
            &effective_scope_tx(db, task, assignment.as_deref(), &scope)?,
        );
        if let Some(held) = owner_blocker_tx(db, &root, &paths)? {
            return Ok(Some(json!({
                "node":node, "reason":"owner_file_lease_held", "paths":[held.path],
                "retry_after_ms":held.remaining_ms
            })));
        }
        for h in holdings.iter().filter(|h| h.task != task) {
            let held: Vec<&String> = h
                .paths
                .iter()
                .filter(|b| paths.iter().any(|a| overlaps(a, b)))
                .collect();
            if !held.is_empty() {
                let mut conflict = json!({"node":node,"paths":held});
                h.identify(&mut conflict);
                return Ok(Some(conflict));
            }
        }
    }
    Ok(None)
}
/// Why each dependency-ready node of the task's current revision is not claimed,
/// by the same rules and in the same order as `NativePolicy::may_claim`, so that a
/// stop names what really holds the step. Read-only; nothing is recorded. Each item
/// is `{"node","role","objective","scope","reason",..}` with `reason` one of
/// `retry_backoff`, `denied` (`paths` of the step, owner `rules` they overlap),
/// `held` (`holder_task`, `holder_assignment`, `holder_role`, `paths`; the holder
/// may be an earlier step of this same task), `access_wait` (`holder_task`) or
/// `claimable`. No ready node gives one `{"reason":"no_ready_nodes"}` item.
pub fn claim_obstacles_tx(
    db: &Transaction<'_>,
    task: &str,
    now_seconds: f64,
) -> CoreResult<Vec<Value>> {
    let Some((state, revision)): Option<(String, i64)> = db
        .query_row(
            "SELECT state,revision FROM runtime_tasks WHERE task_id=?",
            [task],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
    else {
        return Ok(Vec::new());
    };
    let stage = if state == "REVIEWING" {
        "review"
    } else {
        "execution"
    };
    let nodes = db
        .prepare("SELECT node_id,stage,status,dependencies_json FROM runtime_nodes WHERE task_id=? AND revision=? ORDER BY rowid")?
        .query_map((task, revision), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?))
        })?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .map(|(id, stage, status, deps)| Ok(super::Node { id, stage, status, dependencies: serde_json::from_str(&deps)? }))
        .collect::<CoreResult<Vec<_>>>()?;
    let ready = super::dependency_ready(&nodes, stage)?;
    if ready.is_empty() {
        return Ok(vec![json!({"reason":"no_ready_nodes"})]);
    }
    let root = root_tx(db, task)?;
    let holdings = holdings_tx(db)?;
    let denied = denied_tx(db, task)?;
    let pending = pending_tx(db)?;
    let mut out = Vec::new();
    for node in ready {
        let (role, node_stage, scope, assignment, objective): (String, String, String, Option<String>, String) = db.query_row(
            "SELECT role,stage,scope_json,assignment_ref,objective FROM runtime_nodes WHERE task_id=? AND revision=? AND node_id=?",
            (task, revision, &node),
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;
        let scope = effective_scope_tx(db, task, assignment.as_deref(), &scope)?;
        let mut item = json!({"node":node,"role":role,"objective":objective,"scope":scope});
        let backoff: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM runtime_events WHERE task_id=? AND type='ASSIGNMENT_RETRIED'
             AND json_extract(payload_json,'$.revision')=? AND json_extract(payload_json,'$.node')=?
             AND json_extract(payload_json,'$.retry_not_before')>?
             AND id>coalesce((SELECT max(id) FROM runtime_events WHERE task_id=?1 AND type='OWNER_RETRY_REQUESTED'),0))",
            (task, revision, &node, now_seconds),
            |r| r.get(0),
        )?;
        let reason = if backoff {
            json!("retry_backoff")
        } else if node_stage == "review" {
            if let Some(wait) = review_writer_tx(db, task)? {
                item["holder_task"] = wait["holder_task"].clone();
                item["paths"] = wait["paths"].clone();
                json!("held")
            } else {
                json!("claimable")
            }
        } else if node_read_only(db, task, revision, &node, &role, &node_stage)? {
            json!("claimable")
        } else if let Some(holder) = review_holder_tx(db, task)? {
            item["holder_task"] = json!(holder);
            item["paths"] = json!([root]);
            json!("held")
        } else if let Some(rules) = Some(
            denied
                .iter()
                .filter(|b| scope.iter().any(|a| overlaps(a, b)))
                .cloned()
                .collect::<Vec<_>>(),
        )
        .filter(|r| !r.is_empty())
        {
            item["rules"] = json!(rules);
            item["paths"] = json!(scope
                .iter()
                .filter(|a| rules.iter().any(|b| overlaps(a, b)))
                .collect::<Vec<_>>());
            json!("denied")
        } else if let Some(held) = owner_blocker_tx(db, &root, &absolute(&root, &scope))? {
            item["paths"] = json!([held.path]);
            item["retry_after_ms"] = json!(held.remaining_ms);
            json!("owner_file_lease_held")
        } else {
            let paths = absolute(&root, &scope);
            let holder = holdings.iter().find_map(|h| {
                let held: Vec<&String> = h
                    .paths
                    .iter()
                    .filter(|b| paths.iter().any(|a| overlaps(a, b)))
                    .collect();
                (!held.is_empty()).then_some((h, held))
            });
            if let Some((h, held)) = holder {
                h.identify(&mut item);
                item["paths"] = json!(held);
                json!("held")
            } else if let Some(w) = pending.iter().find(|w| {
                waits::field(w, "task_id")
                    .ok()
                    .zip(strings(&w["paths"]).ok())
                    .is_some_and(|(t, p)| {
                        root_tx(db, t).is_ok_and(|r| {
                            absolute(&r, &p)
                                .iter()
                                .any(|b| paths.iter().any(|a| overlaps(a, b)))
                        })
                    })
            }) {
                item["holder_task"] = w["task_id"].clone();
                item["holder_assignment"] = w["assignment_ref"].clone();
                json!("access_wait")
            } else {
                json!("claimable")
            }
        };
        item["reason"] = reason;
        out.push(item);
    }
    Ok(out)
}
fn safe_path(root: &str, path: &str) -> bool {
    if path.is_empty()
        || path.contains(['*', '?', '\\', '\0'])
        || path.starts_with('/')
        // Cortex private state and Git control paths may be reserved; each write
        // there is still decided by the runtime.
        || path.split('/').any(|p| p == "..")
    {
        return false;
    }
    let mut current = Path::new(root).to_path_buf();
    for p in canonical(path).split('/') {
        if p == "." {
            continue;
        }
        current.push(p);
        match std::fs::symlink_metadata(&current) {
            Ok(m) if m.file_type().is_symlink() || m.is_file() && m.nlink() > 1 => return false,
            Ok(m) if !m.is_dir() && !m.is_file() => return false,
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return false,
        }
    }
    true
}

struct AccessRequest<'a> {
    wait: &'a Value,
    task: &'a str,
    assignment: &'a str,
    paths: Vec<String>,
}

impl AccessRequest<'_> {
    fn order(&self) -> (Option<&str>, Option<&str>) {
        (self.wait["created_at"].as_str(), self.wait["wait_id"].as_str())
    }

    fn owns(&self, holding: &Holding) -> bool {
        holding.task == self.task && holding.assignment.as_deref() == Some(self.assignment)
    }

    fn is_held_by(&self, holding: &Holding) -> bool {
        !self.owns(holding)
            && self
                .paths
                .iter()
                .any(|p| holding.paths.iter().any(|h| overlaps(p, h)))
    }

    fn queues_behind(&self, other: &Self) -> bool {
        other.order() < self.order()
            && self
                .paths
                .iter()
                .any(|p| other.paths.iter().any(|h| overlaps(p, h)))
    }
}

/// Walk backwards from the requesting assignment through the open waits. A
/// holding belongs to an assignment, so a different worker in the same task
/// does not inherit the holder's place in the graph.
fn access_dependents(
    current: usize,
    requests: &[AccessRequest<'_>],
    holdings: &[Holding],
    include_queue: bool,
) -> BTreeSet<usize> {
    let mut seen = BTreeSet::from([current]);
    let mut frontier = vec![current];
    while let Some(index) = frontier.pop() {
        let blocker = &requests[index];
        let blocker_holdings = holdings.iter().filter(|holding| blocker.owns(holding));
        for (other, request) in requests.iter().enumerate() {
            if seen.contains(&other) {
                continue;
            }
            if (include_queue && request.queues_behind(blocker))
                || blocker_holdings.clone().any(|holding| request.is_held_by(holding))
            {
                seen.insert(other);
                frontier.push(other);
            }
        }
    }
    seen
}

fn predicate_tx(
    db: &Transaction<'_>,
    w: &Value,
    paths: &[String],
) -> CoreResult<Option<&'static str>> {
    let task = waits::field(w, "task_id")?;
    let assignment = waits::field(w, "assignment_ref")?;
    let (role, stage, revision, node): (String, String, i64, String) = db.query_row(
        "SELECT role,stage,revision,node_id FROM runtime_nodes WHERE task_id=? AND assignment_ref=?",
        (task, assignment),
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    if node_read_only(db, task, revision, &node, &role, &stage)? {
        return Ok(Some("read_only_role"));
    }
    if paths
        .iter()
        .any(|p| p.starts_with('/') || p.split('/').any(|p| p == ".."))
    {
        return Ok(Some("outside_project"));
    }
    let root = root_tx(db, task)?;
    if paths.is_empty() || paths.iter().any(|p| !safe_path(&root, p)) {
        return Ok(Some("unsafe_path"));
    }
    let denied = denied_tx(db, task)?;
    if paths.iter().any(|p| denied.iter().any(|d| overlaps(p, d))) {
        return Ok(Some("deny_write_policy"));
    }
    let holdings = holdings_tx(db)?;
    let pending = pending_tx(db)?;
    let mut requests = vec![AccessRequest {
        wait: w,
        task,
        assignment,
        paths: absolute(&root, paths),
    }];
    for other in &pending {
        if other["request_id"] != w["request_id"] {
            let task = waits::field(other, "task_id")?;
            requests.push(AccessRequest {
                wait: other,
                task,
                assignment: waits::field(other, "assignment_ref")?,
                paths: absolute(&root_tx(db, task)?, &strings(&other["paths"])?),
            });
        }
    }
    let request = &requests[0];
    if holdings.iter().any(|holding| request.is_held_by(holding)) {
        // A cycle formed entirely by active holdings cannot be resolved by
        // changing queue order. Return a decision so the worker can continue
        // without the additional reservation or finish and release its scope.
        let dependents = access_dependents(0, &requests, &holdings, false);
        if dependents.into_iter().filter(|&i| i != 0).any(|i| {
            holdings
                .iter()
                .any(|holding| requests[i].owns(holding) && request.is_held_by(holding))
        }) {
            return Ok(Some("access_deadlock"));
        }
        return Ok(Some("active_writer_conflict"));
    }
    if requests.iter().skip(1).any(|other| request.queues_behind(other)) {
        // Queue precedence must not prevent a holder from advancing when an
        // earlier request is waiting for that same holder to release scope.
        let dependents = access_dependents(0, &requests, &holdings, true);
        if requests.iter().enumerate().skip(1).any(|(i, other)| {
            request.queues_behind(other) && !dependents.contains(&i)
        }) {
            return Ok(Some("active_writer_conflict"));
        }
    }
    Ok(None)
}
fn grant_tx(db: &Transaction<'_>, w: &Value, paths: &[String]) -> CoreResult<Value> {
    let task = waits::field(w, "task_id")?;
    let assignment = waits::field(w, "assignment_ref")?;
    let scope: String = db.query_row(
        "SELECT scope_json FROM runtime_nodes WHERE task_id=? AND assignment_ref=?",
        (task, assignment),
        |r| r.get(0),
    )?;
    let effective = effective_scope_tx(db, task, Some(assignment), &scope)?;
    let added: Vec<_> = paths
        .iter()
        .map(|p| canonical(p))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|p| {
            !effective
                .iter()
                .any(|s| s == p || s == "." || p.starts_with(&(s.clone() + "/")))
        })
        .collect();
    let revision: i64 = db.query_row(
        "SELECT count(*) FROM runtime_events WHERE task_id=? AND type='ACCESS_GRANTED'
        AND json_extract(payload_json,'$.assignment_ref')=?",
        (task, assignment),
        |r| r.get(0),
    )?;
    let decision = json!({"request_id":w["request_id"],"status":if added.is_empty(){"already_covered"}else{"granted"},
        "added_paths":added,"declared_scope_revision":revision+i64::from(!added.is_empty()),"enforcement":"already_project_writable"});
    if !added.is_empty() {
        let mut payload = decision.clone();
        payload["assignment_ref"] = json!(assignment);
        event_tx(db, task, "ACCESS_GRANTED", payload)?;
    }
    Ok(decision)
}
fn resolve_tx(db: &Transaction<'_>, w: &mut Value, reason: Option<&str>) -> CoreResult<()> {
    let paths = strings(&w["paths"])?;
    let mut decision = match reason {
        Some(r) => json!({"status":"denied","reason":r,"request_id":w["request_id"]}),
        None => grant_tx(db, w, &paths)?,
    };
    if matches!(reason, Some("active_writer_conflict" | "access_deadlock")) {
        let holders = access_holders(db, w, &paths)?;
        if !holders.is_empty() {
            decision["shared_file_holders"] = json!(holders);
        }
    }
    event_tx(
        db,
        waits::field(w, "task_id")?,
        "ACCESS_DECIDED",
        json!({"wait_id":w["wait_id"],"decision":decision}),
    )?;
    w["status"] = json!("ready");
    w["reason"] = json!(reason);
    w["retry_at"] = Value::Null;
    w["access_decision"] = decision;
    waits::change_tx(db, w)
}
/// No question card and no owner answer can grant an access reservation.
pub fn request_access_tx(
    db: &Transaction<'_>,
    task: &str,
    channel: &str,
    key: &str,
    paths: &[String],
) -> CoreResult<Value> {
    let row: Option<(String, String, String, i64)> = db
        .query_row(
            "SELECT p.idempotency_key,p.attempt_id,p.engine_session_ref,c.owner_epoch
        FROM delegation_provisioning p JOIN trusted_channels c ON p.channel_id=c.channel_id
        WHERE c.task_id=? AND c.channel_id=? AND c.revoked_at IS NULL AND c.role='worker'",
            (task, channel),
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let (assignment, attempt, session, epoch) =
        row.ok_or(CoreError::Refused("stale_worker_authority"))?;
    let mut w = json!({"wait_id":format!("ww_{}",uuid::Uuid::new_v4().simple()),"task_id":task,"assignment_ref":assignment,
        "attempt_id":attempt,"engine_session_ref":session,"channel_id":channel,"owner_epoch":epoch,"revision":domain::task_tx(db,task)?.1,
        "created_at":crate::now(),"kind":"access","paths":paths,"request_id":format!("{channel}:{key}"),"status":"open","question_id":null});
    if !waits::valid_tx(db, &w)? {
        return refuse("stale_worker_authority");
    }
    request_tx(
        db,
        task,
        channel,
        key,
        "access_request",
        &json!({"paths":paths}),
        || {
            waits::check_mutation_tx(db, task, &assignment)?;
            let reason = predicate_tx(db, &w, paths)?;
            if reason == Some("active_writer_conflict") {
                w["paths"] = json!(paths.iter().map(|path| canonical(path)).collect::<Vec<_>>());
                w["reason"] = json!(reason);
                w["retry_attempt"] = json!(0);
                w["retry_at"] = json!((chrono::Utc::now() + chrono::Duration::seconds(1))
                    .to_rfc3339_opts(chrono::SecondsFormat::Micros, false));
                waits::change_tx(db, &mut w)?;
                let mut reply = json!({"status":"pending","wait_id":w["wait_id"],"reason":reason,"complete":true});
                let holders = access_holders(db, &w, paths)?;
                if !holders.is_empty() {
                    reply["shared_file_holders"] = json!(holders);
                }
                Ok(reply)
            } else if let Some(reason) = reason {
                // A denial is delivered through the same retained worker session,
                // never a user question or an OS permission escalation.
                resolve_tx(db, &mut w, Some(reason))?;
                let mut reply = json!({"status":"pending","request_id":w["request_id"],"wait_id":w["wait_id"],"reason":reason,"complete":true});
                if let Some(holders) = w["access_decision"].get("shared_file_holders") {
                    reply["shared_file_holders"] = holders.clone();
                }
                Ok(reply)
            } else {
                let mut decision = grant_tx(db, &w, paths)?;
                decision["complete"] = json!(true);
                event_tx(
                    db,
                    task,
                    "ACCESS_REQUESTED",
                    json!({"binding":w,"receipt":decision}),
                )?;
                Ok(decision)
            }
        },
    )
}
/// Advance this assignment's open access wait once. The caller arms a timer for
/// the returned duration; owner questions and paused tasks have no timer.
pub fn poll_access_tx(
    db: &Transaction<'_>,
    wait: &mut Value,
    now: &str,
) -> CoreResult<Option<std::time::Duration>> {
    if wait["kind"] != "access" || wait["status"] != "open" {
        return Ok(None);
    }
    if domain::task_tx(db, waits::field(wait, "task_id")?)?.0 == crate::TaskState::Paused {
        return Ok(None);
    }
    if !waits::valid_tx(db, wait)? {
        wait["status"] = json!("cancelled");
        wait["reason"] = json!("authority_lost");
        waits::change_tx(db, wait)?;
        return Ok(None);
    }
    let parse = |s: &str| {
        chrono::DateTime::parse_from_rfc3339(s).map_err(|_| CoreError::Refused("invalid_time"))
    };
    let now = parse(now)?;
    if let Some(at) = wait["retry_at"].as_str() {
        if let Ok(remaining) = (parse(at)? - now).to_std() {
            if !remaining.is_zero() {
                return Ok(Some(remaining));
            }
        }
    }
    let reason = predicate_tx(db, wait, &strings(&wait["paths"])?)?;
    let attempt = wait["retry_attempt"].as_u64().unwrap_or(0);
    // Ordinary writer conflicts stay queued at the capped backoff. A cycle of
    // active holdings returns a denial so one worker can resume.
    if reason != Some("active_writer_conflict") {
        resolve_tx(db, wait, reason)?;
        return Ok(None);
    }
    let next = attempt.saturating_add(1);
    let seconds = [1, 2, 4][(next as usize).min(2)];
    wait["retry_attempt"] = json!(next);
    wait["retry_at"] = json!((now + chrono::Duration::seconds(seconds))
        .to_rfc3339_opts(chrono::SecondsFormat::Micros, false));
    waits::change_tx(db, wait)?;
    Ok(Some(std::time::Duration::from_secs(seconds as u64)))
}

pub fn reconcile_access_tx(db: &Transaction<'_>, task: &str, now: &str) -> CoreResult<()> {
    for mut wait in waits::projection_tx(db, task)? {
        poll_access_tx(db, &mut wait, now)?;
    }
    Ok(())
}
pub fn revalidate_access_tx(db: &Transaction<'_>, w: &mut Value) -> CoreResult<()> {
    if ["granted", "already_covered"]
        .contains(&w["access_decision"]["status"].as_str().unwrap_or(""))
    {
        if let Some(reason) = predicate_tx(db, w, &strings(&w["paths"])?)? {
            resolve_tx(db, w, Some(reason))?;
        }
    }
    Ok(())
}
#[cfg(test)]
mod reviewer_policy_tests {
    use super::read_only;
    /// The review stage and the reviewer role are read-only for native edit tools,
    /// whichever stage a reviewer role is recorded under.
    #[test]
    fn reviewers_are_read_only_in_every_stage() {
        for stage in ["review", "execution", ""] {
            assert!(read_only("worker-code-reviewer", stage));
        }
        assert!(read_only("worker-backend-dev", "review"));
        assert!(!read_only("worker-backend-dev", "execution"));
    }
}
