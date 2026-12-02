//! Native machine facts and owner actions, with an explicit migration port for Core-owned work. The client names an operation
//! and a registered project; the root and state directory come from this service, never from JSON.
// Action-qualified native metadata; other variants retain their original provider.
// Crate-visible only for the startup first-run catalogue observation facade.
pub(crate) mod config_action;
// Owner attachment bodies; the service boundary resolves references for Core and engines.
pub(crate) mod attachment_files;
mod close_commit;
pub(crate) mod code_lsp;
mod config_read;
mod config_save;
mod context;
mod coordinator;
pub(crate) use coordinator::coordinator_metrics;
mod engine_connection;
mod editor;
pub(crate) use editor::Authority as EditorAuthority;
pub(crate) mod files;
mod git;
mod integration;
mod integration_squash;
mod ledger;
mod legacy_source;
mod legacy_source_git;
pub(crate) mod maintenance;
mod mcp_discovery;
mod mcp_marketplace;
mod mcp_redact;
pub(crate) mod usage_refresh;
// Display activity redacts selected tool inputs with the same credential rules.
pub(crate) use mcp_redact::{redact as redact_display_text, secret_name};
pub(crate) mod native;
// The native owner read and its result identity use the same saved task records.
pub(crate) use native::{product as native_product, queue_driven_mode};
mod product;
// The service takes the owner's queued messages at a task boundary.
pub(crate) use product::{
    settle_taken as settle_taken_message, take_queued as take_queued_messages,
};
mod project_config;
mod project_config_save;
pub use project_config_save::user_defaults::update_management as update_user_defaults;
pub(crate) use project_config_save::{routing_observation, valid_cached_entry};
mod project_registry;
pub(crate) mod project_routing;
mod project_skills;
pub(crate) mod retention;
pub(crate) mod settings;
pub mod settings_api;
pub(crate) mod short_text;
pub(crate) mod side_chat;
pub(crate) mod sprint_graph;
mod sprint_dag;
pub(crate) mod sprint_live;
pub(crate) mod sprint_deliverables;
pub(crate) mod sprint_files;
pub(crate) mod sprint_revision;
pub(crate) mod sprint_materialize;
pub(crate) mod sprint_result;
mod task_actions;
pub(crate) mod task_rework;
pub(crate) mod task_auto_repair;
pub(crate) mod task_facts;
mod task_facts_attempts;
mod task_facts_git;
mod task_facts_presented;
mod task_facts_rerun;
mod task_facts_shadow;
mod task_facts_work;
pub(crate) use task_facts_work::withdrawn as withdrawn_checks;
pub(crate) mod task_lifecycle;
mod task_merge;
pub(crate) mod merge_control;
pub(crate) mod pull_handoff;
mod paste_file;
mod task_resolution;
pub(crate) mod task_review;
mod worker_history;
mod workers;
mod workflow;
use crate::local::failure;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{io, time::Duration};
use tokio::sync::Semaphore;

pub(crate) fn seed_default_profile(
    bytes: &[Option<Vec<u8>>; 4],
    now: &str,
) -> io::Result<Option<Vec<u8>>> {
    config_action::seed_default_profile(bytes, now).map_err(|e| io::Error::other(e.code))
}

/// Stage-gated desktop admission uses the same logical repository lock as
/// commit, merge, purge, and other owner Git actions.
pub(crate) fn start_worktree(
    store: &cortex_core::Store,
    state: &std::path::Path,
    project: &str,
    actor: &str,
    request: &Value,
    queued: Option<&sprint_live::Expectation>,
    policy: Option<cortex_core::workspace::NativeExecutionPolicy>,
) -> cortex_core::CoreResult<Value> {
    use cortex_core::CoreError;
    let root = store.key().root();
    let _repo = settings::Lock::long(
        state,
        &git::repo_lock(root),
        "git_in_progress",
        "A task worktree is being created. Try again when it finishes.",
    )
    .map_err(|e| CoreError::Refused(e.code))?;
    let directory = worktree_directory(state)?;
    task_rework::with_plain_start_guard(state, project, request, queued.map(|expected| (store, expected)), || {
        cortex_core::workspace::start_native_worktree_with_policy(
            store, project, actor, request, &directory, policy,
            queued.is_some_and(|expected| expected.isolated_worktrees),
        )
    })
}

fn worktree_directory(state: &std::path::Path) -> cortex_core::CoreResult<std::path::PathBuf> {
    use cortex_core::CoreError;
    let settings = settings::machine(state).map_err(|e| CoreError::Refused(e.code))?;
    let location = settings["worktreeRoot"]
        .as_str()
        .ok_or(CoreError::Refused("unsafe_worktree_root"))?;
    let directory = if let Some(tail) = location.strip_prefix("~/") {
        std::path::PathBuf::from(
            std::env::var_os("HOME").ok_or(CoreError::Refused("unsafe_worktree_root"))?,
        )
        .join(tail)
    } else {
        std::path::PathBuf::from(location)
    };
    let projects = crate::local::read_registry(&state.join("projects.json"))
        .map_err(|_| CoreError::Refused("worktree_settings_unavailable"))?;
    if projects
        .iter()
        .any(|p| directory.starts_with(&p.canonical_root))
    {
        return Err(CoreError::Refused("unsafe_worktree_root"));
    }
    Ok(directory)
}

pub(crate) fn prepare_assignment_checkout(
    store: &cortex_core::Store,
    state: Option<&std::path::Path>,
    task: &str,
    owner: &cortex_core::ownership::OwnerEpoch,
    assignment: &str,
    engine_supported: bool,
) -> cortex_core::CoreResult<bool> {
    use cortex_core::{workspace::worktrees::assignments, CoreError};
    let selected = store.read(|db| assignments::selected(db, task, assignment))?;
    if !selected {
        return Ok(true);
    }
    let defer = |reason| {
        store.write(|db| assignments::defer(db, task, owner, assignment, reason))?;
        Ok(false)
    };
    if !engine_supported {
        return defer("worktree_engine_route_unavailable");
    }
    let Some(state) = state else { return defer("worktree_host_unavailable"); };
    if store.read(|db| assignments::resolve_on(store.key(), db, task, owner, assignment))?.is_some() {
        return Ok(true);
    }
    let root = store.key().root();
    let lock = settings::Lock::try_new(state, &git::repo_lock(root))
        .map_err(|e| CoreError::Refused(e.code))?;
    let Some(_repo) = lock else { return defer("assignment_worktree_target_busy"); };
    if !assignments::eligible_target(store, task, owner, assignment)? {
        return defer("assignment_worktree_conflict");
    }
    let directory = match worktree_directory(state) {
        Ok(directory) => directory,
        Err(error) => return defer(error.code()),
    };
    assignments::provision(store, task, owner, assignment, &directory)?;
    Ok(true)
}

pub(crate) fn settle_assignment_checkouts(
    store: &cortex_core::Store,
    state: Option<&std::path::Path>,
    task: &str,
    owner: &cortex_core::ownership::OwnerEpoch,
) -> cortex_core::CoreResult<()> {
    use cortex_core::{workspace::worktrees::assignments, CoreError};
    if !store.read(|db| assignments::unsettled(db, task))? {
        return Ok(());
    }
    let state = state.ok_or(CoreError::Refused("worktree_host_unavailable"))?;
    let _repo = settings::Lock::try_new(state, &git::repo_lock(store.key().root()))
        .map_err(|e| CoreError::Refused(e.code))?
        .ok_or(CoreError::Refused("assignment_worktree_target_busy"))?;
    assignments::integrate_ready(store, task, owner)
}

/// Operations that need a registered project.
const PROJECT_OPERATIONS: &[&str] = &[
    "project.config.read",
    "project.config.save",
    "repo.snapshot",
    "repo.context",
    "repo.file",
    "repo.file.save",
    "project.paste_file",
    "repo.file.lease.acquire",
    "repo.file.lease.renew",
    "repo.file.lease.release",
    "repo.file.lease.status",
    "repo.locate",
    "repo.list",
    "repo.skills",
    "git",
    "git_init",
    "command.output",
    "workers",
    "product.read",
    "product.board",
    "product.facts",
    "product.task",
    "product.integrate",
    "automatic.finish",
    "automatic.queue",
    "product.sprint",
    "product.message",
    "product.comment",
];
/// The deadline of a machine action (a write, a Git or engine action). Owner reads
/// ([`owner_read`]) have none: a slow read is never refused for being slow.
const HELPER_DEADLINE: Duration = Duration::from_secs(30);
/// Saved-facts reads of one project that may run at once. A read whose caller gave up
/// keeps its thread (and slot) until the filesystem answers, so a stalled disk holds
/// at most this many threads for its project; the screen's automatic retries wait for
/// a slot instead of each starting another blocked read. Other projects never share it.
const PROJECT_READS: usize = 2;

/// Owner reads: they answer the owner's screen, start no task process and change no
/// saved state. A read waits for a slot of its bounded lane and then runs until it
/// completes, however slow its store, product records, files or Git are; only a genuine
/// failure (unreadable, refused, the service stopping) ends it early. Actions keep
/// [`HELPER_DEADLINE`].
/// The set is shared with the clients (`workspace_protocol::read::owner_read_op`), which
/// wait for these answers without a request deadline.
pub(crate) fn owner_read(op: &str, params: &Value) -> bool {
    workspace_protocol::read::owner_read_op(op, params)
}

/// A test-only delay inside an owner read of `op`, standing in for a slow store or disk.
#[cfg(test)]
static READ_DELAY: std::sync::Mutex<Option<(&'static str, Duration)>> = std::sync::Mutex::new(None);
#[cfg(test)]
fn slow_read(op: &str) {
    let delay = *READ_DELAY.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, delay)) = delay.filter(|(slow, _)| *slow == op) {
        std::thread::sleep(delay);
    }
}
#[cfg(not(test))]
fn slow_read(_: &str) {}

/// The saved-facts read slots of `project` (see [`PROJECT_READS`]).
fn project_read_slots(project: &str) -> std::sync::Arc<Semaphore> {
    static SLOTS: std::sync::LazyLock<
        std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<Semaphore>>>,
    > = std::sync::LazyLock::new(Default::default);
    SLOTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(project.to_owned())
        .or_insert_with(|| std::sync::Arc::new(Semaphore::new(PROJECT_READS)))
        .clone()
}

/// Whether a successful call can change what a sprint does next, so the sprint loop looks at that project now.
/// Reads never do; neither does an automatic settle that accepted nothing (the loop's own retry) nor a short model text.
fn sprint_wake(call: &MachineCall) -> bool {
    match call.op.as_str() {
        "product.sprint" => call.params["action"] != "live_graph",
        "product.integrate" => true,
        // An automatic settle that did accept is decided by the reply (see `machine`).
        "product.task" => !short_text::handles(&call.params) && !side_chat::handles(&call.params),
        _ => false,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineCall {
    op: String,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    params: Value,
}

pub struct Helper {
    reads: std::sync::Arc<Semaphore>,
    /// Repository and engine-login inspections: Git and process work that can run long.
    inspections: std::sync::Arc<Semaphore>,
    /// The machine's own settings (models, efforts, storage). Local file reads that must never queue behind a slow repository.
    settings: std::sync::Arc<Semaphore>,
    pub(super) actions: std::sync::Arc<Semaphore>,
    owner_accepts: std::sync::Arc<Semaphore>,
    marketplace_probes: std::sync::Arc<mcp_marketplace::local::Probes>,
    marketplace_slots: std::sync::Arc<Semaphore>,
    pub(super) sprint_links: std::sync::Arc<Semaphore>,
}
impl Default for Helper {
    fn default() -> Self {
        Self {
            reads: std::sync::Arc::new(Semaphore::new(4)),
            inspections: std::sync::Arc::new(Semaphore::new(2)),
            settings: std::sync::Arc::new(Semaphore::new(2)),
            actions: std::sync::Arc::new(Semaphore::new(4)),
            owner_accepts: std::sync::Arc::new(Semaphore::new(1)),
            marketplace_probes: Default::default(),
            marketplace_slots: std::sync::Arc::new(Semaphore::new(2)),
            sprint_links: std::sync::Arc::new(Semaphore::new(4)),
        }
    }
}

impl crate::Service {
    pub async fn machine(&self, mut call: MachineCall) -> io::Result<Value> {
        if call.op == "git" && call.params["action"] == "pull_resolve" {
            return Ok(native::envelope(self.resolve_project_pull(&call, false).await));
        }
        if call.op == "product.task" && call.params["action"] == "rework" {
            return Ok(native::envelope(self.rework_task(call).await));
        }
        if code_lsp::handles(&call.op) {
            return code_lsp::call(self, call).await;
        }
        if call.op == "product.sprint"
            && matches!(
                call.params["action"].as_str(),
                Some("recover_planning_message" | "replace_planning_request")
            )
        {
            if let Err(error) = self.check_planning_recovery(&mut call).await? {
                return Ok(native::envelope(Err(error)));
            }
        }
        if call.op == "product.sprint" && call.params["action"] == "delete" {
            // One bounded owner action, using the existing session cancellation route.
            // A timeout never means stopped: the durable deletion fence remains for Retry.
            if let Some(project) = call.project_id.as_deref() {
                // A planning turn of the sprint being deleted stops on the next pass.
                self.sprint_wake.project(project);
            }
            // The answer the deletion has reached so far: a timeout answers with its concrete
            // blocker when one is known, never a bare "not confirmed".
            let reached = std::sync::Mutex::new(None::<Value>);
            return match tokio::time::timeout(
                Duration::from_secs(24),
                self.delete_sprint(call, &reached),
            )
            .await
            {
                Ok(reply) => reply,
                Err(_) => Ok(reached.into_inner().unwrap_or_else(|e| e.into_inner()).unwrap_or_else(|| {
                    json!({"ok":true,"result":{"done":false,
                        "reason":"Cortex is still stopping this sprint's runs or deleting its tasks. The queue stays stopped, and this screen updates when that pass ends. Retry Delete sprint if it still shows as deleting."}})
                })),
            };
        }
        // Owner Git mutations share the execution control lane: a Resume or
        // Request changes cannot start a new writer between the quiet check and Git.
        let runtime = if (call.op == "project.paste_file" && call.params["action"] == "save")
            || (call.op == "product.task" && matches!(
            call.params["action"].as_str(), Some("finish_merge" | "abort_merge" | "resolve_block" | "restore")
        )) {
            let state = self.state.lock().await;
            call.project_id.as_ref().and_then(|project| state.native.get(project)).cloned()
        } else {
            None
        };
        let _control = match &runtime {
            Some(runtime) => Some(runtime.controls.lock().await),
            None => None,
        };
        let wakes = sprint_wake(&call);
        let project = call.project_id.clone();
        let call_action = call.params["action"].as_str().map(str::to_owned);
        let graph_read = call.op == "product.sprint" && call.params["action"] == "live_graph";
        let releases_lease = call.op == "repo.file.lease.release";
        let fact_bundle = call.op == "product.facts";
        let task_facts = fact_bundle || matches!(call.op.as_str(), "product.board" | "product.read");
        let auto_pull = (call.op == "git" && call.params["action"] == "pull" && call.params["mode"] == "merge"
            && call.params["resolveConflicts"] == true && call.params["confirmed"] == true
            && call.params["requestId"].is_string()).then(|| MachineCall {
                op: call.op.clone(), project_id: call.project_id.clone(), params: call.params.clone(),
            });
        let mut reply = self.machine_helper(call, false).await;
        if let Some(call) = auto_pull.as_ref().filter(|_| reply.as_ref().is_ok_and(|r| r["code"] == "pull_conflict")) {
            reply = match self.resolve_project_pull(call, true).await {
                Ok(result) => Ok(native::envelope(Ok(result))),
                Err(e) => Ok(native::envelope(Err(native::refuse("pull_conflict",
                    format!("Pull stopped at a merge conflict. {}", pull_handoff::failed(e.code)))))),
            };
        }
        if let (true, Some(project), Ok(reply)) = (graph_read, project.as_deref(), &mut reply) {
            if reply["ok"] == true && !self.state.lock().await.native.contains_key(project) {
                if let Some(rows) = reply["result"]["order"]["notStarted"].as_array_mut() {
                    for row in rows.iter_mut().filter(|row| row["next"] == true) {
                        row["next"] = json!(false);
                        row["conditional"] = json!(true);
                    }
                }
            }
        }
        if let (true, Some(project), Ok(reply)) = (task_facts, project.as_deref(), &mut reply) {
            if reply["ok"] == true && !self.state.lock().await.native.contains_key(project) {
                let product = if fact_bundle { &mut reply["result"]["product"] } else { &mut reply["result"] };
                if let Some(tasks) = product.get_mut("tasks").and_then(Value::as_object_mut) {
                    for task in tasks.values_mut().filter(|task| task["reworkAvailable"] == true || task["resultReworkAvailable"] == true) {
                        task["reworkAvailable"] = json!(false);
                        task.as_object_mut().unwrap().remove("resultReworkAvailable");
                        task["reworkUnavailableReason"] = json!("project_inactive");
                        task["reworkWarnings"] = json!([]);
                        for key in ["reworkVersion", "reworkOwnerEpoch", "reworkExecutionId"] {
                            task.as_object_mut().unwrap().remove(key);
                        }
                    }
                }
            }
        }
        if let (true, Some(project), Ok(reply)) = (releases_lease, project.as_deref(), &reply) {
            if reply["ok"] == true {
                if let Some(runtime) = self.state.lock().await.native.get(project) {
                    runtime.wake.notify_waiters();
                }
            }
        }
        // The sprint loop sleeps until something can move a sprint on: an owner or loop change of a sprint
        // or task record is one (a run mode, a queue state, an acceptance, a sprint membership).
        if let (true, Some(project), Ok(reply)) = (wakes, project.as_deref(), reply.as_ref()) {
            let idle_settle =
                call_action.as_deref() == Some("auto_ready") && reply["result"]["accepted"] != true;
            let graph_write = matches!(call_action.as_deref(), Some("set_dependency" | "move_priority" | "apply_revision" | "reject_revision"));
            if reply["ok"] == true && !idle_settle && (!graph_write || reply["result"]["changed"] == true) {
                self.sprint_wake.project(project);
                if graph_write {
                    let _ = self.events.send(json!({"projectId":project,"type":"invalidation"}));
                } else if matches!(call_action.as_deref(), Some("archive" | "restore")) {
                    self.project_changed(project);
                }
            }
        }
        reply
    }

    async fn resolve_project_pull(&self, call: &MachineCall, auto: bool) -> native::Result<Value> {
        self.accepting().map_err(|_| native::refuse("service_stopping", "Workspace is stopping."))?;
        let project = call.project_id.as_deref().ok_or_else(pull_handoff::stale)?;
        if call.params["confirmed"] != true
            || call.params["checkoutId"] != format!("{project}:main")
            || (!auto && !call.params["conflictId"].is_string())
        {
            return Err(native::refuse("confirmation_required", "Confirm which project pull Cortex may resolve."));
        }
        let (root, runtime) = {
            let state = self.state.lock().await;
            let root = state.projects.iter().find(|p| p.project_id == project)
                .ok_or_else(pull_handoff::stale)?.canonical_root.clone();
            (root, state.native.get(project).cloned())
        };
        crate::project_guard::check(&root)?;
        let runtime = runtime.ok_or_else(|| native::refuse("project_inactive", pull_handoff::failed("project_inactive")))?;
        let reply = runtime.resolve_pull(project.to_owned(), root, call.params.clone(), auto).await;
        self.notifier.touch(project);
        self.project_changed(project);
        reply
    }

    async fn rework_task(&self, call: MachineCall) -> native::Result<Value> {
        self.accepting().map_err(|_| task_rework::error("service_stopping"))?;
        let project = call.project_id.ok_or_else(|| task_rework::error("invalid_project"))?;
        let mut request = call.params;
        if request.as_object().is_none_or(|p| p.keys().any(|k| !matches!(k.as_str(),
            "action" | "taskId" | "executionId" | "requestId" | "expectedVersion" | "ownerEpoch" | "text" | "attachments" | "resultVersion" | "resultDigest"
        ))) {
            return Err(task_rework::error("invalid_request"));
        }
        for field in ["taskId", "requestId"] {
            workspace_protocol::validate("Identity", &request[field])
                .map_err(|_| task_rework::error("invalid_request"))?;
        }
        workspace_protocol::validate("Decimal", &request["expectedVersion"])
            .map_err(|_| task_rework::error("stale_version"))?;
        if request["executionId"].is_null() {
            if !request["ownerEpoch"].is_null() {
                return Err(task_rework::error("stale_epoch"));
            }
            request["executionId"] = Value::Null;
            request["ownerEpoch"] = Value::Null;
        } else {
            workspace_protocol::validate("Identity", &request["executionId"])
                .map_err(|_| task_rework::error("invalid_request"))?;
            workspace_protocol::validate("Decimal", &request["ownerEpoch"])
                .map_err(|_| task_rework::error("stale_epoch"))?;
        }
        if request.get("resultVersion").is_some() || request.get("resultDigest").is_some() {
            if request["executionId"].is_null()
                || !request["resultVersion"].as_str().is_some_and(|s| s.parse::<i64>().is_ok())
                || !request["resultDigest"].as_str().is_some_and(|s| !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control))
            {
                return Err(task_rework::error("invalid_request"));
            }
        }
        if !request["text"].as_str().is_some_and(|text| !text.trim().is_empty() && text.chars().count() <= workspace_protocol::TEXT_CHARACTERS) {
            return Err(task_rework::error("invalid_message"));
        }
        let runtime = {
            let state = self.state.lock().await;
            let root = &state.projects.iter().find(|p| p.project_id == project)
                .ok_or_else(|| task_rework::error("invalid_project"))?.canonical_root;
            crate::project_guard::check(root)?;
            state.native.get(&project).cloned()
        };
        let Some(runtime) = runtime else {
            if native::product(&self.config.state_dir, &project)?["tasks"][request["taskId"].as_str().unwrap()]["archive"].is_object() {
                return Err(task_rework::error("task_archived"));
            }
            return Err(task_rework::error("project_inactive"));
        };
        let files = request.as_object_mut().unwrap().remove("attachments");
        let capture = match files {
            None => None,
            Some(Value::Array(items)) if items.is_empty() => None,
            Some(items) => Some(cortex_core::input::capture_from_wire(
                &self.resolved_attachments(json!({"attachments":items}))
                    .await.map_err(|_| task_rework::error("invalid_attachments"))?["attachments"],
            ).map_err(|e| task_rework::error(e.code()))?),
        };
        request["projectId"] = json!(project);
        let result = runtime.rework(project.clone(), request, capture).await;
        if result.is_ok() {
            self.notifier.touch(&project);
            self.project_changed(&project);
            self.sprint_wake.project(&project);
        }
        result
    }

    // The client board can lag an execution commit. Decide from the runtime,
    // and bind the later product write to the exact failure and task inspected.
    async fn check_planning_recovery(
        &self,
        call: &mut MachineCall,
    ) -> io::Result<native::Result<()>> {
        let project = call
            .project_id
            .as_deref()
            .ok_or_else(|| failure("invalid_project"))?;
        let board = self
            .machine_helper(
                MachineCall {
                    op: "product.board".into(),
                    project_id: call.project_id.clone(),
                    params: json!({}),
                },
                false,
            )
            .await?;
        let Some(sprint) = board["result"]["sprints"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|s| s["id"] == call.params["sprintId"])
        else {
            return Ok(Err(native::refuse("unknown_sprint", "Unknown sprint.")));
        };
        if let Err(error) =
            product::check_planning_recovery(sprint, call.params["action"].as_str().unwrap_or(""))
        {
            return Ok(Err(error));
        }
        if let Some(task) = sprint["planningTaskId"].as_str() {
            let runtime = self
                .state
                .lock()
                .await
                .native
                .get(project)
                .cloned()
                .ok_or_else(|| failure("planning_unavailable"))?;
            let fact = crate::native_driver::sprints::planning_fact(&runtime, task).await?;
            if fact.execution.is_some()
                && !matches!(
                    fact.state.as_deref(),
                    Some("COMPLETED" | "FAILED" | "CANCELLED")
                )
            {
                return Ok(Err(native::refuse(
                    "planning_execution_live",
                    "The sprint still has a planning execution. Refresh and use its conversation.",
                )));
            }
        }
        call.params["expectedPlanningTaskId"] = sprint["planningTaskId"].clone();
        call.params["expectedPlanningFailure"] = sprint["planningFailure"].clone();
        Ok(Ok(()))
    }

    async fn delete_sprint(
        &self,
        call: MachineCall,
        reached: &std::sync::Mutex<Option<Value>>,
    ) -> io::Result<Value> {
        let project = call
            .project_id
            .as_deref()
            .ok_or_else(|| failure("invalid_project"))?;
        let mut params = call.params.clone();
        params["action"] = json!("delete_prepare");
        let prepared = self
            .machine_helper(
                MachineCall {
                    op: call.op.clone(),
                    project_id: call.project_id.clone(),
                    params: params.clone(),
                },
                false,
            )
            .await?;
        if prepared["ok"] != true || prepared["result"]["done"] == true {
            return Ok(prepared);
        }
        let mut unconfirmed = 0usize;
        if let Some(executions) = prepared["result"]["executionIds"].as_array() {
            *reached.lock().unwrap_or_else(|e| e.into_inner()) = Some(json!({"ok":true,"result":{"done":false,
                "reason":format!("Cortex is still stopping {} run{} of this sprint. The queue stays stopped, and this screen updates when the deletion pass ends. Retry Delete sprint if it still shows as deleting.",
                    executions.len(), if executions.len() == 1 { "" } else { "s" })}}));
            for execution in executions {
                let id = execution
                    .as_str()
                    .ok_or_else(|| failure("invalid_execution"))?;
                if self
                    .control_execution(json!({"projectId":project,"executionId":id,
                    "action":"close_task","confirmed":true,"requestId":format!("delete-{}", id)}))
                    .await
                    .is_err()
                {
                    unconfirmed += 1;
                }
            }
        }
        // A stop that was refused or not confirmed does not end the pass: the purge itself
        // refuses every task that is not quiet and names it, and every other task is
        // deleted now instead of on some later retry.
        params["action"] = json!("delete_finish");
        let until = tokio::time::Instant::now() + Duration::from_secs(15);
        loop {
            let reply = self
                .machine_helper(
                    MachineCall {
                        op: call.op.clone(),
                        project_id: call.project_id.clone(),
                        params: params.clone(),
                    },
                    false,
                )
                .await?;
            let mut reply = reply;
            if unconfirmed > 0 && reply["ok"] == true && reply["result"]["done"] != true {
                if let Some(reason) = reply["result"]["reason"].as_str() {
                    reply["result"]["reason"] = json!(format!(
                        "{reason} {unconfirmed} run{} did not confirm its stop when asked.",
                        if unconfirmed == 1 { "" } else { "s" }
                    ));
                }
            }
            if reply["ok"] != true
                || reply["result"]["done"] == true
                || tokio::time::Instant::now() >= until
            {
                return Ok(reply);
            }
            *reached.lock().unwrap_or_else(|e| e.into_inner()) = Some(reply);
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }

    // These operations are not accepted through the machine RPC. The scheduler
    // invokes them via Rust, not by supplying a confirmation flag on the wire.
    pub(crate) async fn automatic_sprint_action(
        &self,
        project: &str,
        op: &str,
        params: Value,
    ) -> io::Result<Value> {
        let reply = self
            .machine_helper(
                MachineCall {
                    op: op.to_owned(),
                    project_id: Some(project.to_owned()),
                    params,
                },
                true,
            )
            .await?;
        if reply["result"]["changed"] == true || reply["result"]["done"] == true {
            self.sprint_wake.project(project);
            let _ = self
                .events
                .send(json!({"projectId":project,"type":"invalidation"}));
        }
        Ok(reply)
    }

    async fn machine_helper(&self, call: MachineCall, scheduler: bool) -> io::Result<Value> {
        let accepted = tokio::time::Instant::now();
        self.accepting()?;
        // A coordinator page is the session's own retained, cursor-paged history (see
        // `coordinator::read`); it is not one of the native owner's worker rows.
        let coordinator_page = call.op == "workers"
            && call.params["workerId"]
                .as_str()
                .is_some_and(|w| w.starts_with("coordinator:"));
        if !coordinator_page
            && matches!(
                call.op.as_str(),
                "product.read" | "product.facts" | "workers"
            )
        {
            let runtime = match call.project_id.as_ref() {
                Some(id) => {
                    let state = self.state.lock().await;
                    state.native.get(id).cloned().zip(
                        state
                            .projects
                            .iter()
                            .find(|p| &p.project_id == id)
                            .map(|p| p.canonical_root.clone()),
                    )
                }
                None => None,
            };
            if let Some((runtime, root)) = runtime {
                if call.op == "product.read" && call.params["attachments"] == true {
                    let project = call.project_id.clone().unwrap();
                    let task = call.params["taskId"]
                        .as_str()
                        .ok_or_else(|| failure("invalid_task"))?
                        .to_owned();
                    let mut files = json!({"attachments":runtime
                        .draft_attachments(project, task)
                        .await
                        .map_err(|e| failure(e.code()))?});
                    // The reply names each file; its body is stored here and read on request.
                    let state = self.config.state_dir.clone();
                    let files = tokio::task::spawn_blocking(move || {
                        attachment_files::externalize(&state, &mut files)
                            .map(|_| files["attachments"].take())
                            .map_err(|e| failure(e.code))
                    })
                    .await
                    .map_err(|_| failure("machine_tool_failed"))??;
                    return Ok(json!({"ok":true,"result":files}));
                }
                if call.op == "workers" {
                    // Worker rows alone: the saved overlay, its Git facts, the folder
                    // observation and the result reviews are product facts a worker read
                    // never returns. The project/store binding is still enforced first.
                    let bound = root.clone();
                    // An owner read: it waits for the disk however long that takes.
                    let check = tokio::task::spawn_blocking(move || {
                        let _disk = cortex_core::io_priority::raised();
                        let _waits = context::owner_read();
                        task_facts::materialized(&bound, "").map_err(|e| failure(e.code))
                    });
                    check.await.map_err(|_| failure("machine_tool_failed"))??;
                    let workers = runtime
                        .owner_workers(call.project_id.as_deref().unwrap(), call.params)
                        .await
                        .map_err(|e| failure(e.code()))?;
                    return Ok(json!({"ok":true,"result":workers}));
                }
                // The saved overlay alone misses every task created since it was last
                // written (no checkout, so a project-folder task read as Ready to merge
                // after a relaunch). Read it with the store's task options, on its own
                // thread so a slow filesystem or Git never holds the async reactor.
                // The folder observation results are compared with depends on neither:
                // it runs while they are read (see `owner_facts_observed`). A recent
                // observation of the unchanged folder is reused (`recent_observation`).
                let project = call.project_id.clone().unwrap();
                // Bounded per project: retries of a stalled read queue here, not as threads.
                // An owner read has no deadline: it waits for a slot, then for the read.
                let slot = project_read_slots(&project)
                    .acquire_owned()
                    .await
                    .map_err(|_| failure("service_stopping"))?;
                let observing = tokio::spawn(task_facts::recent_observation(root.clone()));
                let config = self.config.clone();
                // A deferring read (the screen's first read of what it shows) never waits
                // for the Ready-to-merge inspection or a slow folder observation: those parts
                // say they are pending, and the screen's next read settles them.
                let defer = call.params["defer"] == true;
                let read = tokio::task::spawn_blocking(move || -> io::Result<Value> {
                    let _slot = slot;
                    // The owner's read runs at the session's disk priority, not the
                    // lowest level the service unit gives task processes; restored after.
                    let _waits = context::owner_read();
                    let _disk = cortex_core::io_priority::raised();
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()?;
                    runtime
                        .block_on(task_facts::native_presented(
                            &root,
                            &config.state_dir,
                            &project,
                            &mut git::Git::for_service(&config).owner_read(),
                            defer,
                        ))
                        .map_err(|e| failure(e.code))
                });
                let saved = read
                    .await
                    .map_err(|_| failure("machine_tool_failed"))
                    .and_then(|r| r);
                let saved = match saved {
                    Ok(saved) => saved,
                    Err(e) => {
                        observing.abort();
                        return Err(e);
                    }
                };
                let facts = runtime
                    .owner_facts_observed(
                        call.project_id.as_deref().unwrap(),
                        saved,
                        call.params,
                        observing,
                    )
                    .await
                    .map_err(|e| failure(e.code()))?;
                return Ok(json!({"ok":true,"result":match call.op.as_str() {
                    "product.read" => facts["product"].clone(),
                    "workers" => facts["workers"].clone(),
                    _ => facts,
                }}));
            }
        }
        let native_supported = (scheduler
            && matches!(call.op.as_str(), "automatic.finish" | "automatic.queue"))
            || editor::handles(&call.op)
            || native::supported(&call.op)
            || matches!(call.op.as_str(), "product.read" | "product.facts")
            || call.op == "product.task" && task_actions::supported(&call.params)
            || call.op == "config.action"
            || call.op == "engine.connection" && engine_connection::supported(&call.params);
        if !native_supported {
            return Err(failure("unsupported_operation"));
        }
        // A server drafted in a project's editor is discovered against that project's registry.
        let scoped = PROJECT_OPERATIONS.contains(&call.op.as_str())
            || (call.op == "config.mcp.discover" && call.project_id.is_some());
        let (root, projects, archive_runtime) = {
            let state = self.state.lock().await;
            let root = if scoped {
                let id = call
                    .project_id
                    .as_ref()
                    .ok_or_else(|| failure("invalid_project"))?;
                Some(
                    state
                        .projects
                        .iter()
                        .find(|p| &p.project_id == id)
                        .ok_or_else(|| failure("project_not_found"))?
                        .canonical_root
                        .clone(),
                )
            } else {
                None
            };
            let projects = json!(state
                .projects
                .iter()
                .map(|p| json!({"id":p.project_id,"root":p.canonical_root,"name":p.display_name}))
                .collect::<Vec<_>>());
            let archive_runtime = if call.op == "product.task" && call.params["action"] == "archive" {
                call.project_id.as_ref().and_then(|id| state.native.get(id)).cloned()
            } else {
                None
            };
            (root, projects, archive_runtime)
        };
        if let Some(root) = &root {
            crate::project_guard::check(root)?;
        }
        // Reads, settings and repository inspections answer the owner's screen and start
        // no task process: they run at the session's disk priority (`io_priority`), and
        // they have no deadline (`owner_read`). Manual Accept also waits for its
        // reply, while remaining an action with its own bounded admission lane.
        let owner_read = owner_read(&call.op, &call.params);
        let owner_accept = workspace_protocol::read::owner_accept_op(&call.op, &call.params);
        let wait_for_reply = owner_read || owner_accept;
        let probe = call.op == workspace_protocol::mcp_marketplace::PROBE;
        let deadline = if probe {
            accepted + workspace_protocol::mcp_marketplace::WORK_BUDGET
        } else {
            tokio::time::Instant::now() + HELPER_DEADLINE
        };
        // Every read has a lane of its own, so a slow read never holds an action's slot.
        let slots = match call.op.as_str() {
            _ if owner_accept => self.helper.owner_accepts.clone(),
            _ if probe => self.helper.marketplace_slots.clone(),
            "overview" | "project.config.read" | "config.read" => self.helper.settings.clone(),
            "repo.snapshot" => self.helper.inspections.clone(),
            "product.sprint" if call.params["action"] == "live_graph" => self.helper.reads.clone(),
            "engine.connection" if call.params["action"] == "login_command" => {
                self.helper.inspections.clone()
            }
            "repo.file" | "repo.file.lease.status" | "repo.locate" | "repo.list" | "repo.skills" | "repo.context"
            | "product.read" | "product.facts" | "product.board" | "workers" | "command.output" => self.helper.reads.clone(),
            _ => self.helper.actions.clone(),
        };
        let background_fetch = call.op == "git" && call.params["action"] == "fetch_background";
        let sprint_link = call.op == "product.task" && call.params["action"] == "sprint";
        let slot = if background_fetch {
            match slots.try_acquire_owned() {
                Ok(slot) => slot,
                Err(_) => return Ok(json!({"ok":true,"result":{"fetched":false,"reason":"busy"}})),
            }
        } else if sprint_link {
            // Membership updates need neither a generic Git slot nor an
            // unbounded queue of threads blocked on the machine-state lock.
            self.helper.sprint_links.clone().try_acquire_owned()
                .map_err(|_| failure("machine_busy"))?
        } else if wait_for_reply {
            // Owner reads and manual Accept wait for their own lane.
            slots.acquire_owned().await.map_err(|_| failure("service_stopping"))?
        } else {
            tokio::time::timeout_at(deadline, slots.acquire_owned())
                .await
                .map_err(|_| failure("machine_busy"))?
                .map_err(|_| failure("service_stopping"))?
        };
        let config = self.config.clone();
        let state = config.state_dir.clone();
        let editor = self.editor.clone();
        let probes = self.helper.marketplace_probes.clone();
        let observe_relocation = (call.op == "repo.file.lease.acquire")
            .then(|| self.relocation_observer(call.project_id.clone().unwrap_or_default()));
        // A sprint deletion pass can outlive the caller that asked for it (its bounded owner
        // action may answer first, and a purge in progress is never cut short). Whatever it
        // changed is announced when it ends, so no screen keeps a read from part-way through.
        let deletion_pass = (call.op == "product.sprint" && call.params["action"] == "delete_finish")
            .then(|| (self.events.clone(), call.project_id.clone().unwrap_or_default()));
        let (mut send, receive) = tokio::sync::oneshot::channel();
        // Bounded native lanes retain their permit even if a filesystem call is stuck.
        // A stuck mount cannot occupy the async reactor or delay runtime shutdown.
        std::thread::Builder::new().name("machine-native".into()).spawn(move || {
            let _slot = slot;
            let _disk = owner_read.then(cortex_core::io_priority::raised);
            let _waits = owner_read.then(context::owner_read);
            let result = (|| {
                if (owner_accept || probe) && send.is_closed() {
                    return Err(failure("machine_tool_cancelled"));
                }
                let intent = if !background_fetch && matches!(call.op.as_str(), "git" | "git_init") {
                    if send.is_closed() { return Err(failure("machine_tool_cancelled")); }
                    match ledger::Intent::begin(&state, &call.op, call.project_id.as_deref().unwrap_or(""), root.as_deref(), &call.params) {
                        Ok(ledger::Begin::Replay(reply)) => return Ok(reply),
                        Ok(ledger::Begin::Run(intent)) => Some(intent),
                        Err(error) => return Ok(native::envelope(Err(error))),
                    }
                } else {None};
                let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
                let result = runtime.block_on(async {
                    // Other actions still use the ordinary deadline.
                    let until = async {
                        if wait_for_reply { std::future::pending::<()>().await } else { tokio::time::sleep_until(deadline).await }
                    };
                    tokio::select! {
                        reply = async {
                            slow_read(&call.op);
                            let project = call.project_id.as_deref().unwrap_or("");
                            if editor::handles(&call.op) {
                                let root = root.as_deref().ok_or_else(|| native::refuse("project_required", "Unknown project."))?;
                                let git = git::Git::for_service(&config);
                                let mut git = if owner_read { git.owner_read() } else { git };
                                editor::run(&editor, &call.op, root, &state, project, &call.params, &mut git, observe_relocation).await
                            } else if call.op == "product.task" && call.params["action"] == "archive" {
                                let root = root.as_deref().ok_or_else(|| native::refuse("project_required", "Unknown project."))?;
                                task_actions::run_archive(root, project, &state, &call.params, archive_runtime.as_ref()).await
                            } else if probe {
                                probes.probe(&config, call.project_id.is_some(), &call.params, deadline.into_std()).await
                            } else if call.op == "config.mcp.marketplace.install" {
                                probes.install(&config, call.project_id.is_some(), &call.params, deadline.into_std())
                            } else {
                                native::run(&call.op, root.as_deref(), project, &state, &call.params, &projects, &config, None, deadline.into_std()).await
                            }
                        } => reply,
                        _ = until => Err(native::refuse("machine_tool_timeout",
                            "The operation deadline expired. A write may have completed; inspect before retrying.")),
                        _ = send.closed(), if !probe => Err(native::refuse("machine_tool_cancelled",
                            "The caller disconnected. Read the current state before retrying a write.")),
                    }
                });
                // The retained wrapper emitted no JSON for AttributeError; clients
                // received this ordinary RPC error. Preserve that envelope without
                // crashing a helper/thread or exposing exception details.
                if result.as_ref().is_err_and(|e| e.code == "machine_tool_failed"
                    && ((call.op == "config.save" && e.message == "AttributeError")
                        || e.message == native::UNCAUGHT_ATTRIBUTE_ERROR
                        || (call.op == "engine.connection" && e.message == "InstallUnresolvable"))) {
                    return Err(failure("machine_tool_failed"));
                }
                let mut reply = native::envelope(result);
                if let Some((events, project)) = &deletion_pass {
                    let progressed = reply["result"].as_object_mut().and_then(|r| r.remove("progressed"));
                    if reply["ok"] == true && progressed == Some(Value::Bool(true)) {
                        let _ = events.send(json!({"projectId":project,"type":"invalidation"}));
                    }
                }
                if let Some(intent) = intent {
                    if intent.finish(&state, &reply).is_err() {
                        return Err(failure("machine_outcome_unknown"));
                    }
                }
                let _ = settings::service_log(&state, if reply["ok"]==true {"helper_ok"}else{"helper_refused"});
                io::Result::Ok(reply)
            })();
            let _ = send.send(result);
        })?;
        // Manual Accept and owner reads wait for the helper's reply.
        let reply = if wait_for_reply {
            receive.await.map_err(|_| failure("machine_tool_failed"))??
        } else {
            tokio::time::timeout_at(deadline, receive)
                .await
                .map_err(|_| failure("machine_tool_timeout"))?
                .map_err(|_| failure("machine_tool_failed"))??
        };
        Ok(reply)
    }
}

#[cfg(test)]
mod lane_tests {
    use super::*;
    use crate::{Config, LaunchSpec, Service};
    /// The first screen waits for the machine's settings. They are read from local files, so a repository inspection that holds
    /// every inspection slot (a slow Git call on a large or remote-backed project) must not make them wait or refuse.
    #[tokio::test]
    async fn settings_reads_do_not_queue_behind_busy_repository_inspections() {
        let base = std::env::temp_dir().join(format!("cw-lanes-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        std::fs::set_permissions(&base, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .unwrap();
        let service = Service::bind(Config {
            runtime_dir: base.join("runtime"),
            state_dir: base.join("state"),
            allowed_root: base.clone(),
            launch: LaunchSpec::bare(),
            request_timeout: Duration::from_secs(30),
            shutdown_timeout: Duration::from_millis(100),
            event_capacity: 16,
        })
        .await
        .unwrap();
        let held = service
            .helper
            .inspections
            .clone()
            .acquire_many_owned(2)
            .await
            .unwrap();
        let reply = tokio::time::timeout(
            Duration::from_secs(5),
            service.machine(MachineCall {
                op: "overview".into(),
                project_id: None,
                params: json!({}),
            }),
        )
        .await
        .expect("a settings read waited for a repository inspection slot")
        .unwrap();
        assert_eq!(reply["ok"], true, "{reply}");
        drop(held);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A slow read is never refused for being slow: it waits for its lane's slot past the
    /// action deadline (no `machine_busy`), and a read that itself runs past the deadline
    /// answers when it completes (no `machine_tool_timeout`). The clock is paused, so the
    /// deadline passes in virtual time while the read is held.
    #[tokio::test(start_paused = true)]
    async fn a_read_slower_than_the_action_deadline_completes() {
        let base = std::env::temp_dir().join(format!("cw-slow-read-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        std::fs::set_permissions(&base, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .unwrap();
        let service = Service::bind(Config {
            runtime_dir: base.join("runtime"),
            state_dir: base.join("state"),
            allowed_root: base.clone(),
            launch: LaunchSpec::bare(),
            request_timeout: Duration::from_secs(30),
            shutdown_timeout: Duration::from_millis(100),
            event_capacity: 16,
        })
        .await
        .unwrap();
        let read = || {
            service.machine(MachineCall {
                op: "overview".into(),
                project_id: None,
                params: json!({}),
            })
        };
        // Every settings slot is held for twice the deadline: the read queues, then runs.
        let held = service.helper.settings.clone().acquire_many_owned(2).await.unwrap();
        let began = tokio::time::Instant::now();
        let (reply, ()) = tokio::join!(read(), async {
            tokio::time::sleep(HELPER_DEADLINE * 2).await;
            drop(held);
        });
        assert!(began.elapsed() >= HELPER_DEADLINE * 2);
        assert_eq!(reply.unwrap()["ok"], true);
        // The read itself is slow: the deadline passes while it runs, and it still answers.
        *READ_DELAY.lock().unwrap() = Some(("overview", Duration::from_millis(300)));
        let began = tokio::time::Instant::now();
        let (reply, ()) = tokio::join!(read(), tokio::time::sleep(HELPER_DEADLINE * 2));
        *READ_DELAY.lock().unwrap() = None;
        assert!(began.elapsed() >= HELPER_DEADLINE * 2);
        assert_eq!(reply.unwrap()["ok"], true);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test(start_paused = true)]
    async fn owner_accept_waits_past_the_previous_queue_and_execution_deadline() {
        let base = std::env::temp_dir().join(format!("cw-slow-accept-{}", crate::identity().unwrap()));
        std::fs::create_dir(&base).unwrap();
        std::fs::set_permissions(&base, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        let project = base.join("project");
        std::fs::create_dir(&project).unwrap();
        let service = Service::bind(Config {
            runtime_dir: base.join("runtime"),
            state_dir: base.join("state"),
            allowed_root: base.clone(),
            launch: LaunchSpec::bare(),
            request_timeout: Duration::from_secs(30),
            shutdown_timeout: Duration::from_millis(100),
            event_capacity: 16,
        }).await.unwrap();
        let registered = service.register(&project, "Disposable").await.unwrap();
        let project_id = registered["projectId"].as_str().unwrap().to_owned();
        let accept = || service.machine(MachineCall {
            op: "product.task".into(),
            project_id: Some(project_id.clone()),
            params: json!({"action":"accept"}),
        });
        let held = service.helper.owner_accepts.clone().acquire_owned().await.unwrap();
        let ordinary = service.helper.actions.clone().acquire_many_owned(4).await.unwrap();
        let (reply, ()) = tokio::join!(accept(), async {
            tokio::time::sleep(HELPER_DEADLINE * 2).await;
            drop(held);
        });
        assert_eq!(reply.unwrap()["code"], "invalid_task");
        *READ_DELAY.lock().unwrap() = Some(("product.task", Duration::from_millis(300)));
        let (result, ()) = tokio::join!(accept(), tokio::time::sleep(HELPER_DEADLINE * 2));
        *READ_DELAY.lock().unwrap() = None;
        assert_eq!(result.unwrap()["code"], "invalid_task");

        let held = service.helper.owner_accepts.clone().acquire_owned().await.unwrap();
        // Virtual time is for the lane deadlines, not for scheduling socket I/O.
        // Wait for the request bytes to be readable before polling the client
        // into the held lane; do not guess readiness with a sleep.
        tokio::time::resume();
        let (mut peer, socket) = tokio::net::UnixStream::pair().unwrap();
        crate::write_frame(&mut peer, &json!({
            "jsonrpc":"2.0","id":1,"method":"machine.call",
            "params":{"op":"product.task","projectId":project_id,"params":{"action":"accept"}}
        })).await.unwrap();
        socket.readable().await.unwrap();
        let client = service.clone().client(socket);
        tokio::pin!(client);
        std::future::poll_fn(|cx| {
            assert!(std::future::Future::poll(client.as_mut(), cx).is_pending());
            std::task::Poll::Ready(())
        }).await;
        drop(peer);
        tokio::time::timeout(Duration::from_secs(1), client)
            .await
            .expect("client did not cancel an Accept queued at disconnect")
            .unwrap();
        drop(held);
        assert_eq!(service.helper.owner_accepts.available_permits(), 1);
        drop(ordinary);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn reads_have_no_deadline_and_actions_keep_theirs() {
        for op in ["product.read", "product.facts", "product.board", "workers", "repo.snapshot", "repo.context", "config.read"] {
            assert!(owner_read(op, &json!({})), "{op}");
        }
        assert!(owner_read("product.sprint", &json!({"action":"live_graph"})));
        for (op, action) in [("product.sprint", "delete"), ("product.task", "close"), ("git", "push"), ("config.save", "")] {
            assert!(!owner_read(op, &json!({"action":action})), "{op} {action}");
        }
    }

    /// A project whose saved-facts reads are stalled on its disk holds at most
    /// `PROJECT_READS` threads: further retries wait for a slot instead of starting
    /// another blocked read, and another project's reads never wait for its slots.
    #[tokio::test]
    async fn stalled_project_reads_are_bounded_per_project() {
        let stalled = format!("wp_stalled_{}", std::process::id());
        let other = format!("wp_other_{}", std::process::id());
        let held = project_read_slots(&stalled)
            .acquire_many_owned(PROJECT_READS as u32)
            .await
            .unwrap();
        assert!(
            project_read_slots(&stalled).try_acquire_owned().is_err(),
            "the same project shares one bounded set of slots"
        );
        let free = project_read_slots(&other)
            .try_acquire_many_owned(PROJECT_READS as u32)
            .expect("another project's reads do not share the stalled project's slots");
        drop(free);
        drop(held);
        assert!(project_read_slots(&stalled).try_acquire_owned().is_ok());
    }
}
