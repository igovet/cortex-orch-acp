//! Informational reads of registered Workspace projects; never a report-input receipt.
use cortex_core::{
    channels::Identity, store::documents::Publisher, CoreError, CoreResult, OpenMode, Store,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, path::Path};

/// Owner-authorized Workspace catalogue reads. This surface intentionally
/// never returns report markdown. Published report bodies are read only through
/// `read_report`.
pub(super) const TOOL: &str = "read_workspace_item";
const UNAVAILABLE: CoreError = CoreError::Refused("related_not_found_or_not_linked");
const AMBIGUOUS: CoreError = CoreError::Refused("related_identity_ambiguous");
const INVALID: CoreError = CoreError::Refused("invalid_arguments");
const MAX_PROJECTS: usize = 16;

/// Read the exact published report named by a native `read_report` call from
/// any registered project in this channel. This path is deliberately
/// read-only and does not create a page receipt in the caller's store.
pub(crate) fn read_report_content(
    store: &Store,
    state: &Path,
    _i: &Identity,
    args: &Value,
) -> CoreResult<Value> {
    let report_id = crate::native_documents::report_id(args)?;
    let explicit = args["project_id"].as_str();
    let projects = crate::local::read_registry(&state.join("projects.json"))?;
    let mut found: Option<(String, Value)> = None;
    for project in projects.iter().filter(|p| explicit.is_none_or(|id| id == p.project_id)) {
        crate::local::canonical_directory(&project.canonical_root)?;
        let key = crate::native_runtime::key(&project.canonical_root)?;
        if key.channel() != store.key().channel() {
            continue;
        }
        crate::project_guard::check(&project.canonical_root)?;
        let other = if key.checkout_root() == store.key().checkout_root() {
            None
        } else {
            match Store::open(key.clone(), OpenMode::LiveReadOnly) {
                Ok(other) => Some(other),
                Err(e) if crate::local::store_missing(&key, &e) => continue,
                Err(e) => return Err(e),
            }
        };
        let source = other.as_ref().unwrap_or(store);
        let root = project.canonical_root.to_str().ok_or(UNAVAILABLE)?;
        let opened: Option<(String, String)> = source.read(|db| Ok(db.query_row(
            "SELECT project_root,activated_by FROM workspace_projects WHERE project_id=?",
            [&project.project_id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?))?;
        match opened {
            Some((path, actor)) if path == root && actor == crate::actor() => {}
            Some(_) => return Err(UNAVAILABLE),
            None => continue,
        }
        let task: Option<String> = source.read(|db| Ok(db.query_row(
            "SELECT r.task_id FROM reports r JOIN tasks t ON t.id=r.task_id WHERE r.id=? AND t.project_root=? AND r.kind IN ('report','pipeline')",
            (&report_id,root), |r| r.get(0)).optional()?))?;
        let Some(task) = task else { continue };
        let publisher = Publisher::new(source);
        let count = args["limit"].as_u64().unwrap_or(4000) as usize;
        let page = if let Some(start) = args["start"].as_u64() {
            publisher.immutable_report_from(&task, &report_id, start, count)?
        } else {
            publisher.read_report(&task, &report_id, args["cursor"].as_str(), count)?
        };
        let metadata = source.read(|db| Ok(db.query_row(
            "SELECT e.title,e.summary,e.author,r.kind,e.size_bytes,coalesce(p.source_revision,0),coalesce(p.artifacts,'[]'),r.created_at,e.updated_at
             FROM reports r JOIN editions e ON e.report_id=r.id LEFT JOIN report_provenance p ON p.edition_sequence=e.sequence
             WHERE r.id=? AND r.task_id=? ORDER BY e.sequence DESC LIMIT 1",
            (&report_id, &task), |r| Ok(json!({
                "title":r.get::<_,String>(0)?,"summary":r.get::<_,String>(1)?,"author":r.get::<_,String>(2)?,
                "kind":r.get::<_,String>(3)?,"size_bytes":r.get::<_,i64>(4)?,"source_revision":r.get::<_,i64>(5)?,
                "artifacts":r.get::<_,String>(6)?,"created_at":r.get::<_,String>(7)?,"updated_at":r.get::<_,String>(8)?
            })))?))?;
        let mut value = json!({"report_id":report_id,"task_id":task,"markdown":page.markdown,"sha256":page.sha256,
            "total_characters":page.total_characters,"next_cursor":page.next_cursor});
        for (k,v) in metadata.as_object().unwrap() { value[k] = v.clone(); }
        value["artifacts"] = serde_json::from_str(metadata["artifacts"].as_str().unwrap_or("[]"))?;
        value["source_attachments"] = json!([]);
        if found.is_some() {
            return Err(CoreError::Refused("report_project_required"));
        }
        found = Some((project.project_id.clone(), value));
    }
    let final_projects = crate::local::read_registry(&state.join("projects.json"))?;
    if projects.iter().map(|p| (&p.project_id, &p.canonical_root)).ne(
        final_projects.iter().map(|p| (&p.project_id, &p.canonical_root))) {
        return Err(CoreError::Refused("related_registry_changed"));
    }
    found.map(|(_, value)| value).ok_or(CoreError::Refused("not_found"))
}

fn id_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| id_char(char::from(b)) && b.is_ascii())
}

#[derive(Clone, Copy)]
enum Target<'a> {
    Project,
    Sprint(&'a str),
    Task(&'a str),
}

fn target(args: &Value) -> CoreResult<Target<'_>> {
    match (
        args["sprint_id"].as_str(),
        args["task_id"].as_str(),
        args["report_id"].as_str(),
    ) {
        (Some(id), None, None) if valid_id(id) => Ok(Target::Sprint(id)),
        (None, Some(id), None) if valid_id(id) => Ok(Target::Task(id)),
        (None, None, None) if args["project_id"].is_string() => Ok(Target::Project),
        _ => Err(INVALID),
    }
}

/// Read links from owner-authored task input, never assignment/plan/report or
/// copied model output. Generated sprint work descriptions do not grant access.
fn owner_links(db: &Connection, task: &str) -> CoreResult<BTreeSet<String>> {
    let mut q = db.prepare(
        "SELECT goal FROM runtime_tasks WHERE task_id=?1 AND NOT EXISTS(
            SELECT 1 FROM runtime_events WHERE task_id=?1 AND type='NATIVE_START_ADMITTED'
            AND (json_type(payload_json,'$.options.sprintChatLanguage') IS NOT NULL
                 OR json_type(payload_json,'$.options.planningSprintId') IS NOT NULL))
         UNION ALL SELECT json_extract(payload_json,'$.text') FROM runtime_events
            WHERE task_id=?1 AND actor='runtime' AND type='USER_STEERING'
            AND json_type(payload_json,'$.text')='text'
         UNION ALL SELECT q.answer_text FROM pending_questions q WHERE q.task_id=?1
            AND q.answer_text IS NOT NULL AND EXISTS(SELECT 1 FROM runtime_events e
                WHERE e.task_id=?1 AND e.actor='runtime' AND e.type='USER_ANSWER_RECEIVED'
                AND json_extract(e.payload_json,'$.question_id')=q.id)",
    )?;
    let mut ids = BTreeSet::new();
    for text in q.query_map([task], |row| row.get::<_, String>(0))? {
        for id in text?
            .split(|c| !id_char(c))
            .filter(|id| valid_id(id) && id.contains('_'))
        {
            ids.insert(id.to_owned());
        }
    }
    Ok(ids)
}

struct Task {
    id: String,
    version: Option<i64>,
    rename_version: Option<String>,
    runtime: Option<String>,
    description: String,
    state: Option<String>,
}

fn workspace_task(
    db: &Connection,
    project: &str,
    root: &str,
    selector: &str,
) -> CoreResult<Option<Task>> {
    let mut stmt = db.prepare(
        "SELECT w.task_id, r.task_id, w.description, r.state, w.version, e.execution_id, e.owner_epoch, o.options_json FROM workspace_tasks w
         LEFT JOIN workspace_executions e ON e.execution_id=w.execution_id AND e.task_id=w.task_id
         LEFT JOIN workspace_task_options o USING(task_id)
         LEFT JOIN tasks t ON t.id=e.runtime_task_id AND t.project_root=?2
         LEFT JOIN runtime_tasks r ON r.task_id=t.id
         WHERE w.project_id=?1 AND (w.task_id=?3 OR e.runtime_task_id=?3) LIMIT 2",
    )?;
    let mut rows = stmt.query_map((project, root, selector), |r| {
        Ok(Task {
            id: r.get(0)?,
            runtime: r.get(1)?,
            description: r.get(2)?,
            state: r.get(3)?,
            version: r.get(4)?,
            rename_version: {
                let execution: Option<String> = r.get(5)?;
                let epoch: Option<i64> = r.get(6)?;
                let options: Option<String> = r.get(7)?;
                let marker = options.as_deref().and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                    .and_then(|value| value["startedRenameMarker"].as_i64()).unwrap_or(0);
                execution.zip(epoch).map(|(execution, epoch)| cortex_core::workspace::edits::started_rename_version(&execution, epoch, marker))
            },
        })
    })?;
    let first = rows.next().transpose()?;
    if rows.next().transpose()?.is_some() {
        return Err(AMBIGUOUS);
    }
    Ok(first)
}

fn task(db: &Connection, project: &str, root: &str, selector: &str) -> CoreResult<Option<Task>> {
    let workspace = workspace_task(db, project, root, selector)?;
    let standalone = db
        .query_row(
            "SELECT r.task_id,r.goal,r.state FROM runtime_tasks r JOIN tasks t ON t.id=r.task_id
         WHERE r.task_id=?1 AND t.project_root=?2 AND NOT EXISTS(
           SELECT 1 FROM workspace_executions e WHERE e.runtime_task_id=r.task_id)",
            (selector, root),
            |r| {
                let id: String = r.get(0)?;
                Ok(Task {
                    runtime: Some(id.clone()),
                    id,
                    version: None,
                    rename_version: None,
                    description: r.get(1)?,
                    state: r.get(2)?,
                })
            },
        )
        .optional()?;
    match (workspace, standalone) {
        (Some(_), Some(_)) => Err(AMBIGUOUS),
        (a, b) => Ok(a.or(b)),
    }
}

pub(super) fn product(store: &Store, state: &Path, project: &str) -> CoreResult<Value> {
    let path = crate::machine::native::product_path(state, project)
        .map_err(|e| CoreError::Refused(e.code))?;
    if path.parent().is_some_and(Path::exists) {
        crate::local::canonical_directory(path.parent().unwrap())?;
    }
    match path.symlink_metadata() {
        Ok(_) => crate::local::owned_file(&path)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let mut saved = crate::machine::settings::read_json(&path, json!({}))
        .map_err(|e| CoreError::Refused(e.code))?;
    store.read(|db| {
        crate::machine::sprint_materialize::resolve_publication_on(db, project, &mut saved)
    })?;
    Ok(saved)
}

fn sprint_matches<'a>(saved: &'a Value, project: &str, id: &str) -> CoreResult<Option<&'a Value>> {
    let mut matches = saved["sprints"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["id"] == id);
    let first = matches.next();
    if matches.next().is_some()
        || first.is_some_and(|s| !s["projectId"].is_null() && s["projectId"] != project)
    {
        return Err(AMBIGUOUS);
    }
    Ok(first)
}

fn roster<'a>(saved: &'a Value, sprint: &'a Value) -> CoreResult<BTreeSet<&'a str>> {
    let mut ids = BTreeSet::new();
    for entry in sprint["taskIds"].as_array().ok_or(AMBIGUOUS)? {
        let id = entry.as_str().filter(|id| valid_id(id)).ok_or(AMBIGUOUS)?;
        if !ids.insert(id) {
            return Err(AMBIGUOUS);
        }
    }
    if ids.len() > 10_000 {
        return Err(CoreError::Refused("related_sprint_too_large"));
    }
    for other in saved["sprints"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["id"] != sprint["id"])
    {
        if other["taskIds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .any(|id| ids.contains(id))
        {
            return Err(AMBIGUOUS);
        }
    }
    ids.retain(|id| {
        let task = &saved["tasks"][*id];
        task["sprintId"] == sprint["id"]
            && task["purged"] != true
            && task["planning"] != true
            && sprint["planningTaskId"] != *id
    });
    Ok(ids)
}

fn task_linked(
    store: &Store,
    state: &Path,
    project: &str,
    task: &Task,
    links: Option<&BTreeSet<String>>,
) -> CoreResult<bool> {
    let Some(links) = links else { return Ok(true) };
    if links.contains(project)
        || links.contains(&task.id)
        || task.runtime.as_ref().is_some_and(|id| links.contains(id))
    {
        return Ok(true);
    }
    if !links.iter().any(|id| id.starts_with("sp_")) {
        return Ok(false);
    }
    let saved = product(store, state, project)?;
    let Some(id) = saved["tasks"][&task.id]["sprintId"]
        .as_str()
        .filter(|id| links.contains(*id))
    else {
        return Ok(false);
    };
    Ok(sprint_matches(&saved, project, id)?
        .map(|s| roster(&saved, s).map(|ids| ids.contains(task.id.as_str())))
        .transpose()?
        .unwrap_or(false))
}

fn clip(text: &str, count: usize) -> String {
    text.chars().take(count).collect()
}

/// Wrap the storage's native cursors in a channel/project/entity binding.
/// Authorization is checked anew on every page; the cursor grants nothing.
fn cursor_binding(i: &Identity, project: &str, kind: &str, id: &str) -> String {
    format!(
        "{:x}",
        Sha256::digest(
            json!([i.task, i.principal, i.attempt, i.epoch, project, kind, id]).to_string()
        )
    )
}
fn unpage<'a>(args: &'a Value, binding: &str) -> CoreResult<Option<&'a str>> {
    args["cursor"]
        .as_str()
        .map(|c| {
            let (key, inner) = c.split_once(':').ok_or(INVALID)?;
            if key != binding || inner.is_empty() {
                return Err(CoreError::Refused("invalid_cursor"));
            }
            Ok(inner)
        })
        .transpose()
}
fn next(binding: &str, inner: Option<&str>) -> Option<String> {
    inner.map(|c| format!("{binding}:{c}"))
}

fn ids_page(mut ids: Vec<String>, more: bool, binding: &str, count: usize) -> Value {
    ids.truncate(count);
    let cursor = if more {
        next(binding, ids.last().map(String::as_str))
    } else {
        None
    };
    json!({"task_ids":ids,"next_cursor":cursor})
}

fn selected(
    store: &Store,
    state: &Path,
    project: &crate::Project,
    i: &Identity,
    args: &Value,
    target: Target<'_>,
    links: Option<&BTreeSet<String>>,
) -> CoreResult<Option<Value>> {
    let pid = project.project_id.as_str();
    let root = project.canonical_root.to_str().ok_or(UNAVAILABLE)?;
    let opened = store.read(|db| {
        Ok(db
            .query_row(
                "SELECT project_root,activated_by FROM workspace_projects WHERE project_id=?",
                [pid],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?)
    })?;
    match opened {
        Some((path, actor)) if path == root && actor == crate::actor() => {}
        Some(_) => return Err(UNAVAILABLE),
        None if matches!(target, Target::Project) && args["cursor"].is_null() => {
            return Ok(Some(project_only(project)));
        }
        None => return Ok(None),
    }
    let allowed = |id: &str| links.is_none_or(|links| links.contains(pid) || links.contains(id));
    let limit = args["limit"].as_u64().unwrap_or(20).clamp(1, 20) as usize;
    let publisher = Publisher::new(store);
    let mut value = match target {
        Target::Project => {
            let binding = cursor_binding(i, pid, "project", pid);
            let after = unpage(args, &binding)?.unwrap_or("");
            let ids: Vec<String> = store.read(|db| {
                let mut q = db.prepare("SELECT task_id FROM workspace_tasks WHERE project_id=? AND task_id>? ORDER BY task_id LIMIT ?")?;
                let rows = q.query_map(params![pid, after, (limit + 1) as i64], |r| r.get(0))?.collect::<Result<_, _>>()?;
                Ok(rows)
            })?;
            let more = ids.len() > limit;
            let mut page = ids_page(ids, more, &binding, limit);
            page["kind"] = json!("project");
            page
        }
        Target::Sprint(id) => {
            if !allowed(id) {
                return Ok(None);
            }
            let saved = product(store, state, pid)?;
            let Some(sprint) = sprint_matches(&saved, pid, id)? else {
                return Ok(None);
            };
            let ids = roster(&saved, sprint)?;
            let binding = cursor_binding(i, pid, "sprint", id);
            let after = unpage(args, &binding)?.unwrap_or("");
            let ids = store.read(|db| {
                let mut out = Vec::new();
                let mut exists = db.prepare(
                    "SELECT EXISTS(SELECT 1 FROM workspace_tasks WHERE project_id=? AND task_id=?)",
                )?;
                for id in ids.into_iter().filter(|id| *id > after) {
                    if exists.query_row((pid, id), |r| r.get::<_, bool>(0))? {
                        out.push(id.to_owned());
                        if out.len() > limit {
                            break;
                        }
                    }
                }
                Ok(out)
            })?;
            let more = ids.len() > limit;
            let mut page = ids_page(ids, more, &binding, limit);
            page["kind"] = json!("sprint");
            page["sprint_id"] = json!(id);
            page["title"] = json!(clip(sprint["title"].as_str().unwrap_or_default(), 256));
            page
        }
        Target::Task(id) => {
            let Some(task) = store.read(|db| task(db, pid, root, id))? else {
                return Ok(None);
            };
            if !task_linked(store, state, pid, &task, links)? {
                return Ok(None);
            }
            let binding = cursor_binding(i, pid, "task", &task.id);
            let after = unpage(args, &binding)?;
            let (reports, cursor) = if let Some(runtime) = &task.runtime {
                let page = publisher.immutable_reports(runtime, after, limit)?;
                (page.reports.into_iter().map(|r| json!({
                    "report_id":r.report_id,"title":clip(&r.title,128),"sha256":r.sha256,"size_bytes":r.size_bytes
                })).collect::<Vec<_>>(), page.next_cursor)
            } else {
                (vec![], None)
            };
            json!({"kind":"task","task_id":task.id,"runtime_task_id":task.runtime,"state":task.state,
                "version":task.version.map(|v| v.to_string()),"rename_version":task.rename_version,"description":clip(&task.description,1000),"reports":reports,
                "next_cursor":next(&binding,cursor.as_deref())})
        }
    };
    value["project_id"] = json!(pid);
    value["project_name"] = json!(clip(&project.display_name, 256));
    Ok(Some(value))
}

fn project_only(project: &crate::Project) -> Value {
    json!({"kind":"project","project_id":project.project_id,"project_name":clip(&project.display_name,256),
        "task_ids":[],"next_cursor":null})
}

pub(super) fn read(
    store: &Store,
    state: Option<&Path>,
    i: &Identity,
    args: &Value,
) -> CoreResult<Value> {
    let state = state.ok_or(CoreError::Refused("related_workspace_registry_unavailable"))?;
    let target = target(args)?;
    let explicit = args["project_id"].as_str();
    if explicit.is_some_and(|id| !valid_id(id)) {
        return Err(INVALID);
    }
    // Subsequent pages use the explicit project ID in the previous reply.
    if args["cursor"].is_string() && explicit.is_none() {
        return Err(INVALID);
    }
    let links = match i.role.as_str() {
        "coordinator" => None,
        "worker" => Some(store.read(|db| owner_links(db, &i.task))?),
        _ => return Err(UNAVAILABLE),
    };
    if links.as_ref().is_some_and(|ids| {
        ids.is_empty()
            || (matches!(target, Target::Project) && !explicit.is_some_and(|p| ids.contains(p)))
    }) {
        return Err(UNAVAILABLE);
    }
    let path = state.join("projects.json");
    let projects = crate::local::read_registry(&path)?;
    let candidates: Vec<_> = projects
        .iter()
        .filter(|p| explicit.is_none_or(|id| p.project_id == id))
        .collect();
    let mut keys = BTreeSet::new();
    if candidates.iter().any(|p| !keys.insert(&p.project_id)) {
        return Err(AMBIGUOUS);
    }
    if candidates.len() > MAX_PROJECTS {
        return Err(CoreError::Refused("related_project_id_required"));
    }
    let mut found = None;
    for p in candidates {
        // A former canonical directory replaced by a link is not the registered root.
        crate::local::canonical_directory(&p.canonical_root)?;
        let key = crate::native_runtime::key(&p.canonical_root)?;
        if key.channel() != store.key().channel() {
            return Err(UNAVAILABLE);
        }
        let value = if key.checkout_root() == store.key().checkout_root() {
            selected(store, state, p, i, args, target, links.as_ref())?
        } else {
            crate::project_guard::check(&p.canonical_root)?;
            match Store::open(key.clone(), OpenMode::LiveReadOnly) {
                Ok(other) => selected(&other, state, p, i, args, target, links.as_ref())?,
                Err(e) if crate::local::store_missing(&key, &e) => {
                    (matches!(target, Target::Project) && args["cursor"].is_null())
                        .then(|| project_only(p))
                }
                Err(e) => return Err(e),
            }
        };
        if let Some(value) = value {
            if found.is_some() {
                return Err(AMBIGUOUS);
            }
            found = Some(value);
        }
    }
    let value = found.ok_or(UNAVAILABLE)?;
    // Don't return data from a registration removed or rebound while it was read.
    let final_projects = crate::local::read_registry(&path)?;
    if projects
        .iter()
        .map(|p| (&p.project_id, &p.canonical_root))
        .ne(final_projects
            .iter()
            .map(|p| (&p.project_id, &p.canonical_root)))
    {
        return Err(CoreError::Refused("related_registry_changed"));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cortex_core::{
        lifecycle::TaskMachine, store::documents::Publication, ProjectKey, StoreChannel,
    };
    use std::{fs, os::unix::fs::DirBuilderExt, path::PathBuf};

    struct Fixture {
        root: PathBuf,
        projects: Vec<crate::Project>,
    }

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(crate::identity().unwrap());
            fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
            Self {
                root,
                projects: vec![],
            }
        }

        fn register(&mut self, id: &str) -> PathBuf {
            let root = self.root.join(id);
            fs::create_dir(&root).unwrap();
            crate::project_guard::reserve(&root).unwrap();
            self.projects.push(crate::Project {
                project_id: id.into(),
                canonical_root: root.clone(),
                display_name: id.into(),
                activation: None,
            });
            self.save();
            root
        }

        fn save(&self) {
            crate::local::save_registry(&self.root.join("projects.json"), &self.projects).unwrap();
        }

        fn open(&mut self, project: &str) -> Store {
            let root = self.register(project);
            let store = Store::open(
                crate::native_runtime::key(&root).unwrap(),
                OpenMode::Initialize,
            )
            .unwrap();
            store
                .write(|db| {
                    db.execute(
                        "INSERT INTO workspace_projects VALUES (?, ?, ?, 'now',1)",
                        (project, root.to_str().unwrap(), crate::actor()),
                    )?;
                    Ok(())
                })
                .unwrap();
            store
        }

        fn call(&self, source: &Store, i: &Identity, args: Value) -> CoreResult<Value> {
            read(source, Some(&self.root), i, &args)
        }

        fn sprint(&self, project: &str, saved: Value) {
            let path = crate::machine::native::product_path(&self.root, project).unwrap();
            crate::machine::settings::write_json(&path, &saved).unwrap();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.root).unwrap();
        }
    }

    fn identity(role: &str) -> Identity {
        Identity {
            task: "t_source".into(),
            attempt: "attempt".into(),
            principal: "principal".into(),
            epoch: 1,
            role: role.into(),
            profile: None,
            stage: None,
            read_only: true,
            assignment: None,
            session: None,
        }
    }

    fn create(store: &Store, id: &str, goal: &str) {
        TaskMachine::new(store).create(id, goal, "fixture").unwrap();
    }

    fn publish(store: &Store, task: &str, key: &str) -> (String, String) {
        let publisher = Publisher::new(store);
        let draft = publisher
            .create_draft(task, "worker", "general", key)
            .unwrap();
        let markdown = format!("{}\n\n{key}: Жé\n", draft.markdown.lines().next().unwrap());
        publisher
            .write_draft(task, "worker", &draft.draft_id, &markdown)
            .unwrap();
        let report = publisher
            .publish(
                task,
                "worker",
                &draft.draft_id,
                key,
                Publication {
                    title: key,
                    summary: "summary",
                    author: "worker",
                    source_revision: 0,
                    artifacts: json!([]),
                },
            )
            .unwrap();
        (report.report_id, markdown)
    }

    #[test]
    fn published_pages_and_catalogues_do_not_write_or_transfer_authority() {
        let mut fixture = Fixture::new();
        let source = fixture.open("wp_source");
        let target = fixture.open("wp_target");
        create(&target, "t_target", "Other project task");
        let (older, body) = publish(&target, "t_target", "older");
        let (newer, _) = publish(&target, "t_target", "newer");
        let drafts = Publisher::new(&target)
            .create_draft("t_target", "worker", "general", "private")
            .unwrap();
        create(&source, "t_source", "Use task `t_target`.");
        let worker = identity("worker");
        let args = |cursor: Value| {
            json!({
                "project_id":"wp_target","task_id":"t_target","limit":1,"cursor":cursor
            })
        };
        let first = fixture
            .call(&source, &worker, json!({"task_id":"t_target","limit":1}))
            .unwrap();
        assert_eq!(first["project_id"], "wp_target");
        assert_eq!(first["reports"][0]["report_id"], newer);
        let second = fixture
            .call(&source, &worker, args(first["next_cursor"].clone()))
            .unwrap();
        assert_eq!(second["reports"].as_array().unwrap().len(), 1);
        assert_eq!(second["reports"][0]["report_id"], older);
        assert!(second["next_cursor"].is_null());
        let mut remote_args = json!({"report_id": older, "project_id": "wp_target", "limit": 7});
        let mut remote_body = String::new();
        loop {
            let page = read_report_content(&source, &fixture.root, &worker, &remote_args).unwrap();
            remote_body.push_str(page["markdown"].as_str().unwrap());
            if page["next_cursor"].is_null() { break; }
            remote_args["cursor"] = page["next_cursor"].clone();
        }
        assert_eq!(body, remote_body);
        let args = json!({"project_id":"wp_target","report_id":older,"limit":7});
        assert_eq!(source.read(|db| Ok(db.query_row(
            "SELECT count(*) FROM deliveries", [], |r| r.get::<_, i64>(0))?)).unwrap(), 0);
        let mut another = worker;
        another.attempt = "replacement".into();
        assert_eq!(
            fixture.call(&source, &another, args).unwrap_err().code(),
            "invalid_arguments"
        );
        assert_eq!(
            fixture
                .call(&source, &another, json!({"report_id":drafts.draft_id}))
                .unwrap_err()
                .code(),
            "invalid_arguments"
        );
        assert_eq!(
            fixture
                .call(
                    &source,
                    &another,
                    json!({"project_id":"../wp_target","task_id":"t_target"})
                )
                .unwrap_err()
                .code(),
            "invalid_arguments"
        );
        assert!(
            target
                .read(|db| Ok(db.query_row(
                    "SELECT count(*) FROM drafts WHERE published_report_id IS NULL",
                    [],
                    |r| r.get::<_, u32>(0)
                )?))
                .unwrap()
                > 0
        );
    }

    #[test]
    fn sprint_links_require_unique_current_roster_and_do_not_grant_project_scope() {
        let mut fixture = Fixture::new();
        let source = fixture.open("wp_source");
        let target = fixture.open("wp_target");
        create(&source, "t_source", "Use sprint sp_sprint.");
        let root = target.key().checkout_root().to_str().unwrap();
        create(&target, "t_run", "Owner task");
        target.write(|db| {
            db.execute("INSERT INTO workspace_tasks(task_id,project_id,description,created_at)
                VALUES ('wt_member','wp_target','First','now'),('wt_second','wp_target','Second','now'),('wt_unrelated','wp_target','Excluded','now')", [])?;
            db.execute("INSERT INTO acp_host_sessions VALUES ('session',?,'t_run','{}','{}','[]','now',NULL)", [root])?;
            db.execute("INSERT INTO workspace_executions VALUES ('exec','wt_member','t_run','session',1,1,'now')", [])?;
            db.execute("UPDATE workspace_tasks SET execution_id='exec' WHERE task_id='wt_member'",[])?;
            Ok(())
        }).unwrap();
        let sprint = json!({"id":"sp_sprint","projectId":"wp_target","title":"A sprint","taskIds":["wt_second","wt_member"]});
        let saved = json!({"sprints":[sprint],"tasks":{
            "wt_member":{"sprintId":"sp_sprint"},"wt_second":{"sprintId":"sp_sprint"}
        }});
        fixture.sprint("wp_target", saved.clone());
        let worker = identity("worker");
        let first = fixture
            .call(&source, &worker, json!({"sprint_id":"sp_sprint","limit":1}))
            .unwrap();
        assert_eq!(first["task_ids"], json!(["wt_member"]));
        let second = fixture
            .call(
                &source,
                &worker,
                json!({"project_id":"wp_target","sprint_id":"sp_sprint",
            "cursor":first["next_cursor"],"limit":1}),
            )
            .unwrap();
        assert_eq!(second["task_ids"], json!(["wt_second"]));
        assert!(second["next_cursor"].is_null());
        for args in [
            json!({"project_id":"wp_target"}),
            json!({"task_id":"wt_unrelated"}),
        ] {
            assert_eq!(
                fixture.call(&source, &worker, args).unwrap_err().code(),
                UNAVAILABLE.code()
            );
        }
        let mut conflicting = saved;
        conflicting["sprints"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"sp_other","taskIds":["wt_member"]}));
        fixture.sprint("wp_target", conflicting);

        source
            .write(|db| {
                cortex_core::lifecycle::event_tx(
                    db,
                    "t_source",
                    "USER_STEERING",
                    json!({"text":"Use project wp_target."}),
                )?;
                Ok(())
            })
            .unwrap();
        let first = fixture
            .call(
                &source,
                &worker,
                json!({"project_id":"wp_target","limit":1}),
            )
            .unwrap();
        assert_eq!(first["task_ids"], json!(["wt_member"]));
        let rest = fixture
            .call(
                &source,
                &worker,
                json!({"project_id":"wp_target","cursor":first["next_cursor"]}),
            )
            .unwrap();
        assert_eq!(rest["task_ids"], json!(["wt_second", "wt_unrelated"]));
        assert!(rest["next_cursor"].is_null());
    }

    #[test]
    fn ambiguous_detached_foreign_and_other_channel_records_are_not_disclosed() {
        let mut fixture = Fixture::new();
        let source = fixture.open("wp_source");
        let one = fixture.open("wp_one");
        let two = fixture.open("wp_two");
        create(
            &source,
            "t_source",
            "Exact id: t_duplicate. Not a link: t_unlinked-suffix.",
        );
        create(&one, "t_duplicate", "One");
        create(&two, "t_duplicate", "Two");
        create(&one, "t_unlinked", "Unlinked");
        let (unlinked_report, _) = publish(&one, "t_unlinked", "unlinked-report");
        let coordinator = identity("coordinator");
        let worker = identity("worker");
        assert_eq!(
            fixture
                .call(&source, &worker, json!({"task_id":"t_duplicate"}))
                .unwrap_err()
                .code(),
            AMBIGUOUS.code()
        );
        assert_eq!(
            fixture
                .call(
                    &source,
                    &worker,
                    json!({"project_id":"wp_one","task_id":"t_duplicate"})
                )
                .unwrap()["description"],
            "One"
        );
        assert_eq!(
            fixture
                .call(&source, &worker, json!({"task_id":"t_unlinked"}))
                .unwrap_err()
                .code(),
            UNAVAILABLE.code()
        );
        assert_eq!(
            fixture
                .call(&source, &worker, json!({"report_id":unlinked_report}))
                .unwrap_err()
                .code(),
            "invalid_arguments"
        );
        assert_eq!(
            fixture
                .call(&source, &coordinator, json!({"task_id":"t_unlinked"}))
                .unwrap()["description"],
            "Unlinked"
        );
        two.write(|db| {
            db.execute(
                "UPDATE workspace_projects SET activated_by='different-owner'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            fixture
                .call(
                    &source,
                    &coordinator,
                    json!({"project_id":"wp_two","task_id":"t_duplicate"})
                )
                .unwrap_err()
                .code(),
            UNAVAILABLE.code()
        );
        fixture.projects.retain(|p| p.project_id != "wp_one");
        fixture.save();
        assert_eq!(
            fixture
                .call(
                    &source,
                    &coordinator,
                    json!({"project_id":"wp_one","task_id":"t_unlinked"})
                )
                .unwrap_err()
                .code(),
            UNAVAILABLE.code()
        );

        let opposite = match source.key().channel() {
            StoreChannel::Dev => StoreChannel::Release,
            StoreChannel::Release => StoreChannel::Dev,
        };
        let path = fixture.register("wp_opposite");
        let store = Store::open(
            ProjectKey::new(&path, opposite).unwrap(),
            OpenMode::Initialize,
        )
        .unwrap();
        create(&store, "t_opposite", "Not in this channel");
        assert_eq!(
            fixture
                .call(
                    &source,
                    &coordinator,
                    json!({"project_id":"wp_opposite","task_id":"t_opposite"})
                )
                .unwrap_err()
                .code(),
            UNAVAILABLE.code()
        );
    }

    #[test]
    fn generated_sprint_goal_and_model_output_do_not_grant_worker_access() {
        let mut fixture = Fixture::new();
        let source = fixture.open("wp_source");
        let target = fixture.open("wp_target");
        create(&source, "t_source", "Look at t_target");
        create(&target, "t_target", "Private to this scope");
        source
            .write(|db| {
                cortex_core::lifecycle::event_tx(
                    db,
                    "t_source",
                    "NATIVE_START_ADMITTED",
                    json!({"goal":"Look at t_target","options":{"sprintChatLanguage":"en"}}),
                )?;
                cortex_core::lifecycle::event_tx(
                    db,
                    "t_source",
                    "NATIVE_WORKER_MESSAGE",
                    json!({"text":"Look at t_target"}),
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            fixture
                .call(&source, &identity("worker"), json!({"task_id":"t_target"}))
                .unwrap_err()
                .code(),
            UNAVAILABLE.code()
        );
    }
}
