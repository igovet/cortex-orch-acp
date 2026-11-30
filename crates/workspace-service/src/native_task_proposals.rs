//! Workspace task proposals. A model can ask; only the exact, current owner
//! decision can cause a saved-draft write. No new command or Start authority.
use crate::{
    machine::{native, settings, sprint_live, sprint_materialize},
    native_owner_decisions::{self, Owner},
};
use cortex_core::{
    channels::{self, Credential, Identity},
    permission_decisions as pd,
    store::executor::StoreExecutor,
    workspace::{self, edits::Change, BatchDraft},
    CoreError, CoreResult, OpenMode, ProjectKey, Store,
};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub(super) const CREATE: &str = "workspace_task_create_propose";
pub(super) const EDIT: &str = "workspace_task_edit_propose";
const REQUEST: &str = "internal.workspace.task.proposal";
const UNAVAILABLE: CoreError = CoreError::Refused("task_proposal_target_unavailable");
const STALE: CoreError = CoreError::Refused("task_proposal_stale");
const INVALID: CoreError = CoreError::Refused("invalid_arguments");
const NOT_APPROVED: CoreError = CoreError::Refused("task_proposal_not_approved");

pub(super) fn supports(name: &str) -> bool {
    matches!(name, CREATE | EDIT)
}

fn digest(value: &Value) -> String {
    format!("{:x}", Sha256::digest(value.to_string().as_bytes()))
}

fn attachment_preview(value: &Value) -> Value {
    value.as_array().map_or_else(|| value.clone(), |items| {
        Value::Array(items.iter().map(|item| {
            json!({
                "name": item["name"],
                "mimeType": item["mimeType"],
                "encoded_bytes": item["data"].as_str().map(str::len),
                "data_sha256": item["data"].as_str().map(|data| format!("{:x}", Sha256::digest(data.as_bytes())))
            })
        }).collect())
    })
}

fn presentation(value: &Value) -> Value {
    let mut shown = value.clone();
    if let Some(attachments) = shown.get_mut("attachments") {
        *attachments = attachment_preview(attachments);
    }
    shown
}

fn machine_error(error: native::Refused) -> CoreError {
    CoreError::Refused(error.code)
}

#[derive(Clone)]
struct Proposal {
    edit: bool,
    args: Value,
    patch: Value,
}
impl Proposal {
    fn new(name: &str, args: Value) -> CoreResult<Self> {
        let edit = name == EDIT;
        for field in ["project_id", "task_id", "sprint_id"] {
            if let Some(id) = args[field].as_str() {
                workspace_protocol::core::identity(id).map_err(CoreError::Refused)?;
            }
        }
        let mut patch = json!({});
        for field in [
            "title",
            "description",
            "attachments",
            "settings",
            "checkout",
        ] {
            if let Some(value) = args.get(field) {
                patch[field] = match field {
                    "title" => json!(value
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .ok_or(INVALID)?
                        .trim()),
                    "description" if value.as_str().is_none_or(|s| s.trim().is_empty()) => {
                        return Err(INVALID)
                    }
                    "checkout" => json!({"kind":value}),
                    _ => value.clone(),
                };
            }
        }
        if let Some(files) = patch.get("attachments") {
            cortex_core::input::capture_from_wire(files)?;
        }
        if patch == json!({})
            || (!edit && (!patch["title"].is_string() || !patch["description"].is_string()))
        {
            return Err(INVALID);
        }
        let mut wire = patch.clone();
        wire.as_object_mut().ok_or(INVALID)?.remove("title");
        if wire["description"].is_null() {
            wire["description"] = json!("validation only");
        }
        workspace_protocol::validate("CreatePayload", &wire).map_err(|_| INVALID)?;
        Ok(Self { edit, args, patch })
    }
}

struct Source {
    project: String,
    root: String,
    name: String,
    task: String,
    catalog_version: i64,
    registration: String,
    revision: i64,
    requirements: i64,
}

fn source(
    db: &Connection,
    state: &Path,
    key: &ProjectKey,
    credential: &Credential,
    expected: &Identity,
    proposal: &Proposal,
) -> CoreResult<Source> {
    let current = channels::authenticate(db, &credential.channel_id, credential.secret(), true)?;
    if &current != expected
        || !(current.role == "coordinator" && current.stage.is_none()
            || current.role == "worker" && current.stage.as_deref() == Some("execution"))
    {
        return Err(CoreError::Refused("channel_identity_changed"));
    }
    let root = key.checkout_root().to_str().ok_or(UNAVAILABLE)?;
    let binding = db.query_row(
        "SELECT p.project_id,w.task_id,p.activated_at,r.revision,coalesce(o.requirement_revision,0),
         coalesce((SELECT max(d.sequence) FROM workspace_tasks d WHERE d.project_id=p.project_id),0)
         FROM workspace_executions e JOIN workspace_tasks w ON w.task_id=e.task_id AND w.execution_id=e.execution_id
         JOIN workspace_projects p ON p.project_id=w.project_id
         JOIN tasks t ON t.id=e.runtime_task_id AND t.project_root=p.project_root
         JOIN runtime_tasks r ON r.task_id=t.id LEFT JOIN task_orchestration o ON o.task_id=t.id
         JOIN acp_host_sessions s ON s.session_id=e.acp_session_id AND s.task_id=t.id AND s.project_root=p.project_root
         WHERE e.runtime_task_id=? AND p.project_root=? AND p.activated_by=? AND e.owner_epoch=?",
        (&current.task, root, crate::actor(), current.epoch),
        |row| Ok((row.get::<_, String>(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?)),
    ).optional()?.ok_or(UNAVAILABLE)?;
    let (project, task, registration, revision, requirements, catalog_version) = binding;
    if proposal.args["project_id"]
        .as_str()
        .is_some_and(|id| id != project)
    {
        return Err(UNAVAILABLE);
    }
    let registry = crate::local::read_registry(&state.join("projects.json"))?;
    let mut entries = registry.iter().filter(|p| p.project_id == project);
    let registered = entries.next().ok_or(UNAVAILABLE)?;
    if entries.next().is_some() || registered.canonical_root != key.checkout_root() {
        return Err(UNAVAILABLE);
    }
    crate::local::canonical_directory(&registered.canonical_root)?;
    Ok(Source {
        project,
        root: root.into(),
        name: registered.display_name.clone(),
        task,
        catalog_version,
        registration,
        revision,
        requirements,
    })
}

struct Selection {
    source: Source,
    task: String,
    started: bool,
    sprint: Option<(usize, Value)>,
    payload: Value,
    preview: Value,
    fingerprint: String,
}

fn started_binding(record: &Value, execution: &str, options: &Value) -> Value {
    json!({"execution_id": execution, "title": record["title"],
        "title_state": record["titleState"], "draft_title": options["draftTitle"],
        "status": record["status"], "planning": record["planning"],
        "archive": record["archive"], "purged": record["purged"]})
}

fn select(
    db: &Connection,
    source: Source,
    product: &Value,
    proposal: &Proposal,
    new_id: &str,
    enforce_version: bool,
) -> CoreResult<Selection> {
    let task = if proposal.edit {
        proposal.args["task_id"].as_str().ok_or(INVALID)?
    } else {
        new_id
    };
    let record = &product["tasks"][task];
    let sprint_id = if proposal.edit {
        record["sprintId"].as_str()
    } else {
        proposal.args["sprint_id"].as_str()
    };
    let sprint = if let Some(id) = sprint_id {
        let index =
            sprint_live::sprint_index(product, &source.project, id).map_err(|_| UNAVAILABLE)?;
        let sprint = &product["sprints"][index];
        let members = sprint["taskIds"].as_array().ok_or(UNAVAILABLE)?;
        if !sprint_live::open_sprint(sprint)
            || sprint["planning"] != "created"
            || (proposal.edit && members.iter().filter(|id| *id == task).count() != 1)
            || (!proposal.edit && (members.len() >= 1000 || members.iter().any(|id| id == task)))
        {
            return Err(UNAVAILABLE);
        }
        Some((index, sprint.clone()))
    } else {
        if proposal.edit
            && product["sprints"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|sprint| {
                    sprint["taskIds"]
                        .as_array()
                        .is_some_and(|ids| ids.iter().any(|id| id == task))
                })
        {
            return Err(UNAVAILABLE);
        }
        None
    };
    let mut payload = proposal.patch.clone();
    let mut before = json!({});
    let target_version;
    let mut started = false;
    let mut binding = Value::Null;
    if proposal.edit {
        if (!record["archive"].is_null() && record["archive"] != false)
            || (!record["purged"].is_null() && record["purged"] != false)
            || matches!(
                record["status"].as_str(),
                Some("done" | "closed_unverified")
            )
        {
            return Err(UNAVAILABLE);
        }
        let (execution, version, owner_epoch, description, options): (Option<String>, i64, Option<i64>, String, Option<String>) = db
            .query_row(
                "SELECT w.execution_id,w.version,e.owner_epoch,w.description,o.options_json FROM workspace_tasks w
             LEFT JOIN workspace_executions e ON e.execution_id=w.execution_id AND e.task_id=w.task_id
             LEFT JOIN workspace_task_options o USING(task_id)
             WHERE w.project_id=? AND w.task_id=?",
                (&source.project, task),
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
            )
            .optional()?
            .ok_or(UNAVAILABLE)?;
        started = execution.is_some()
            || db.query_row(
                "SELECT EXISTS(SELECT 1 FROM workspace_starts WHERE task_id=?)",
                [task],
                |row| row.get::<_, bool>(0),
            )?;
        if record["planning"] == true && !started {
            return Err(UNAVAILABLE);
        }
        if started
            && proposal
                .patch
                .as_object()
                .is_none_or(|fields| fields.keys().any(|field| field != "title"))
        {
            return Err(UNAVAILABLE);
        }
        let options: Value = options
            .map(|v| serde_json::from_str(&v))
            .transpose()?
            .unwrap_or_else(|| json!({}));
        let rename_version = execution.as_deref().zip(owner_epoch).map(|(id, epoch)| {
            let marker = options["startedRenameMarker"].as_i64().unwrap_or(0);
            workspace::edits::started_rename_version(id, epoch, marker)
        });
        let expected = proposal.args["expected_version"].as_str().ok_or(INVALID)?;
        if (enforce_version || !started) && expected != version.to_string()
            && (!started || Some(expected) != rename_version.as_deref()) {
            return Err(STALE);
        }
        for field in [
            "title",
            "description",
            "attachments",
            "checkout",
            "settings",
        ] {
            if payload.get(field).is_some() {
                before[field] = match field {
                    "title" => options
                        .get("draftTitle")
                        .unwrap_or(&record["title"])
                        .clone(),
                    "description" => json!(description),
                    _ => options[field].clone(),
                };
            }
        }
        target_version = if started {
            rename_version.clone().unwrap_or_else(|| version.to_string())
        } else { version.to_string() };
        if started {
            binding = json!({"base": started_binding(record, execution.as_deref().ok_or(UNAVAILABLE)?, &options), "rename_version": rename_version});
        }
    } else {
        if let Some((_, sprint)) = &sprint {
            if let Some(kind) = sprint["checkout"]["kind"].as_str() {
                if payload["checkout"]["kind"]
                    .as_str()
                    .is_some_and(|requested| requested != kind)
                {
                    return Err(CoreError::Refused("task_proposal_checkout_conflict"));
                }
                payload["checkout"] = json!({"kind":kind});
            }
        }
        if payload["checkout"].is_null() {
            payload["checkout"] = json!({"kind":"main"});
        }
        // Project readback versions also count permission-card updates, which
        // must not make their own approvals stale. Bind the saved draft catalog
        // or the exact sprint instead.
        target_version = sprint.as_ref().map_or_else(
            || source.catalog_version.to_string(),
            |(_, sprint)| digest(sprint),
        );
    }
    if proposal.edit
        && payload["checkout"]["kind"] == "worktree"
        && sprint.as_ref().is_some_and(|(_, sprint)| {
            sprint["runMode"] == "automatic" && sprint["checkout"]["shared"] != true
        })
    {
        return Err(CoreError::Refused("task_proposal_checkout_conflict"));
    }
    let preview = json!({
        "action": if proposal.edit && started {"Rename started Workspace task"} else if proposal.edit {"Edit saved draft"} else {"Create saved draft"},
        "project": {"name":source.name,"id":source.project},
        "task_id":task,
        "version":target_version,
        "version_of":if proposal.edit {"task"} else if sprint.is_some() {"sprint"} else {"project draft catalog"},
        "sprint": sprint.as_ref().map(|(_, s)| json!({"id":s["id"],"title":s["title"],"target_branch":s["targetBranch"]})),
        "before":presentation(&before),
        "proposed":presentation(&payload),
        "queue_effect":if !proposal.edit && sprint.is_some() {
            "Adds one task at the end, without dependencies. The existing sprint queue may start it."
        } else { "Does not start work or change sprint membership." },
    });
    // Bind the actual saved sprint and draft record as well as the readable
    // proposal. No hashing of private file bodies or unrelated projects.
    let fingerprint = digest(&json!([
        preview,
        payload,
        before,
        sprint.as_ref().map(|(_, s)| s),
        if started { binding } else { record.clone() },
        source.task,
        source.root,
        source.registration,
        source.revision,
        source.requirements
    ]));
    Ok(Selection {
        source,
        task: task.into(),
        started: proposal.edit && started,
        sprint,
        payload,
        preview,
        fingerprint,
    })
}

fn open(key: &ProjectKey) -> CoreResult<Store> {
    Store::open(key.clone(), OpenMode::RuntimeValidate)
}

struct Request {
    key: ProjectKey,
    state: PathBuf,
    credential: Credential,
    identity: Identity,
    proposal: Proposal,
    token: String,
    draft: String,
}
impl Request {
    fn selection(&self, db: &Connection, product: &Value) -> CoreResult<Selection> {
        select(
            db,
            source(
                db,
                &self.state,
                &self.key,
                &self.credential,
                &self.identity,
                &self.proposal,
            )?,
            product,
            &self.proposal,
            &self.draft,
            true,
        )
    }

    fn current_product(&self, store: &Store) -> CoreResult<Value> {
        let project = store.read(|db| {
            source(
                db,
                &self.state,
                &self.key,
                &self.credential,
                &self.identity,
                &self.proposal,
            )
        })?;
        crate::native_related::product(store, &self.state, &project.project)
    }

    fn reserve(&self) -> CoreResult<Selection> {
        let store = open(&self.key)?;
        let _lock = settings::Lock::new(&self.state, "machine.lock").map_err(machine_error)?;
        let product = self.current_product(&store)?;
        store.write(|db| {
            let selected = select(
                db,
                source(db, &self.state, &self.key, &self.credential, &self.identity, &self.proposal)?,
                &product,
                &self.proposal,
                &self.draft,
                false,
            )?;
            let count = db.execute(
                "INSERT OR IGNORE INTO workspace_requests(project_id,actor_id,request_id,operation,digest,receipt_json)
                 VALUES (?,?,?,?,?,'{}')",
                (&selected.source.project, crate::actor(), &self.token, REQUEST, &selected.fingerprint),
            )?;
            if count != 1 {
                return Err(CoreError::Refused("task_proposal_request_used"));
            }
            Ok(selected)
        })
    }

    fn apply(&self, approved: &Selection) -> CoreResult<Value> {
        let store = open(&self.key)?;
        let _lock = settings::Lock::new(&self.state, "machine.lock").map_err(machine_error)?;
        let mut product = self.current_product(&store)?;
        let path =
            native::product_path(&self.state, &approved.source.project).map_err(machine_error)?;
        let mut staged = false;
        let mut rename_staged = false;
        let result = store.write(|db| {
            let selected = self.selection(db, &product)?;
            if selected.fingerprint != approved.fingerprint {
                return Err(STALE);
            }
            let project = &selected.source.project;
            let actor = crate::actor();
            let task = &selected.task;
            let prefix = format!("{}{}:{}:", pd::DEDUP_PREFIX, self.credential.channel_id, self.token);
            let decision: Option<String> = db.query_row(
                "SELECT id FROM pending_questions WHERE task_id=? AND assignment_ref IS ?
                   AND substr(dedup_key,1,length(?))=? AND status='answered'
                   AND answer_text=? AND answer_source='owner_permission'",
                (&self.identity.task, &self.identity.assignment, &prefix, &prefix, pd::ALLOWED), |row| row.get(0),
            ).optional()?;
            let decision = decision.ok_or(NOT_APPROVED)?;
            let (details, _) = pd::details_tx(db, &self.identity.task, &decision)?;
            if details["proposal_digest"] != approved.fingerprint || details["channel_id"] != self.credential.channel_id {
                return Err(NOT_APPROVED);
            }
            // Consume only once, in the transaction that applies the approved effect.
            let count = db.execute(
                "UPDATE workspace_requests SET receipt_json=? WHERE project_id=? AND actor_id=? AND request_id=?
                 AND operation=? AND digest=? AND receipt_json='{}'",
                (json!({"task_id":task,"decision_id":decision}).to_string(), project, &actor, &self.token, REQUEST, &approved.fingerprint),
            )?;
            if count != 1 {
                return Err(CoreError::Refused("task_proposal_request_used"));
            }
            let version = if self.proposal.edit && selected.started {
                let previous = product["tasks"].get(task).and_then(Value::as_object)
                    .map(|record| json!({"title":record.get("title").cloned().unwrap_or(Value::Null),
                        "titleState":record.get("titleState").cloned().unwrap_or(Value::Null)}))
                    .ok_or(UNAVAILABLE)?;
                let version = workspace::edits::change_tx(
                    db,
                    &selected.source.root,
                    project,
                    task,
                    Change::Rename(self.proposal.patch["title"].as_str().ok_or(INVALID)?),
                )?
                .ok_or(UNAVAILABLE)?;
                let record = product["tasks"].get_mut(task).ok_or(UNAVAILABLE)?;
                record["title"] = self.proposal.patch["title"].clone();
                record["titleState"] = json!("user");
                let rename_token = format!("rename-{}", self.token);
                let fingerprint = sprint_materialize::stage_task_rename(
                    &mut product, &selected.source.root, task, &rename_token, previous,
                );
                sprint_materialize::record_task_rename_receipt(
                    db, project, &actor, &rename_token, &fingerprint,
                )?;
                settings::write_json(&path, &product).map_err(machine_error)?;
                rename_staged = true;
                version
            } else if self.proposal.edit {
                workspace::edits::change_tx(db, &selected.source.root, project, task, Change::Edit {
                    expected: self.proposal.args["expected_version"].as_str().ok_or(INVALID)?,
                    payload: &selected.payload,
                })?.ok_or(UNAVAILABLE)?
            } else {
                let mut options = selected.payload.clone();
                let opts = options.as_object_mut().ok_or(INVALID)?;
                opts.remove("description");
                let attachments = opts.remove("attachments");
                let title = opts.remove("title").ok_or(INVALID)?;
                opts.insert("draftTitle".into(), title.clone());
                let count = workspace::create_drafts_tx(db, &selected.source.root, project, &actor, &[BatchDraft {
                    task_id: task, description: selected.payload["description"].as_str().ok_or(INVALID)?,
                    options: &options, attachments: attachments.as_ref(),
                }])?;
                if count != 1 {
                    return Err(CoreError::Refused("payload_conflict"));
                }
                if let Some((index, sprint)) = selected.sprint {
                    product["sprints"][index]["taskIds"].as_array_mut().ok_or(UNAVAILABLE)?.push(json!(task));
                    if sprint["queueState"] == "complete" {
                        product["sprints"][index]["queueState"] = json!("paused");
                        product["sprints"][index]["pauseReason"] = json!("New task added. Continue the queue when ready.");
                    }
                    if product["tasks"].is_null() {
                        product["tasks"] = json!({});
                    }
                    let tasks = product["tasks"].as_object_mut().ok_or(UNAVAILABLE)?;
                    if tasks.insert(task.clone(), json!({"sprintId":sprint["id"],"dependencies":[],"planning":false,
                        "targetBranch":sprint["targetBranch"],"targetInherited":true,"title":title,"titleState":"user"})).is_some() {
                        return Err(CoreError::Refused("payload_conflict"));
                    }
                    let token = format!("roster-{}", self.token);
                    let fingerprint = sprint_materialize::stage_draft_addition(&mut product, &selected.source.root, &sprint, &token, task);
                    sprint_materialize::record_revision_receipt(db, project, &actor, &token, &fingerprint)?;
                    staged = true;
                    settings::write_json(&path, &product).map_err(machine_error)?;
                }
                "1".to_owned()
            };
            Ok(json!({"outcome":"recorded","project_id":project,"task_id":task,"version":version}))
        });
        if staged {
            sprint_materialize::finish_revision(
                &store,
                &path,
                &approved.source.project,
                &mut product,
                result.is_ok(),
            )
            .map_err(machine_error)?;
        }
        if rename_staged {
            sprint_materialize::finish_task_rename(
                &store, &path, &approved.source.project, &mut product, result.is_ok(),
            )
            .map_err(machine_error)?;
        }
        result
    }
}

pub(super) async fn execute(
    executor: &Arc<StoreExecutor>,
    state: Option<PathBuf>,
    credential: Credential,
    identity: Identity,
    name: &str,
    args: Value,
) -> CoreResult<Value> {
    let state = state.ok_or(UNAVAILABLE)?;
    let proposal = Proposal::new(name, args)?;
    let key = executor
        .read_store(|store| Ok(store.key().clone()))?
        .await
        .map_err(|_| CoreError::Refused("native_host_closed"))??;
    let id = digest(&json!([identity.task, proposal.args["request_key"]]));
    let request = Arc::new(Request {
        key,
        state,
        credential,
        identity,
        proposal,
        token: format!("task-proposal-{id}"),
        draft: format!("wt_{}", &id[..32]),
    });
    let prepare = Arc::clone(&request);
    let selected = tokio::task::spawn_blocking(move || prepare.reserve())
        .await
        .map_err(|_| CoreError::Refused("native_host_closed"))??;
    let title = if request.proposal.edit && selected.started {
        "Rename this Workspace task?"
    } else if request.proposal.edit {
        "Edit this saved Workspace draft?"
    } else {
        "Create this Workspace draft?"
    };
    let card = json!({"toolCall":{"title":title}});
    let allowed = native_owner_decisions::ask(executor, &request.credential, None, None, &request.token, &card,
        json!({"role":request.identity.role,"operation":name,"paths":[],"reason":"explicit_owner_approval",
            "why":serde_json::to_string_pretty(&selected.preview)?,"proposal_digest":selected.fingerprint})).await?;
    if allowed != Owner::Allowed {
        return Err(NOT_APPROVED);
    }
    tokio::task::spawn_blocking(move || request.apply(&selected))
        .await
        .map_err(|_| CoreError::Refused("native_host_closed"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(data: &str) -> Value {
        json!({"name":"brief.txt","mimeType":"text/plain","data":data})
    }

    #[test]
    fn proposal_attachment_is_part_of_exact_payload_and_invalid_input_is_refused() {
        let create = Proposal::new(
            CREATE,
            json!({"request_key":"create","title":"Draft","description":"Request","attachments":[file("aGk=")]}),
        )
        .unwrap();
        assert_eq!(create.patch["attachments"], json!([file("aGk=")]));
        let edit_without = Proposal::new(
            EDIT,
            json!({"request_key":"edit","task_id":"wt_123","expected_version":"1","title":"Renamed"}),
        )
        .unwrap();
        assert!(edit_without.patch.get("attachments").is_none());
        let invalid = Proposal::new(
            EDIT,
            json!({"request_key":"bad","task_id":"wt_123","expected_version":"1","attachments":[file("not-base64")]}),
        )
        .err()
        .expect("invalid attachment must refuse");
        assert_eq!(invalid.code(), "invalid_attachments");
    }

    #[test]
    fn started_binding_is_non_aba_across_outbox_and_execution_changes() {
        let record = json!({"title":"Before","titleState":"user","status":"open","planning":false,"archive":false,"purged":false});
        let options = json!({"draftTitle":"Before"});
        let stable = started_binding(&record, "exec-1", &options);
        assert_eq!(stable, started_binding(&record, "exec-1", &options));
        assert_ne!(stable, started_binding(&json!({"title":"After","titleState":"user","status":"open","planning":false,"archive":false,"purged":false}), "exec-1", &options));
        assert_ne!(stable, started_binding(&record, "exec-2", &options));
    }

}
