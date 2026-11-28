//! Read-only recovery and preflight tools: `task_get_context` (coordinator),
//! `read_capsule` (every channel) and `check_preflight` (every role that runs
//! checks). The recipient is always the authenticated channel itself; no
//! argument selects another task, role or assignment.
use cortex_core::{channels::Identity, recovery_context, CoreError, CoreResult, Store};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
};

pub(super) fn supports(name: &str) -> bool {
    matches!(
        name,
        "task_get_context"
            | "read_capsule"
            | "check_preflight"
            | "sprint_graph"
            | "sprint_task_result"
    )
}

const NOTHING_NEEDED: &str = "Nothing here needs you: workers are dispatched and the runtime decides next steps. End this turn now instead of polling task_get_context again; the runtime resumes you with a fresh message when a result, question or decision needs you.";
/// Digest of each channel's last `task_get_context` reply, so an unchanged repeat
/// poll costs a compact receipt. Bounded; a lost entry only costs one full resend.
const CONTEXT_MEMORY: usize = 256;
fn last_reads() -> &'static Mutex<HashMap<String, String>> {
    static LAST: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    LAST.get_or_init(|| Mutex::new(HashMap::new()))
}
fn served_tools(i: &Identity) -> Vec<Value> {
    cortex_engine::schema::catalogue(&i.role, i.profile.as_deref(), i.stage.as_deref())
        .unwrap_or_default()
        .into_iter()
        .filter(|t| {
            crate::native_instructions::supports(
                i.stage.as_deref(),
                t["name"].as_str().unwrap_or(""),
            )
        })
        .map(|t| t["name"].clone())
        .collect()
}

/// The task's current runtime context: state, original goal, validated plan,
/// node results, questions with their answers and retained constraints.
pub(super) fn task_context(store: &Store, i: &Identity, channel: &str) -> CoreResult<Value> {
    if i.role != "coordinator" {
        return Err(CoreError::Refused("tool_refused"));
    }
    let mut value = store.read(|db| recovery_context::snapshot(db, &i.task))?;
    let nodes_failed = value["current_nodes"]
        .as_array()
        .is_some_and(|n| n.iter().any(|n| n["status"] == "failed"));
    let open_question = value["questions"]
        .as_array()
        .is_some_and(|q| q.iter().any(|q| q["status"] != "answered"));
    let nothing = matches!(
        value["state"].as_str(),
        Some("PLAN_READY" | "EXECUTING" | "REVIEWING")
    ) && !nodes_failed
        && !open_question;
    if nothing {
        value["hint"] = json!(NOTHING_NEEDED);
    }
    let digest = crate::native_project::digest(value.to_string().as_bytes());
    let unchanged = {
        let mut last = last_reads().lock().unwrap();
        let unchanged = last.get(channel) == Some(&digest);
        if last.len() >= CONTEXT_MEMORY && !last.contains_key(channel) {
            last.clear();
        }
        last.insert(channel.to_owned(), digest);
        unchanged
    };
    if !unchanged {
        return defer_keeping_outcomes(store, i, value);
    }
    let mut compact = json!({"unchanged_since_last_read":true,"state":value["state"],"revision":value["revision"]});
    merge(&mut compact, plan_outcomes(&value));
    if nothing {
        compact["hint"] = json!(NOTHING_NEEDED);
    }
    Ok(compact)
}

/// This channel's own recovery capsule. `at_revision` bounds the captured
/// `sources` section; every other section is current durable state.
pub(super) fn capsule(store: &Store, i: &Identity, args: &Value) -> CoreResult<Value> {
    if i.role == "worker" && i.assignment.is_none() {
        return Err(CoreError::Refused("capsule_unavailable"));
    }
    let mut value =
        store.read(|db| recovery_context::snapshot_for(db, &i.task, i.assignment.as_deref()))?;
    if let Some(bound) = args["at_revision"].as_i64() {
        let current: i64 = store.read(|db| {
            Ok(db.query_row(
                "SELECT coalesce(max(revision),0) FROM source_revisions WHERE task_id=?",
                [&i.task],
                |r| r.get(0),
            )?)
        })?;
        if bound > current {
            return Err(CoreError::Refused("at_revision_out_of_range"));
        }
        if let Some(sources) = value["sources"].as_array_mut() {
            sources.retain(|s| s["revision"].as_i64().is_some_and(|r| r <= bound));
        }
        value["at_revision"] = json!({"revision":bound,"bounds":["sources"]});
    }
    value["recipient"] = json!({"role":i.role,"profile":i.profile,"stage":i.stage,
        "assignment":i.assignment,"attempt":i.attempt});
    value["role_and_tool_access"] = json!({"tools":served_tools(i)});
    defer_keeping_outcomes(store, i, value)
}

pub(super) fn review_coverage(
    db: &rusqlite::Connection, i: &Identity, root: &std::path::Path,
) -> CoreResult<Value> {
    if i.role != "worker" || i.stage.as_deref() != Some("review") {
        return Err(CoreError::Refused("tool_refused"));
    }
    let assignment = i.assignment.as_deref().ok_or(CoreError::Refused("review_assignment_not_active"))?;
    if crate::native_project::identity_root(db, i)? != root {
        return Err(CoreError::Refused("worktree_binding_invalid"));
    }
    let allowed = |path: &str| {
        crate::native_project::safe(path).is_ok()
            && path != "."
            && !crate::native_engine_policy::project_private(std::path::Path::new(path))
            && !path.split('/').any(crate::native_engine_policy::credential_file)
            && !crate::native_engine_policy::live_store_file(&root.join(path))
    };
    let mut budget = 32 * 1024 * 1024;
    cortex_core::lifecycle::completion::review_coverage_status_tx(
        db, &i.task, assignment, allowed,
        |path| crate::native_project::review_file_version(root, path, &mut budget),
    )
}

const PROGRAM_MISSING: &str = "The check program is unavailable in its execution environment. Install the required tool in an isolated project-private tools directory (for example .venv), without sudo or system changes, or choose another executable check. Probe again before depending on it. If neither is possible, ask the owner now through ask_question (workers) or user_question_request (coordinator); do not defer the decision until the result.";

/// Availability only, through the same probe that plan and verification
/// admission use. Never runs the check and never counts as test evidence.
pub(super) async fn preflight(
    root: std::path::PathBuf, logical: Option<std::path::PathBuf>, args: &Value,
) -> CoreResult<Value> {
    let argv = args["argv"].clone();
    let (available, reason, message) =
        match crate::native_effects::checkout_preflight(root, logical, &json!([argv])).await {
            Ok(()) => (true, Value::Null, "Check program available; the check has not run."),
            Err(CoreError::Refused("verification_executable_unavailable")) => {
                (false, json!("program_missing"), PROGRAM_MISSING)
            }
            Err(CoreError::Refused("native_verification_sandbox_unavailable")) => (
                false,
                json!("probe_unavailable"),
                "The verification environment could not complete the availability probe. Restore the verification sandbox and probe again; this does not establish a missing program.",
            ),
            Err(error) => return Err(error),
        };
    Ok(json!({"available":available,"reason":reason,"message":message,"evidence":false}))
}

/// A sibling's published evidence is readable only under the calling coordinator's
/// live Workspace membership. Ordinary document tools keep their original scope.
pub(super) fn sprint_read(
    store: &Store,
    credential: &cortex_core::channels::Credential,
    identity: &Identity,
    state: Option<&std::path::Path>,
    recipient: &std::path::Path,
    name: &str,
    args: &Value,
) -> CoreResult<Value> {
    use crate::machine::{sprint_graph::Scope, sprint_result};
    if identity.role != "coordinator" {
        return Err(CoreError::Refused("tool_refused"));
    }
    crate::native_documents::validate(identity, name, args)?;
    let state = state.ok_or(CoreError::Refused("sprint_membership_required"))?;
    if name == "sprint_graph" && args["include"] == "pending_descriptions" {
        let value = crate::machine::sprint_revision::pending_descriptions(store, state, &identity.task, args)?;
        crate::native_documents::authenticate(store, credential, identity)?;
        return crate::native_commands::defer_json(store, identity, value);
    }
    let root = store.key().checkout_root();
    let scope = store
        .read(|db| Scope::load(db, state, root, &identity.task))?
        .ok_or(CoreError::Refused("sprint_membership_required"))?;
    let value = match name {
        "sprint_graph" => scope.graph(args)?,
        "sprint_task_result" => match (
            args["deliverable_name"].as_str(),
            args["deliverable_version"].as_str(),
        ) {
            (None, None) => sprint_result::read(store, &scope, args, recipient)?,
            (Some(name), Some(version)) if args["report_id"].is_null() && args["cursor"].is_null() => {
                let producer = args["member_id"].as_str().ok_or(CoreError::Refused("invalid_arguments"))?;
                scope.member(producer)?;
                crate::machine::sprint_deliverables::read(store, state, &identity.task, producer, name, version)?
            }
            _ => return Err(CoreError::Refused("invalid_arguments")),
        },
        _ => return Err(CoreError::Refused("tool_refused")),
    };
    let current = store.read(|db| Scope::load(db, state, root, &identity.task))?;
    if !current
        .as_ref()
        .is_some_and(|current| scope.same_members(current))
    {
        return Err(CoreError::Refused("sprint_membership_changed"));
    }
    crate::native_documents::authenticate(store, credential, identity)?;
    if name == "sprint_task_result" && value["binding_status"] == "prospective_replan" {
        let token = value["binding_token"].as_str().ok_or(CoreError::Refused("deliverable_binding_missing"))?;
        store.write(|db| {
            let auth = cortex_core::channels::authenticate(db, &credential.channel_id, credential.secret(), true)?;
            if &auth != identity || auth.stage.is_some() {
                return Err(CoreError::Refused("channel_identity_changed"));
            }
            let current = cortex_core::deliverables::read_for_consumer(
                store, db, &identity.task, args["member_id"].as_str().unwrap(),
                args["deliverable_name"].as_str().unwrap(), args["deliverable_version"].as_str().unwrap(),
            )?;
            if current["binding_token"] != token || current["binding_status"] != "prospective_replan" {
                return Err(CoreError::Refused("deliverable_binding_changed"));
            }
            cortex_core::lifecycle::event_tx(db, &identity.task, "SPRINT_INPUT_PROSPECTIVE_READ",
                json!({"binding_token":token,"channel_id":credential.channel_id}))?;
            Ok(())
        })?;
    }
    crate::native_commands::defer_json(store, identity, value)
}

/// The small dedicated form of what a coordinator must carry into a new plan: the
/// state, the revision and the goal outcomes of the plan in force verbatim. It stays
/// inline beside a deferred (large) context or capsule reply, so a reply that does
/// not fit a batch item or the inline budget never hides the outcomes.
pub(super) fn plan_outcomes(value: &Value) -> Value {
    let mut compact = json!({"state":value["state"],"revision":value["revision"]});
    if let Some(advice) = value.get("previous_consultation") {
        compact["previous_consultation"] = advice.clone();
    }
    if !value["plan_summary"]["outcomes"].is_null() {
        compact["plan_outcomes"] = value["plan_summary"]["outcomes"].clone();
        compact["plan_outcomes_note"] = value["plan_summary"]["outcomes_note"].clone();
    }
    if !value["plan_summary"]["required_verification"].is_null() {
        compact["required_verification"] = value["plan_summary"]["required_verification"].clone();
        compact["required_verification_note"] = value["plan_summary"]["required_verification_note"].clone();
    }
    compact
}
/// `defer_json` that keeps [`plan_outcomes`] inline when the reply is deferred.
fn defer_keeping_outcomes(store: &Store, i: &Identity, value: Value) -> CoreResult<Value> {
    let compact = plan_outcomes(&value);
    let mut reply = crate::native_commands::defer_json(store, i, value)?;
    if reply["deferred"] == true {
        merge(&mut reply, compact);
    }
    Ok(reply)
}
/// Copy every field of `compact` into `reply`.
pub(super) fn merge(reply: &mut Value, compact: Value) {
    if let (Some(reply), Value::Object(compact)) = (reply.as_object_mut(), compact) {
        reply.extend(compact);
    }
}
