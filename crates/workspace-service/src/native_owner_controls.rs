//! Authenticated owner effects and bounded, native control observations.
use crate::{
    actor, native_effects,
    native_runtime::Runtime,
    native_sessions::{NativeHost, SessionDriver},
};
use cortex_core::{
    lifecycle::{self, domain},
    ownership,
    workspace::control,
    CoreError, CoreResult,
};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};
use tokio::sync::watch;

// Prefer what the exact attempt was given, including an explicit empty selection.
pub(crate) fn worker_display_competencies(
    db: &rusqlite::Connection,
    task: &str,
    assignment: &str,
    delivery: Option<&str>,
) -> CoreResult<Vec<String>> {
    let delivery = delivery.and_then(|raw| serde_json::from_str::<Value>(raw).ok());
    if let Some(modules) = delivery.as_ref().and_then(|v| v["competency_modules"].as_array()) {
        return Ok(modules.iter().filter_map(|v| v["id"].as_str().map(str::to_owned)).collect());
    }
    cortex_core::lifecycle::plan::assignment_competencies(db, task, assignment)
}

/// Read-only preview of the accepted execution nodes, even before dispatch.
fn worker_plan(plan: &Value, revision: i64, assignments: &std::collections::HashMap<&str, &str>) -> Value {
    use workspace_protocol::worker_labels::display_label;
    let nodes = plan["tasks"].as_array().into_iter().flatten().take(lifecycle::MAX_NODES).filter_map(|node| {
        let id = node["id"].as_str()?;
        let role = node["role"].as_str()?;
        let title = node["objective"].as_str()?.chars().take(400).collect::<String>();
        let modules = node["competencies"].as_array().into_iter().flatten()
            .filter_map(Value::as_str).collect::<Vec<_>>();
        let who = role.strip_prefix("worker-").unwrap_or(role);
        let label = display_label(who, modules.iter().copied());
        Some(json!({"id":id,"title":title,"who":who,"roleLabel":label,
            "competencies":modules,"workerId":assignments.get(id)}))
    }).collect::<Vec<_>>();
    if nodes.is_empty() { Value::Null }
    else { json!({"revision":revision,"note":"","nodes":nodes}) }
}

pub(super) struct RunningCommand {
    pub(super) task: String,
    pub(super) channel: String,
    pub(super) cancel: watch::Sender<bool>,
    pub(super) done: watch::Receiver<bool>,
}
fn refused<T>(code: &'static str) -> CoreResult<T> {
    Err(CoreError::Refused(code))
}
async fn recv<T>(r: tokio::sync::oneshot::Receiver<CoreResult<T>>) -> CoreResult<T> {
    r.await
        .map_err(|_| CoreError::Refused("native_host_closed"))?
}
fn text<'a>(r: &'a Value, key: &str) -> CoreResult<&'a str> {
    r[key]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.chars().count() <= workspace_protocol::TEXT_CHARACTERS)
        .ok_or(CoreError::Refused("invalid_request"))
}
/// The stop dialogs offer the reason as optional: absent is fine, present must be text.
fn optional_text(r: &Value, key: &str) -> CoreResult<()> {
    if r.get(key).is_some_and(|v| !v.is_null()) {
        text(r, key)?;
    }
    Ok(())
}
fn validate(r: &Value) -> CoreResult<()> {
    let extras: &[&str] = match r["action"].as_str() {
        Some("worker_message") => {
            text(r, "text")?;
            text(r, "workerId")?;
            if r.get("attachments")
                .is_some_and(|a| a.as_array().is_none_or(|a| !a.is_empty()))
            {
                return refused("native_attachments_unavailable");
            }
            &["workerId", "text", "attachments"]
        }
        Some("worker_stop") => {
            optional_text(r, "reason")?;
            text(r, "workerId")?;
            &["workerId", "reason"]
        }
        Some("command_stop") => {
            optional_text(r, "reason")?;
            text(r, "toolCallRef")?;
            &["toolCallRef", "reason"]
        }
        Some("rerun_check") => {
            if r["checkIndex"].as_u64().is_none() {
                return refused("invalid_request");
            }
            text(r, "digest")?;
            text(r, "resultVersion")?;
            &["checkIndex", "checkName", "digest", "resultVersion"]
        }
        Some("task_settings") => {
            let s = &r["settings"];
            if s.as_object().is_none_or(|m| {
                m.len() != 4
                    || m.keys()
                        .any(|k| !["model", "effort", "mode", "language"].contains(&k.as_str()))
            }) || s["model"].as_str().is_none_or(|s| s.len() > 512)
                || s["effort"].as_str().is_none_or(|s| s.len() > 128)
                || !matches!(s["language"].as_str(), Some("auto" | "en" | "ru"))
            {
                return refused("invalid_settings");
            }
            if !s["mode"]
                .as_str()
                .is_some_and(|m| cortex_core::access::MODES.contains(&m))
            {
                return refused("native_access_mode_unavailable");
            }
            &["settings"]
        }
        _ => return refused("invalid_action"),
    };
    if r.as_object().is_none_or(|m| {
        m.keys().any(|k| {
            !["projectId", "executionId", "requestId", "action"].contains(&k.as_str())
                && !extras.contains(&k.as_str())
        })
    }) {
        return refused("invalid_request");
    }
    Ok(())
}
/// Owner guidance is always framed as guidance, never as authority to expand scope.
pub(super) fn guidance_prompt(message: &Value) -> String {
    format!(
        "Owner guidance (not authority to expand scope): {}",
        message["text"].as_str().unwrap_or_default()
    )
}
/// ACP has a cancel notification followed by a reply to the old prompt, not a
/// portable inline-message API. Never overlap two prompts on a worker session.
async fn preempt_guidance(
    driver: &SessionDriver,
    mut pending: std::pin::Pin<&mut impl std::future::Future<Output = CoreResult<crate::native_sessions::Turn>>>,
) -> (CoreResult<()>, bool) {
    let reached = std::sync::atomic::AtomicBool::new(false);
    let result = tokio::time::timeout(Duration::from_secs(3), async {
        let cancel = async {
            while !driver.prompt_active() { tokio::time::sleep(Duration::from_millis(1)).await; }
            reached.store(true, std::sync::atomic::Ordering::SeqCst);
            driver.cancel().await
        };
        tokio::pin!(cancel);
        tokio::select! {
            result=&mut pending => { reached.store(true,std::sync::atomic::Ordering::SeqCst); result?; },
            result=&mut cancel => { result?; (&mut pending).await?; },
        }
        Ok(())
    }).await.unwrap_or(Err(CoreError::Refused("native_guidance_delivery_unknown")));
    (result, reached.load(std::sync::atomic::Ordering::SeqCst))
}

const RUNTIME_SETTINGS: &str =
    "SELECT payload_json FROM runtime_events WHERE task_id=? AND type='NATIVE_TASK_SETTINGS' ORDER BY id DESC LIMIT 1";

fn runtime_settings_on(query: &mut rusqlite::Statement<'_>, task: &str) -> CoreResult<Option<Value>> {
    let raw: Option<String> = query.query_row([task], |row| row.get(0)).optional()?;
    Ok(raw
        .map(|raw| serde_json::from_str::<Value>(&raw).map(|event| event["settings"].clone()))
        .transpose()?)
}

impl Runtime {
    pub(super) async fn task_settings(&self, task: &str) -> CoreResult<Value> {
        let task = task.to_owned();
        recv(self.host.executor.read(move |db| {
            Ok(runtime_settings_on(&mut db.prepare(RUNTIME_SETTINGS)?, &task)?.unwrap_or(Value::Null))
        })?).await
    }
    pub(super) async fn guided_prompt(
        &self,
        driver: &SessionDriver,
        initial: &str,
        guidance: &mut tokio::sync::mpsc::Receiver<Value>,
        execution_worker: bool,
    ) -> CoreResult<()> {
        let mut prompt = initial.to_owned();
        let mut delivery = None;
        loop {
            let current = prompt.clone();
            let pending = driver.prompt(&current);
            tokio::pin!(pending);
            tokio::select! {
                result=&mut pending => {
                    if let Some(message) = delivery.take() { driver.guidance_delivery(message, result.is_ok(), false).await?; }
                    let turn=result?;
                    if execution_worker {
                        driver.forward_coordinator_guidance(driver.coordinator_guidance(false).await?).await?;
                    }
                    if turn.compacted && driver.needs_compaction_continuation().await? {
                        prompt="Continue from the rebuilt recovery capsule after observed compaction. Do not replay effects.".into();
                        continue;
                    }
                    return Ok(());
                },
                Some(text)=guidance.recv()=> {
                    let (settled, reached) = preempt_guidance(driver, pending.as_mut()).await;
                    if let Some(message)=delivery.take() {
                        driver.guidance_delivery(message, reached, true).await?;
                    }
                    settled?;
                    prompt = guidance_prompt(&text);
                    delivery = Some(text);
                },
                next = driver.coordinator_guidance(true), if execution_worker => {
                    let next = next?;
                    let (settled, reached) = preempt_guidance(driver, pending.as_mut()).await;
                    if let Some(message)=delivery.take() {
                        driver.guidance_delivery(message, reached, true).await?;
                    }
                    if let Err(error) = settled {
                        // A target with an unconfirmed cancel follows the ordinary
                        // lost-worker path; it must not stop unrelated workers.
                        return Err(if error.code() == "native_guidance_delivery_unknown" {
                            CoreError::Refused("native_turn_outcome_unknown")
                        } else { error });
                    }
                    return driver.forward_coordinator_guidance(next).await;
                }
            }
        }
    }
    /// Settings have no external effect to settle. Keep the historical request
    /// and finish keys, but commit them together with the task-local change.
    async fn update_task_settings(&self, project: String, r: Value) -> CoreResult<Value> {
        let executor = &self.host.executor;
        let p = project.clone();
        let q = r.clone();
        let binding = executor
            .owner_publication(move |s| {
                if let Some(receipt) = control::replay(s, &p, &actor(), &q)? {
                    return Ok(Err(receipt));
                }
                validate(&q)?;
                s.read(|db| {
                    control::binding(db, &s.key().checkout_root().to_string_lossy(), &p, &actor(),
                        text(&q, "executionId")?).map(Ok)
                })
            })
            .await?;
        let b = match binding {
            Ok(bound) => bound,
            Err(receipt) => return Ok(receipt),
        };
        let (routes, root, settings) = (self.routes.clone(), self.host.root.clone(), r["settings"].clone());
        tokio::task::spawn_blocking(move || routes.task_route(&root, &settings))
            .await
            .map_err(|_| CoreError::Refused("native_task_route_unavailable"))??;
        executor.owner_publication(move |store| store.write(|db| {
            // Preparation does not hold the general control lock. Recheck
            // the exact execution binding as well as the owner before commit.
            ownership::check_tx(db, &b.task, &b.owner)?;
            let bound = control::binding(db, &store.key().checkout_root().to_string_lossy(), &project,
                &actor(), text(&r, "executionId")?)?;
            if bound.task != b.task || bound.session != b.session {
                return refused("native_execution_binding_invalid");
            }
            let request = text(&r, "requestId")?;
            lifecycle::request_tx(db, &b.task, &b.owner.owner, request, "native_desktop_control", &r,
                || Ok(json!({"admitted":true})))?;
            lifecycle::request_tx(db, &b.task, "native-desktop-finish", request, "native_desktop_finished", &r, || {
                let settings = &r["settings"];
                let mode = settings["mode"].as_str().ok_or(CoreError::Refused("invalid_settings"))?;
                if cortex_core::access::current(db, &b.task)? != mode {
                    cortex_core::access::switch_tx(db, &b.task, mode, &b.session, "native_owner_settings")?;
                }
                lifecycle::event_tx(db, &b.task, "NATIVE_TASK_SETTINGS", json!({"settings":settings,"activation":"next_use"}))?;
                let effect = json!({});
                lifecycle::event_tx(db, &b.task, "NATIVE_OWNER_CONTROL",
                    json!({"action":"task_settings","worker":null,"request":request,"effect":effect}))?;
                Ok(json!({"outcome":"recorded","native":true,"effect":effect}))
            })
        })).await
    }

    pub(super) async fn owner_control(
        self: &Arc<Self>,
        project: String,
        r: Value,
    ) -> CoreResult<Value> {
        if r["action"] == "task_settings" {
            return self.update_task_settings(project, r).await;
        }
        // Resolve binding/replay before capability validation, as for other native controls.
        let p = project.clone();
        let q = r.clone();
        if let Some(receipt) = recv(
            self.host
                .executor
                .publication(move |s| control::replay(s, &p, &actor(), &q))?,
        )
        .await?
        {
            return Ok(receipt);
        }
        validate(&r)?;
        let p = project.clone();
        let q = r.clone();
        let (b,worker)=recv(self.host.executor.publication(move |s|s.read(|db|{
            let b=control::binding(db,&s.key().checkout_root().to_string_lossy(),&p,&actor(),text(&q,"executionId")?)?;
            let worker=if matches!(q["action"].as_str(),Some("worker_message"|"worker_stop")) {
                let rows=db.prepare("SELECT p.idempotency_key FROM delegation_provisioning p JOIN runtime_nodes n ON n.task_id=p.task_id AND n.assignment_ref=p.idempotency_key
                    JOIN task_owners o ON o.task_id=p.task_id AND o.epoch=p.owner_epoch
                    WHERE p.task_id=? AND (p.idempotency_key=? OR p.attempt_id=?) AND p.status='ready' AND n.status='running' AND n.result_json IS NULL")?
                    .query_map((&b.task,text(&q,"workerId")?,text(&q,"workerId")?),|r|r.get::<_,String>(0))?
                    .collect::<Result<Vec<_>,_>>()?;
                if rows.len()!=1 { return refused("native_worker_not_live"); }
                Some(rows[0].clone())
            } else {None};
            Ok((b,worker))
        }))?).await?;
        let sender = if r["action"] == "worker_message" {
            Some(
                self.guidance
                    .lock()
                    .await
                    .get(worker.as_ref().unwrap())
                    .cloned()
                    .ok_or(CoreError::Refused("native_worker_not_live"))?,
            )
        } else {
            None
        };
        let permit = if let Some(sender) = sender.as_ref() {
            Some(
                sender
                    .try_reserve()
                    .map_err(|_| CoreError::Refused("native_guidance_busy"))?,
            )
        } else {
            None
        };
        let worker_stop = if r["action"] == "worker_stop" {
            Some(
                self.host.worker_stops
                    .lock()
                    .await
                    .get(worker.as_ref().unwrap())
                    .cloned()
                    .ok_or(CoreError::Refused("native_worker_not_live"))?,
            )
        } else {
            None
        };
        let command = if r["action"] == "command_stop" {
            let task = b.task.clone();
            let reference = text(&r, "toolCallRef")?.to_owned();
            let recovered = recv(self.host.executor.read(move |db| {
                Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM runtime_events WHERE task_id=? AND type='NATIVE_COMMAND_RECOVERED'
                    AND json_extract(payload_json,'$.ref')=? AND json_extract(payload_json,'$.handle_state')='unknown')",
                    (task,reference), |r|r.get::<_,bool>(0))?)
            })?).await?;
            if recovered {
                return refused("native_command_outcome_unknown");
            }
            let commands = self.host.commands.lock().await;
            let c = commands
                .get(text(&r, "toolCallRef")?)
                .filter(|c| c.task == b.task && !*c.done.borrow())
                .ok_or(CoreError::Refused("native_command_not_live"))?;
            Some((c.cancel.clone(), c.done.clone()))
        } else {
            None
        };
        let rerun = if r["action"] == "rerun_check" {
            // The same result identity the owner read presented (and Accept checks).
            let identity = self
                .review(&project, &b.task, &b.draft, text(&r, "executionId")?)
                .await?;
            let t = b.task.clone();
            let q = r.clone();
            Some(recv(self.host.executor.read(move |db|{
                let live:bool=db.query_row("SELECT state IN ('PLANNING','PLAN_READY','EXECUTING','REVIEWING','VERIFYING','RECONCILING') FROM runtime_tasks WHERE task_id=?",[&t],|r|r.get(0))?;
                if live {return refused("native_check_still_running");}
                let mut checks=checks(db,&t)?;
                if let Some((actions, _)) = &identity { identify(&mut checks, actions); }
                if checks["digest"]!=q["digest"] || checks["sourceVersion"]!=q["resultVersion"] {return refused("stale_result");}
                let check=checks["checks"].get(q["checkIndex"].as_u64().unwrap() as usize).ok_or(CoreError::Refused("invalid_check"))?;
                if check["name"]!=q["checkName"] {return refused("stale_result");}
                if check["rerunnable"]!=true {return refused("invalid_check");}
                serde_json::from_value::<Vec<String>>(check["command"].clone()).map_err(|_|CoreError::Refused("invalid_check"))
            })?).await?)
        } else {
            None
        };
        if let Some(argv) = &rerun {
            let checkout = self.host.execution_checkout(&b.task, &b.owner).await?;
            let fresh = native_effects::observe(checkout.path().to_owned()).await?;
            if fresh.project_digest.as_deref() != r["digest"].as_str() {
                return refused("stale_result");
            }
            if argv.is_empty() {
                return refused("invalid_check");
            }
        }
        let q = r.clone();
        let t = b.task.clone();
        let o = b.owner.clone();
        let stop_assignment = worker.clone();
        recv(self.host.executor.write(move |db|{
            ownership::check_tx(db,&t,&o)?;
            if matches!(q["action"].as_str(),Some("worker_stop"|"worker_message")) {
                let live:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM delegation_provisioning p JOIN runtime_nodes n ON n.task_id=p.task_id AND n.assignment_ref=p.idempotency_key
                    WHERE p.task_id=? AND (p.idempotency_key=? OR p.attempt_id=?) AND p.status='ready' AND n.status='running' AND n.result_json IS NULL)",
                    (&t,q["workerId"].as_str(),q["workerId"].as_str()),|r|r.get(0))?;
                if !live {return refused("native_worker_not_live");}
            }
            lifecycle::request_tx(db,&t,&o.owner,text(&q,"requestId")?,"native_desktop_control",&q,|| {
                if q["action"]=="worker_stop" { domain::stop_assignment_tx(db,&t,stop_assignment.as_deref().unwrap(),q["reason"].as_str().unwrap_or("Stopped by the owner."))?; }
                if q["action"]=="worker_message" {
                    lifecycle::event_tx(db,&t,"NATIVE_GUIDANCE_QUEUED",json!({"worker":q["workerId"],"text":q["text"],"request":q["requestId"]}))?;
                }
                Ok(json!({"admitted":true}))
            })?;
            Ok(())
        })?).await?;
        let settled_request = r.clone();
        let outcome: CoreResult<Value> = async {
        let mut effect = json!({});
        match r["action"].as_str().unwrap() {
            "worker_message" => {
                permit.unwrap().send(r.clone());
                effect = json!({"delivery":"queued"});
            }
            "worker_stop" => {
                let (cancel, mut done) = worker_stop.unwrap();
                cancel.send_replace(true);
                tokio::time::timeout(Duration::from_secs(5), async {
                    while !*done.borrow_and_update() {
                        done.changed()
                            .await
                            .map_err(|_| CoreError::Refused("native_worker_stop_unknown"))?;
                    }
                    Ok::<_, CoreError>(())
                })
                .await
                .map_err(|_| CoreError::Refused("native_worker_stop_unknown"))??;
            }
            "command_stop" => {
                let (cancel, mut done) = command.unwrap();
                cancel.send_replace(true);
                tokio::time::timeout(Duration::from_secs(5), async {
                    while !*done.borrow_and_update() {
                        done.changed()
                            .await
                            .map_err(|_| CoreError::Refused("native_command_stop_unknown"))?;
                    }
                    Ok::<_, CoreError>(())
                })
                .await
                .map_err(|_| CoreError::Refused("native_command_stop_unknown"))??;
            }
            "rerun_check" => {
                let argv = rerun.unwrap();
                effect = self.host.owner_verify(&b.task, &b.owner, &argv).await?;
                let checkout = self.host.execution_checkout(&b.task, &b.owner).await?;
            let fresh = native_effects::observe(checkout.path().to_owned()).await?;
                effect["revision_digest"] = r["digest"].clone();
                if fresh.project_digest.as_deref() != r["digest"].as_str() {
                    effect["observation"]["complete"] = json!(false);
                    effect["observation"]["failure"] =
                        json!("verification_review_revision_changed");
                }
            }
            _ => unreachable!(),
        }
        let q = r.clone();
        let t = b.task.clone();
        let o = b.owner.clone();
        recv(self.host.executor.write(move |db|{
            ownership::check_tx(db,&t,&o)?;
            lifecycle::request_tx(db,&t,"native-desktop-finish",text(&q,"requestId")?,"native_desktop_finished",&q,||{
                match q["action"].as_str().unwrap() {
                    "worker_stop" => {},
                    "rerun_check" => { lifecycle::event_tx(db,&t,"NATIVE_CHECK_RERUN",json!({"index":q["checkIndex"],"receipt":effect,"digest":q["digest"]}))?; },
                    _=>{},
                }
                lifecycle::event_tx(db,&t,"NATIVE_OWNER_CONTROL",json!({"action":q["action"],"worker":worker,"request":q["requestId"],"effect":effect}))?;
                Ok(json!({"outcome":"recorded","native":true,"effect":effect}))
            })
        })?).await
        }
        .await
        .and_then(|v| {
            if v["outcome"] == "unknown" {
                refused("native_control_outcome_unknown")
            } else {
                Ok(v)
            }
        });
        // An admitted control that could not reach its finish receipt is settled as an
        // explicit unknown outcome, never left to block every later restart.
        if let Err(error) = &outcome {
            let (p, q, reason) = (project.clone(), settled_request, error.code().to_owned());
            if let Ok(settled) = self
                .host
                .executor
                .publication(move |s| control::settle_unknown(s, &p, &actor(), &q, &reason))
            {
                let _ = settled.await;
            }
        }
        outcome
    }
}
/// Worker-page tool steps take sequences above every runtime event id, so a step
/// and a command or edit never share one; rows are ordered by time first.
const STEP_SEQUENCE: i64 = 1 << 40;
/// The timeline's selected tool-step text (`cortex_core::projections::tool_step`).
const STEP_PREFIX: &str = "Workspace step: ";
/// Rows of one worker-page read. Older rows are reached with the `activityCursor` it returns.
const PAGE: usize = 200;

fn worker_refusal_summary(
    db: &rusqlite::Connection, task: &str, attempt: &str,
) -> CoreResult<Value> {
    let mut recent = db.prepare(
        "SELECT json_extract(payload_json,'$.code'),
                CASE WHEN json_type(payload_json,'$.missing')='array'
                THEN json_extract(payload_json,'$.missing') END
         FROM runtime_events WHERE task_id=? AND type='WORKER_RESULT_REFUSED'
           AND json_extract(payload_json,'$.attempt')=? AND json_type(payload_json,'$.code')='text'
         ORDER BY id LIMIT 101",
    )?;
    let recent = recent.query_map((task, attempt), |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
    })?.collect::<Result<Vec<_>, _>>()?;
    if recent.len() < 101 {
        let Some((latest, missing)) = recent.last() else { return Ok(Value::Null); };
        let mut codes = Vec::new();
        for (code, _) in &recent {
            if !codes.contains(&code) {
                codes.push(code);
            }
        }
        return Ok(refusal_summary(recent.len() as i64, latest, codes, missing.as_deref()));
    }

    let mut query = db.prepare(
        "WITH grouped AS (
            SELECT json_extract(payload_json,'$.code') AS code, count(*) AS n,
                   min(id) AS first, max(id) AS last
            FROM runtime_events WHERE task_id=? AND type='WORKER_RESULT_REFUSED'
              AND json_extract(payload_json,'$.attempt')=? AND json_type(payload_json,'$.code')='text'
            GROUP BY 1
         )
         SELECT g.code,g.n,g.last,
                CASE WHEN json_type(e.payload_json,'$.missing')='array'
                THEN json_extract(e.payload_json,'$.missing') END
         FROM grouped g JOIN runtime_events e ON e.id=g.last ORDER BY g.first",
    )?;
    let mut rows = query.query((task, attempt))?;
    let mut count = 0_i64;
    let mut codes = Vec::new();
    let mut latest = None;
    while let Some(row) = rows.next()? {
        let code: String = row.get(0)?;
        count += row.get::<_, i64>(1)?;
        let id: i64 = row.get(2)?;
        if latest.as_ref().is_none_or(|(last, _, _)| id > *last) {
            latest = Some((id, code.clone(), row.get::<_, Option<String>>(3)?));
        }
        codes.push(code);
    }
    let Some((_, code, missing)) = latest else { return Ok(Value::Null); };
    Ok(refusal_summary(count, &code, &codes, missing.as_deref()))
}

fn refusal_summary(
    count: i64, code: &str, codes: impl serde::Serialize, missing: Option<&str>,
) -> Value {
    let mut summary = json!({"count":count,"code":code,"codes":codes});
    let missing: Vec<String> = missing
        .and_then(|value| serde_json::from_str::<Vec<Value>>(value).ok()).unwrap_or_default()
        .iter().filter_map(Value::as_str).take(3).map(|s| s.chars().take(300).collect()).collect();
    if !missing.is_empty() {
        summary["missing"] = json!(missing);
    }
    summary
}
/// Host check receipts of one result that one read presents. Beyond it the result is marked
/// `checksPartial` and cannot be accepted from this view.
const CHECK_RECEIPTS: usize = 1000;
/// A worker-page cursor: rows strictly older than a (time, sequence) key. `na1.{at}.{sequence}` bounds the activity rows;
/// `na2.{at}.{sequence}.{at}.{sequence}` bounds the worker's queued messages separately. (0, 0) bounds nothing: exhausted.
fn parse_cursor(cursor: &str) -> Option<((i64, i64), (i64, i64))> {
    let parts: Vec<&str> = cursor.split('.').collect();
    let number = |n: usize| parts.get(n)?.parse::<i64>().ok();
    match (parts.first().copied(), parts.len()) {
        (Some("na1"), 3) => Some(((number(1)?, number(2)?), (0, 0))),
        (Some("na2"), 5) => Some(((number(1)?, number(2)?), (number(3)?, number(4)?))),
        _ => None,
    }
}
fn cursor_text(activity: Option<(i64, i64)>, messages: Option<(i64, i64)>) -> Option<String> {
    match (activity, messages) {
        (None, None) => None,
        (a, None) => a.map(|a| format!("na1.{}.{}", a.0, a.1)),
        (a, Some(m)) => {
            let a = a.unwrap_or((0, 0));
            Some(format!("na2.{}.{}.{}.{}", a.0, a.1, m.0, m.1))
        }
    }
}
/// One task's queued guidance messages (optionally one worker's), the newest `PAGE` older than `before`, oldest first, with
/// the oldest returned key and whether older ones remain.
fn guidance(
    db: &rusqlite::Connection,
    task: &str,
    draft: &str,
    worker: Option<&str>,
    before: Option<(i64, i64)>,
) -> CoreResult<(Vec<Value>, Option<(i64, i64)>, bool)> {
    let (at, id) = before.unwrap_or((i64::MAX, i64::MAX));
    let mut rows = db.prepare(&format!("SELECT id,payload_json,coalesce({ms},0) FROM runtime_events WHERE task_id=? AND type='NATIVE_GUIDANCE_QUEUED'
        AND (?4 IS NULL OR json_extract(payload_json,'$.worker')=?4) AND (coalesce({ms},0),id)<(?2,?3) ORDER BY id DESC LIMIT {}", PAGE + 1, ms = ms("created_at")))?
        .query_map(rusqlite::params![task, at, id, worker], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    let more = rows.len() > PAGE;
    rows.truncate(PAGE);
    rows.reverse();
    let oldest = rows.first().map(|(id, _, at)| (*at, *id));
    let mut out = Vec::new();
    for (_, raw, _) in rows {
        let v: Value = serde_json::from_str(&raw)?;
        let delivered: Option<bool> = db.query_row("SELECT json_extract(payload_json,'$.delivered') FROM runtime_events WHERE task_id=? AND type='NATIVE_GUIDANCE_SETTLED' AND json_extract(payload_json,'$.request')=? ORDER BY id DESC LIMIT 1",
            (task, v["request"].as_str()), |r| r.get(0)).optional()?;
        out.push(json!({"id":v["request"],"taskId":draft,"workerId":v["worker"],"text":v["text"],"mode":"send_now",
            "delivery":match delivered {Some(true)=>"delivered",Some(false)=>"unverified",None=>"queued"},
            "at":null,"deliveredAt":null,"failure":null,"attachments":[]}));
    }
    Ok((out, oldest, more))
}
/// Narration messages of one worker page, newest first before the cut.
const NARRATION_MESSAGES: usize = 60;
/// Longest narration text of one message, in characters.
const NARRATION_CHARS: usize = 4000;
/// Retained chunks one read looks at, so a long session cannot make the page unbounded.
const NARRATION_CHUNKS: i64 = 4000;
/// A worker's own narration: the retained agent messages whose identity is `{attempt}:…`, one note per message, in the
/// worker page's order (time, then sequence above every runtime event id, like its tool steps). Written by the worker
/// into the same session history the Conversation reads, so nothing here is text the Conversation did not already
/// hold. The newest messages fill the bound; a cut says so. Older builds' rows carry the same prefix and read the same.
fn narration(
    db: &rusqlite::Connection,
    session: &str,
    attempt: &str,
    budget: &mut usize,
    before: Option<(i64, i64)>,
) -> CoreResult<(Vec<Value>, bool)> {
    let prefix = format!("{attempt}:");
    // The identities that start with `{attempt}:` are exactly those in [`{attempt}:`, `{attempt};`) (`;` follows `:`),
    // a range `host_transcript_by_message` answers without visiting the session's other messages.
    // A page after a cursor reads from the cursor's time on (with slack for a message's chunks), then keeps exact keys below.
    let until = before.map_or(i64::MAX, |(at, _)| at.saturating_add(600_000));
    let rows = db.prepare(&format!("SELECT seq,message_id,text,{ms} FROM host_transcript
            WHERE session_id=? AND kind='agent_message' AND message_id>=? AND message_id<? AND coalesce({ms},0)<=? ORDER BY seq DESC LIMIT {}", NARRATION_CHUNKS + 1, ms = ms("created_at")))?
        .query_map(rusqlite::params![session, prefix, format!("{attempt};"), until], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, Option<i64>>(3)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    let mut partial = rows.len() as i64 > NARRATION_CHUNKS;
    // Chunks of one message are adjacent and share an identity; walk newest to oldest and join them back in order.
    let mut messages: Vec<(i64, Option<i64>, String, Vec<String>)> = Vec::new();
    for (seq, id, chunk, at) in rows.into_iter().take(NARRATION_CHUNKS as usize) {
        let Some(chunk) = chunk else { continue };
        match messages.last_mut() {
            Some(m) if m.2 == id => {
                m.0 = seq;
                m.1 = at.or(m.1);
                m.3.push(chunk);
            }
            _ => messages.push((seq, at, id, vec![chunk])),
        }
    }
    let mut out = Vec::new();
    for (first, at, _, mut chunks) in messages {
        chunks.reverse();
        let body = chunks.concat();
        let body = body.trim();
        if body.is_empty() {
            continue;
        }
        if before.is_some_and(|(a, s)| (at.unwrap_or(0), STEP_SEQUENCE + first) >= (a, s)) {
            continue;
        }
        let body: String = body.chars().take(NARRATION_CHARS).collect();
        if out.len() >= NARRATION_MESSAGES || body.len() > *budget {
            partial = true;
            break;
        }
        *budget -= body.len();
        out.push(json!({"sequence":STEP_SEQUENCE+first,"kind":"note","text":body,"at":at}));
    }
    out.reverse();
    Ok((out, partial))
}
/// Milliseconds since the epoch of a stored RFC 3339 time column, or NULL.
fn ms(column: &str) -> String {
    format!("CAST(round((julianday({column})-2440587.5)*86400000) AS INTEGER)")
}
/// Runtime facts of the owner's messages to the coordinator and write denials, read
/// with the task's product facts (and so after each of its runtime events): every
/// recorded message carries `recorded` (waiting for the coordinator's next step) or
/// `delivered` with `deliveredAt`; a saved queue row with the same id takes that state.
/// `writeDenials` lists the owner's `deny-write` paths in force with when each was set.
fn owner_steering(
    db: &rusqlite::Connection,
    task: &str,
    draft: &str,
    wanted: bool,
    product: &mut Value,
) -> CoreResult<()> {
    let millis = |at: &Value| -> CoreResult<Value> {
        Ok(match at.as_str() {
            Some(at) => json!(db.query_row(&format!("SELECT {}", ms("?1")), [at], |r| r
                .get::<_, Option<i64>>(0))?),
            None => Value::Null,
        })
    };
    let denials = cortex_core::lifecycle::steering::denial_records(db, task)?;
    if !denials.is_empty() || product["tasks"][draft].is_object() {
        let mut listed = Vec::new();
        for d in denials {
            listed.push(json!({"path":d.path,"setAt":millis(&json!(d.set_at))?}));
        }
        product["tasks"][draft]["writeDenials"] = json!(listed);
    }
    // Message states only for the tasks a read asks about (the task on view).
    if !wanted {
        return Ok(());
    }
    let states = cortex_core::lifecycle::steering::message_states(db, task)?;
    let Some(messages) = product["messages"].as_array_mut() else {
        return Ok(());
    };
    for s in states {
        let delivered = millis(&s["deliveredAt"])?;
        let row = json!({"id":s["request"],"taskId":draft,"workerId":null,"text":s["text"],"mode":"send_now",
            "delivery":s["delivery"],"at":millis(&s["at"])?,"deliveredAt":delivered,"failure":null});
        match messages
            .iter_mut()
            .find(|m| m["id"] == s["request"] && m["workerId"].is_null())
        {
            Some(saved) => {
                saved["delivery"] = row["delivery"].clone();
                saved["deliveredAt"] = delivered;
            }
            None => messages.push(row),
        }
    }
    Ok(())
}
/// The host check receipts of a task's current result. A reopened task keeps its
/// plan revision until its next execution baseline, so receipts recorded before
/// the latest reopen belong to the superseded result and are never presented again.
pub(super) fn checks(db: &rusqlite::Connection, task: &str) -> CoreResult<Value> {
    let mut items = Vec::new();
    let mut digest = Value::Null;
    let mut version = String::from("0");
    let mut query=db.prepare("SELECT id,payload_json FROM runtime_events WHERE task_id=? AND type IN ('NATIVE_COMMAND_FINISHED','NATIVE_CHECK_RERUN')
        AND json_extract(payload_json,'$.receipt.revision')=(SELECT revision FROM runtime_tasks WHERE task_id=runtime_events.task_id)
        AND id>coalesce((SELECT max(r.id) FROM runtime_events r WHERE r.task_id=runtime_events.task_id AND r.type='TASK_REOPENED'),0)
        ORDER BY id DESC LIMIT ?")?;
    // The newest receipts decide each check. A task with more than the bound is never refused: the
    // result is marked `checksPartial` (older receipts were not read) and the presenter keeps it unacceptable.
    let mut receipts = query
        .query_map(rusqlite::params![task, CHECK_RECEIPTS as i64 + 1], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let partial = receipts.len() > CHECK_RECEIPTS;
    receipts.truncate(CHECK_RECEIPTS);
    receipts.reverse();
    for (id, raw) in receipts {
        let v: Value = serde_json::from_str(&raw)?;
        let receipt = &v["receipt"];
        let argv = receipt["argv"].clone();
        let observation = &receipt["observation"];
        let reason = observation["failure"].as_str().unwrap_or("");
        // This code is returned before the verifier starts the command. A
        // generic incomplete receipt (timeout, cancellation, etc.) is not a skip.
        let skipped = observation["exit_code"].is_null()
            && reason == "native_verification_sandbox_unavailable";
        let outcome = if skipped {
            "not_run"
        } else if observation["complete"] == true && observation["exit_code"] == 0 {
            "passed"
        } else {
            "failed"
        };
        let mut item = json!({"name":argv.as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(" "),
            "command":argv,"sourceDigest":receipt["revision_digest"],"kind":"automated","source":"runtime","rerunnable":!skipped,"outcome":outcome,
            "detail":reason,"toolCallRef":receipt["tool_call_ref"]});
        if skipped {
            item["technicalReason"] = json!(reason);
        }
        if let Some(index) = items.iter().position(|i: &Value| i["command"] == argv) {
            items[index] = item;
        } else {
            items.push(item);
        }
        digest = receipt["revision_digest"].clone();
        version = id.to_string();
    }
    for item in &mut items {
        if item["sourceDigest"] != digest {
            item["outcome"] = json!("unverified");
            item["detail"] = json!("verification_review_revision_changed");
            item.as_object_mut().unwrap().remove("technicalReason");
        }
        item.as_object_mut().unwrap().remove("sourceDigest");
    }
    let mut snapshot = json!({"checks":items,"digest":digest,"sourceVersion":version});
    if partial {
        snapshot["checksPartial"] = json!(true);
    }
    Ok(snapshot)
}
/// Whether the current result has more host check receipts than one read presents. Accept is never decided from such a set.
pub(crate) fn receipts_partial(db: &rusqlite::Connection, task: &str) -> CoreResult<bool> {
    let count: i64 = db.query_row(
        "SELECT count(*) FROM runtime_events WHERE task_id=? AND type IN ('NATIVE_COMMAND_FINISHED','NATIVE_CHECK_RERUN')
        AND json_extract(payload_json,'$.receipt.revision')=(SELECT revision FROM runtime_tasks WHERE task_id=runtime_events.task_id)
        AND id>coalesce((SELECT max(r.id) FROM runtime_events r WHERE r.task_id=runtime_events.task_id AND r.type='TASK_REOPENED'),0)",
        [task],
        |r| r.get(0),
    )?;
    Ok(count > CHECK_RECEIPTS as i64)
}
pub(crate) const RECEIPTS_PARTIAL_REASON: &str = "This result has more check receipts than can be shown here. Request changes for a fresh, reviewable result.";
/// Brings a facts reply under the frame without refusing it: drops the oldest half of the largest worker
/// activity (naming the cursor that reads it back), then the oldest queued messages. True if anything moved.
/// The reply is serialized once (and once more to confirm a trimmed result): every cut is accounted for by
/// the serialized sizes of what it removes and changes, so a reply with hundreds of large worker pages is
/// fitted in linear time instead of being serialized again after each cut.
fn fit_frame(value: &mut Value) -> CoreResult<bool> {
    let limit = workspace_protocol::FRAME_BYTES - 2048;
    let key = |a: &Value| {
        (
            a["at"].as_i64().unwrap_or(0),
            a["sequence"].as_i64().unwrap_or(0),
        )
    };
    let size = |v: &Value| serde_json::to_vec(v).map(|b| b.len());
    // The compact length of a JSON array of items of these serialized lengths.
    let array = |items: &[usize]| 2 + items.iter().sum::<usize>() + items.len().saturating_sub(1);
    let mut trimmed = false;
    loop {
        let mut total = size(&*value)?;
        if total <= limit {
            return Ok(trimmed);
        }
        let mut activity: Vec<Vec<usize>> = match value["workers"].as_array() {
            Some(workers) => workers
                .iter()
                .map(|w| {
                    w["activity"].as_array().map_or(Ok(Vec::new()), |a| {
                        a.iter().map(size).collect::<Result<Vec<_>, _>>()
                    })
                })
                .collect::<Result<_, _>>()?,
            None => Vec::new(),
        };
        let mut messages: Option<Vec<usize>> = None;
        while total > limit {
            trimmed = true;
            let largest = activity
                .iter()
                .enumerate()
                .map(|(n, items)| (n, items.iter().sum::<usize>()))
                .filter(|(_, size)| *size > 0)
                .max_by_key(|(_, size)| *size);
            if let Some((n, _)) = largest {
                let worker = &mut value["workers"][n];
                // The worker without its activity, before and after its cursor fields change.
                let shell = |worker: &mut Value| -> CoreResult<usize> {
                    let items = std::mem::take(&mut worker["activity"]);
                    worker["activity"] = json!([]);
                    let len = size(worker);
                    worker["activity"] = items;
                    Ok(len?)
                };
                let before = shell(worker)?;
                let sizes = &mut activity[n];
                let old = array(sizes);
                let items = worker["activity"].as_array_mut().expect("measured above");
                let drop = items.len().div_ceil(2);
                let dropped: Vec<Value> = items.drain(..drop).collect();
                sizes.drain(..drop);
                let boundary = match items.first() {
                    Some(first) => key(first),
                    None => {
                        let last = key(dropped.last().expect("one dropped"));
                        (last.0, last.1 + 1)
                    }
                };
                worker["activityPartial"] = json!(true);
                // The queued-message bound a cursor already carries stays: only the activity bound moves.
                let carried = worker["activityCursor"]
                    .as_str()
                    .and_then(parse_cursor)
                    .map(|c| c.1)
                    .filter(|m| *m != (0, 0));
                worker["activityCursor"] = json!(cursor_text(Some(boundary), carried));
                let after = shell(worker)?;
                total = (total + after + array(&activity[n])).saturating_sub(before + old);
                continue;
            }
            match value["product"]["messages"].as_array_mut() {
                Some(m) if !m.is_empty() => {
                    let sizes = match &mut messages {
                        Some(sizes) => sizes,
                        None => messages.insert(m.iter().map(size).collect::<Result<Vec<_>, _>>()?),
                    };
                    let old = array(sizes);
                    let n = m.len().div_ceil(2);
                    m.drain(..n);
                    sizes.drain(..n);
                    total = (total + array(sizes)).saturating_sub(old);
                }
                _ => return refused("native_facts_limit"),
            }
        }
    }
}
/// Count published result generations through the identity of the presented or
/// accepted result. A synthesis that never completes and a reopen with no result
/// reserve no ordinal. Commands still bind to `sourceVersion`, not this count.
fn completed_result_count(
    db: &rusqlite::Connection,
    task: &str,
    upto: Option<i64>,
) -> CoreResult<u64> {
    let completed: i64 = db.query_row(
        "SELECT count(*) FROM runtime_events WHERE task_id=? AND type='TASK_STATE_CHANGED' AND id<=?
         AND json_extract(payload_json,'$.state')='COMPLETED'
         AND json_extract(payload_json,'$.previous') IS NOT 'COMPLETED'",
        (task, upto.unwrap_or(i64::MAX)),
        |r| r.get(0),
    )?;
    Ok(completed as u64)
}

fn accepted_result_number(db: &rusqlite::Connection, task: &str, record: &Value) -> CoreResult<Option<u64>> {
    let version = &record["acceptance"]["version"];
    let event = version.as_str().and_then(|value| value.parse::<i64>().ok()).or_else(|| version.as_i64());
    event.map(|event| completed_result_count(db, task, Some(event)).map(|count| count.max(1))).transpose()
}

/// Cheap owner-facing fields on the fast board. Use the same records as the
/// full facts read without asking for workers, reviews, or a folder observation.
/// Add a display ordinal on this presentation copy only; keep `version` and
/// `digest` as the saved identity used to validate actions.
pub(crate) fn project_board_owner_fields(store: &cortex_core::Store, project: &str, product: &mut Value) -> CoreResult<()> {
    let root = store.key().checkout_root().to_string_lossy();
    let ordinals = store.read(|db| project_owner_fields_on(db, project, &root, product))?;
    apply_accepted_result_numbers(product, ordinals);
    Ok(())
}

fn project_owner_fields_on(
    db: &rusqlite::Connection,
    project: &str,
    root: &str,
    product: &mut Value,
) -> CoreResult<Vec<(String, u64)>> {
    if !product["tasks"].is_object() {
        return Err(CoreError::Refused("state_unreadable"));
    }
    let mut ordinals = Vec::new();
    let mut query = db.prepare(
            "SELECT t.task_id, e.runtime_task_id,
                    o.options_json -> '$.settings', json_extract(o.options_json, '$.draftTitle')
             FROM workspace_tasks t JOIN workspace_projects p USING(project_id)
             LEFT JOIN workspace_task_options o USING(task_id)
             LEFT JOIN workspace_executions e ON e.execution_id=t.execution_id AND e.task_id=t.task_id
             WHERE t.project_id=? AND p.project_root=? AND p.activated_by=?
             ORDER BY t.sequence LIMIT 10001",
        )?;
    let rows = query.query_map((project, root, actor()), |row| Ok((
        row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?,
        row.get::<_, Option<String>>(2)?, row.get::<_, Option<String>>(3)?,
    )))?;
    let mut latest_settings = db.prepare(RUNTIME_SETTINGS)?;
    for (index, row) in rows.enumerate() {
        if index == 10000 {
            return Err(CoreError::Refused("machine_reply_too_large"));
        }
        let (draft, runtime, saved_settings, title) = row?;
        let settings = match runtime.as_deref() {
            Some(task) => runtime_settings_on(&mut latest_settings, task)?,
            None => None,
        };
        let settings = match (settings, saved_settings) {
            (Some(settings), _) => Some(settings),
            (None, Some(saved)) => Some(serde_json::from_str::<Value>(&saved)?),
            (None, None) => None,
        };
        if settings.is_some() || title.is_some() {
            let record = &mut product["tasks"][&draft];
            if !record.is_object() {
                *record = json!({});
            }
            if let Some(settings) = settings {
                record["settings"] = settings;
            }
            if let Some(title) = title {
                record["title"] = json!(title);
                record["titleState"] = json!("user");
            }
        }
        if let Some(task) = runtime {
            if let Some(ordinal) = accepted_result_number(db, &task, &product["tasks"][&draft])? {
                ordinals.push((draft, ordinal));
            }
        }
    }
    Ok(ordinals)
}

fn apply_accepted_result_numbers(product: &mut Value, ordinals: Vec<(String, u64)>) {
    for (draft, ordinal) in ordinals {
        if let Some(acceptance) = product["tasks"][&draft]["acceptance"].as_object_mut() {
            acceptance.insert("displayVersion".into(), json!(ordinal));
        }
    }
}
/// A node's worker status for the owner. A node the runtime still records as running is
/// working while its channel is starting or ready; only a recorded end state is failed.
/// Lines one worker-page edit shows. A Cortex write records its diff as the
/// whole previous text removed and the whole new text added (`native_project`);
/// this keeps only the changed lines, with up to three unchanged lines around
/// them, as one hunk whose counts match the recorded `add`/`del`. Anything that
/// is not that shape, or no change at all, shows no lines. Bounded, redacted.
pub(super) fn edit_hunk(recorded: &str) -> Vec<String> {
    const CONTEXT: usize = 3;
    const LINES: usize = 200;
    let mut rows = recorded.lines();
    let header = (rows.next(), rows.next(), rows.next());
    let (Some(a), Some(b), Some(h)) = header else {
        return Vec::new();
    };
    if !a.starts_with("--- ") || !b.starts_with("+++ ") || !h.starts_with("@@ ") {
        return Vec::new();
    }
    let (mut old, mut new) = (Vec::new(), Vec::new());
    for row in rows {
        match (row.strip_prefix('-'), row.strip_prefix('+')) {
            (Some(l), _) if new.is_empty() => old.push(l),
            (_, Some(l)) => new.push(l),
            _ => return Vec::new(),
        }
    }
    let head = old.iter().zip(&new).take_while(|(x, y)| x == y).count();
    let tail = old[head..]
        .iter()
        .rev()
        .zip(new[head..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (old_end, new_end) = (old.len() - tail, new.len() - tail);
    if head == old_end && head == new_end {
        return Vec::new();
    }
    let (before, after) = (head.min(CONTEXT), tail.min(CONTEXT));
    let start = head - before;
    let (old_count, new_count) = (old_end - start + after, new_end - start + after);
    let at = |count: usize| if count == 0 { start } else { start + 1 };
    let mut out = vec![format!(
        "@@ -{},{old_count} +{},{new_count} @@",
        at(old_count),
        at(new_count)
    )];
    out.extend(old[start..head].iter().map(|l| format!(" {l}")));
    out.extend(old[head..old_end].iter().map(|l| format!("-{l}")));
    out.extend(new[head..new_end].iter().map(|l| format!("+{l}")));
    out.extend(
        old[old_end..old_end + after]
            .iter()
            .map(|l| format!(" {l}")),
    );
    if out.len() > LINES + 1 {
        let more = out.len() - LINES - 1;
        out.truncate(LINES + 1);
        out.push(format!(
            "… {more} more line{} in Changes",
            if more == 1 { "" } else { "s" }
        ));
    }
    out.into_iter()
        .map(|l| crate::machine::redact_display_text(&l.chars().take(2000).collect::<String>()))
        .collect()
}
/// Latest external snapshot per assignment attempt. Command output and intermediate polls stay in the store.
fn external_job_displays(db: &rusqlite::Connection, task: &str) -> CoreResult<std::collections::HashMap<(String, String), Value>> {
    let mut query = db.prepare("SELECT payload_json FROM runtime_events WHERE id IN (
        SELECT max(id) FROM runtime_events WHERE task_id=? AND type='WORKER_WAIT_CHANGED'
        AND json_extract(payload_json,'$.kind')='external_job'
        GROUP BY json_extract(payload_json,'$.assignment_ref'),json_extract(payload_json,'$.attempt_id'))")?;
    let mut rows = query.query([task])?;
    let mut displays = std::collections::HashMap::new();
    while let Some(row) = rows.next()? {
        let wait: Value = serde_json::from_str(&row.get::<_, String>(0)?)?;
        let (Some(assignment), Some(attempt), Some(run)) = (wait["assignment_ref"].as_str(), wait["attempt_id"].as_str(), wait["job"]["run_id"].as_str()) else { continue };
        let open = wait["status"] == "open";
        let observed = &wait["last_observation"];
        let state = wait["external_job_outcome"]["state"].as_str().or(observed["state"].as_str());
        displays.insert((assignment.to_owned(), attempt.to_owned()), json!({
            "runId": run, "open": open, "state": state,
            "observedAt": observed["observed_at_ms"].as_i64(),
            "nextCheck": if open { wait["next_probe_ms"].as_i64() } else { None },
            "deadline": wait["deadline_ms"].as_i64()
        }));
    }
    Ok(displays)
}

/// The engine, model and effort a worker's engine session was configured with, from the
/// record its session start wrote once the engine confirmed them, newest session of this
/// worker first. Null while no session of it was configured (not started yet, an older
/// store without the record): never another session's route, such as the coordinator's.
pub(super) fn worker_route(
    db: &rusqlite::Connection,
    task: &str,
    assignment: &str,
) -> CoreResult<Value> {
    let raw: Option<String> = db.query_row("SELECT e.payload_json FROM runtime_events e JOIN trusted_channels c
        ON c.task_id=e.task_id AND c.channel_id=json_extract(e.payload_json,'$.channel_id')
        WHERE e.task_id=? AND e.type='NATIVE_SESSION_CONFIGURED' AND c.role='worker' AND c.assignment_id=? ORDER BY e.id DESC LIMIT 1",
        (task, assignment), |r| r.get(0)).optional()?;
    let Some(p) = raw
        .map(|raw| serde_json::from_str::<Value>(&raw))
        .transpose()?
    else {
        return Ok(Value::Null);
    };
    let (Some(engine), Some(model)) = (
        p["engine"].as_str(),
        p["model"].as_str().filter(|m| !m.is_empty()),
    ) else {
        return Ok(Value::Null);
    };
    let effort = ["thought_level", "effort", "reasoning_effort"]
        .iter()
        .find_map(|k| p["parameters"][k].as_str().filter(|s| !s.is_empty()))
        .unwrap_or("");
    let mut route = json!({"engine":engine,"model":model,"effort":effort});
    // The engine's own name for the model, recorded with the configured session; an older
    // record has none and the desktop resolves the id through its catalogue.
    if let Some(label) = p["model_label"].as_str().filter(|l| !l.is_empty()) {
        route["modelLabel"] = json!(label);
    }
    // Why a reviewer got its route, from the recorded route decision.
    let rule: Option<String> = db.query_row("SELECT json_extract(payload_json,'$.decision.review_route.rule') FROM runtime_events
        WHERE task_id=? AND type='NATIVE_ROUTE_SELECTED' AND json_extract(payload_json,'$.assignment_ref')=? ORDER BY id DESC LIMIT 1",
        (task, assignment), |r| r.get(0)).optional()?.flatten();
    let why = match rule.as_deref() {
        Some("different_from_all_authors") => Some("A model you prefer for review, different from every model that wrote the work"),
        Some("different_from_dominant_author") => Some("A model you prefer for review, different from the model that wrote most of the change"),
        Some("same_model_fresh_session") => Some("A model you prefer for review that also wrote part of the work, reviewing in a fresh session: no other review model was usable"),
        Some("no_review_preferred_model") => Some("No model you prefer for review was usable, so another model reviews"),
        Some("no_authors") => Some("A model you prefer for review"),
        _ => None,
    };
    if let Some(why) = why {
        route["why"] = json!(why);
    }
    Ok(route)
}
pub(super) fn worker_status(node: &str, process: &str, task_state: &str) -> &'static str {
    match (node, process) {
        ("running", "ready" | "starting") => "working",
        ("completed", _) => "completed",
        ("cancelled", _) => "cancelled",
        // A worker that reported its assignment failed stays failed (with its dead end, `blockerKind`) whatever the task does
        // next: read as cancelled while the task waited for the owner, it flipped Cancelled -> Failed once the task moved on.
        ("failed", _) => "failed",
        // No outcome is recorded yet (its session ended, or stopped while the task waits
        // for the owner): never a terminal label the runtime has not recorded. Inferred
        // from the task state, it read Cancelled -> Failed -> its real dead end
        // ("Could not run here") as the task moved on (2026-11-25).
        ("running" | "pending", _) if task_state == "WAITING_USER" => "paused",
        ("running" | "pending", _) => "unknown",
        _ if task_state == "WAITING_USER" => "cancelled",
        _ => "failed",
    }
}
/// A finished result's identity is its Python-parity review identity (Python
/// `result_projection`: version = the task's latest event), which Accept, owner
/// reruns and the presented result share. Without one, the check identity stays.
/// How long a deferring presentation read (`defer`) waits for the folder observation
/// before it answers with pending review facts (`pending_reviews`).
pub(crate) const OBSERVATION_WAIT: std::time::Duration = std::time::Duration::from_millis(500);
/// Why Accept is off while the folder observation of a deferring read is still running.
pub(crate) const CHECKING_REASON: &str = "Checking the result against the project\u{2026}";
/// The completed results of a deferring read whose folder observation has not finished:
/// each keeps its own record (summary, version, runtime checks) and carries a pending
/// review with Accept off. No digest, staleness or acceptance is claimed from it.
fn pending_reviews(facts: &mut Value, completed: &[(String, String, Option<String>, u64)]) {
    for (draft, _, synthesis, ordinal) in completed {
        let task = &mut facts["product"]["tasks"][draft];
        if !task["result"].is_object() {
            task["result"] = json!({"checks":[]});
        }
        let result = &mut task["result"];
        result["digest"] = Value::Null;
        result["acceptanceAvailable"] = json!(false);
        result["summary"] = json!(synthesis
            .as_deref()
            .unwrap_or("Native result summary unavailable."));
        result["version"] = json!(ordinal);
        task["reviewActions"] = json!({"accept":false,"pending":true,"requestChanges":true,
            "reason":CHECKING_REASON,"unblockAction":null,"acknowledgeOpenChecks":false});
        task["workspaceDigest"] = Value::Null;
    }
}
fn identify(result: &mut Value, actions: &Value) {
    if let (Some(version), Some(digest)) = (actions["version"].as_str(), actions["digest"].as_str())
    {
        result["sourceVersion"] = json!(version);
        result["digest"] = json!(digest);
    }
}
impl Runtime {
    /// Python-parity review actions of a COMPLETED native result, bound to the
    /// native verifier's digest of the project folder. None if not completed.
    async fn review(
        &self,
        project: &str,
        task: &str,
        draft: &str,
        execution: &str,
    ) -> CoreResult<Option<(Value, bool)>> {
        let t = task.to_owned();
        let completed: bool = recv(self.host.executor.read(move |db| {
            Ok(db.query_row(
                "SELECT EXISTS(SELECT 1 FROM runtime_tasks WHERE task_id=? AND state='COMPLETED')",
                [&t],
                |r| r.get(0),
            )?)
        })?)
        .await?;
        if !completed {
            return Ok(None);
        }
        let record = match &self.host.workspace_state {
            Some(state) => crate::machine::native_product(state, project)
                .map(|p| p["tasks"][draft].clone())
                .unwrap_or(Value::Null),
            None => Value::Null,
        };
        // The rerun-check identity check decides on the folder as it is now.
        let native = crate::machine::task_facts::native_observation(&self.host.root).await;
        self.reviews(project, vec![(execution.to_owned(), record)], native, false)
            .await
            .map(|mut r| r.pop().map(|(actions, work, _)| (actions, work)))
    }
    async fn reviews(
        &self,
        project: &str,
        completed: Vec<(String, Value)>,
        native: Option<String>,
        recent: bool,
    ) -> CoreResult<Vec<(Value, bool, Option<String>)>> {
        let root = self.host.root.clone();
        let project = project.to_owned();
        let mut observations = Vec::with_capacity(completed.len());
        for (execution, _) in &completed {
            observations.push(crate::machine::task_facts::execution_observation(
                &root, &project, execution, native.as_deref(), recent,
            ).await);
        }
        tokio::task::spawn_blocking(move || {
            crate::machine::task_facts::native_reviews(
                &root, &project, &completed, &observations,
            ).into_iter().zip(observations).map(|((actions, work), observed)| {
                (actions, work, observed)
            }).collect()
        })
        .await
        .map_err(|_| CoreError::Refused("native_facts_unavailable"))
    }
    /// Existing presentation DTOs, read from the native owner's one store, with a fresh
    /// folder observation. No helper. The service reads `owner_facts_observed`.
    #[cfg(test)]
    pub(super) async fn owner_facts(
        &self,
        project: &str,
        product: Value,
        params: Value,
    ) -> CoreResult<Value> {
        self.owner_read(project, product, params, false, None).await
    }
    /// `owner_facts` with its folder observation already started (the service passes
    /// `machine::task_facts::recent_observation` of the project root),
    /// so the folder is observed while the saved records and the store are read. An
    /// observation the read turns out not to need is stopped.
    pub(crate) async fn owner_facts_observed(
        &self,
        project: &str,
        product: Value,
        params: Value,
        observing: tokio::task::JoinHandle<CoreResult<String>>,
    ) -> CoreResult<Value> {
        self.owner_read(project, product, params, false, Some(observing))
            .await
    }
    /// The worker rows of `owner_facts` alone (`workers`): the same rows, cursors and
    /// pages, without the product facts, folder observation and result reviews that a
    /// worker read never returns. The frame bound applies to the rows themselves.
    pub(crate) async fn owner_workers(&self, project: &str, params: Value) -> CoreResult<Value> {
        let facts = self
            .owner_read(
                project,
                json!({"tasks":{},"sprints":[],"messages":[]}),
                params,
                true,
                None,
            )
            .await?;
        Ok(facts["workers"].clone())
    }
    async fn owner_read(
        &self,
        project: &str,
        mut product: Value,
        params: Value,
        workers_only: bool,
        observing: Option<tokio::task::JoinHandle<CoreResult<String>>>,
    ) -> CoreResult<Value> {
        // A started observation never outlives this read, whatever it returns, except
        // that a deferring read (`defer`) that stops waiting for it leaves it to finish:
        // it is a presentation observation, and the read that follows takes it over.
        let defer = params["defer"] == true;
        struct Started(Option<tokio::task::JoinHandle<CoreResult<String>>>);
        impl Drop for Started {
            fn drop(&mut self) {
                if let Some(observing) = self.0.take() {
                    observing.abort();
                }
            }
        }
        let mut observing = Started(observing);
        let registered = project.to_owned();
        let root = self.host.root.clone();
        let (mut facts, completed) = recv(self.host.executor.read(move |db| {
            let tasks=db.prepare("SELECT t.task_id,e.execution_id,e.runtime_task_id,r.state,r.synthesis FROM workspace_tasks t
                JOIN workspace_projects p ON p.project_id=t.project_id
                JOIN workspace_executions e ON e.execution_id=t.execution_id AND e.task_id=t.task_id
                JOIN runtime_tasks r ON r.task_id=e.runtime_task_id JOIN tasks base ON base.id=r.task_id
                WHERE t.project_id=? AND p.project_root=? AND base.project_root=p.project_root
                ORDER BY t.rowid DESC LIMIT 1001")?
                .query_map((&registered, root.to_str()),|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,Option<String>>(4)?)))?
                .collect::<Result<Vec<_>,_>>()?;
            // A large project is never refused: the newest 1000 tasks are read and the rest is named in `partial`.
            let mut partial=serde_json::Map::new();
            let mut tasks=tasks;
            if tasks.len()>1000 {tasks.truncate(1000);partial.insert("tasks".into(),json!(true));}
            tasks.reverse();
            let cursors:Option<((i64,i64),(i64,i64))>=match params["cursor"].as_str() {
                None=>None,
                Some(c)=>Some(parse_cursor(c).ok_or(CoreError::Refused("invalid_cursor"))?),
            };
            let (cursor,msg_cursor)=(cursors.map(|c|c.0),cursors.map(|c|c.1));
            let mut workers=Vec::new();
            let mut completed=Vec::new();
            let accepted_ordinals = if workers_only { Vec::new() } else {
                // Even tasks outside the bounded worker/result detail window have these board fields.
                project_owner_fields_on(db, &registered, &root.to_string_lossy(), &mut product)?
            };
            // Edit lines share one bound per read, well inside the frame; beyond it an edit shows its counts only.
            let mut diff_budget:usize=1_000_000;
            let mut step_budget:usize=2_000_000;
            let mut narration_budget:usize=400_000;
            for (draft,execution,task,state,synthesis) in tasks {
                let wanted=!params["taskIds"].as_array().is_some_and(|a|!a.contains(&json!(draft)));
                // A worker read returns no product: only its requested tasks' rows are read.
                if workers_only && !wanted {continue;}
                if !workers_only {
                let finished=completed_result_count(db,&task,None)?;
                let ordinal=if state=="COMPLETED" {finished.max(1)} else {finished+1};
                if state=="COMPLETED" { completed.push((draft.clone(),execution.clone(),synthesis.clone(),ordinal)); }
                owner_steering(db,&task,&draft,wanted,&mut product)?;
                // Only this result's host checks: a reopened task shows none until its next run records them.
                let mut result=checks(db,&task)?;
                if result["checks"].as_array().is_some_and(|a|!a.is_empty()) {
                    result["kind"]=json!("work");result["acceptanceAvailable"]=json!(false);
                    result["summary"]=json!(if state=="COMPLETED" {
                        synthesis.as_deref().unwrap_or("Native result summary unavailable.")
                    } else {"Native host command observations; owner reruns do not certify completion."});
                    result["version"]=json!(ordinal);
                    let presented = &mut product["tasks"][&draft];
                    presented["result"] = result;
                    // These are check observations, not a refusal of the final result.
                    // The independently read board can already be in Review by the time
                    // these facts are displayed. Preserve any recorded owner decision.
                    if matches!(state.as_str(), "EXECUTING" | "REVIEWING" | "VERIFYING" | "RECONCILING")
                        && presented["reviewActions"].is_null()
                    {
                        presented["reviewActions"] = json!({"accept":false,"pending":true,
                            "reason":"Waiting for Cortex to finish this result…","unblockAction":"wait"});
                    }
                }
                }
                // The newest queued guidance messages ride with the product; older ones are read, per worker,
                // behind the cursor its page returns (`guidance_floor` is where the product's window ends).
                let (queued,oldest,more_queued)=guidance(db,&task,&draft,None,None)?;
                let guidance_floor=if more_queued {oldest} else {None};
                if !workers_only {product["messages"].as_array_mut().ok_or(CoreError::Refused("state_unreadable"))?.extend(queued);}
                if !wanted {continue;}
                let usage = crate::notifier::progress::attempt_tokens(db, &task)?;
                // What the task spent and since when it has made no progress, for the task page (`native_progress`).
                if !workers_only && product["tasks"][&draft].is_object() {
                    product["tasks"][&draft]["spend"]=crate::notifier::progress::read(db,&task,crate::notifier::progress::now_ms())?.json();
                    let (elapsed, running_since, tokens) = crate::machine::coordinator_metrics(db, &task, &usage)?;
                    product["tasks"][&draft]["coordinatorMetrics"] = json!({"elapsedMs":elapsed,"runningSince":running_since,"usage":tokens});
                    // The runtime's own verification commands belong to no worker; the Runtime verification page lists them.
                    let unowned=present_worker_commands(&worker_command_rows(db,&task)?,None);
                    if !unowned.is_empty() {product["tasks"][&draft]["verificationCommands"]=json!(unowned);}
                }
                let nodes=db.prepare(&format!("SELECT n.assignment_ref,n.role,n.objective,n.status,p.status,n.scope_json,n.result_json,n.revision,p.attempt_id,n.node_id,{},{},p.instruction_delivery FROM runtime_nodes n
                    JOIN delegation_provisioning p ON p.task_id=n.task_id AND p.idempotency_key=n.assignment_ref
                    WHERE n.task_id=? ORDER BY n.rowid DESC LIMIT 1001",ms("p.created_at"),ms("p.updated_at")))?
                    .query_map([&task],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,Option<String>>(6)?,r.get::<_,i64>(7)?,r.get::<_,Option<String>>(8)?,r.get::<_,Option<String>>(9)?,r.get::<_,Option<i64>>(10)?,r.get::<_,Option<i64>>(11)?,r.get::<_,Option<String>>(12)?)))?
                    .collect::<Result<Vec<_>,_>>()?;
                let mut nodes=nodes;
                if nodes.len()>1000 {nodes.truncate(1000);partial.insert("workers".into(),json!(true));}
                nodes.reverse();
                // A rerun event is the runtime's authoritative link between the
                // finished review and its follow-up. Keep it beside the worker
                // projection so Work details can explain both rows without
                // parsing model prose.
                let review_reruns:Vec<Value>=db.prepare("SELECT payload_json FROM runtime_events WHERE task_id=? AND type='REVIEW_RERUN' ORDER BY id")?
                    .query_map([&task],|r|r.get::<_,String>(0))?
                    .collect::<Result<Vec<_>,_>>()?.into_iter()
                    .map(|raw|serde_json::from_str::<Value>(&raw).map_err(|_|rusqlite::Error::InvalidQuery))
                    .collect::<Result<Vec<_>,_>>()?;
                // A worker of an earlier version (the plan revision moved on, or the task was
                // reopened after it) is history: its checks are not the current version's.
                let (current_revision,reopened,plan):(i64,Option<i64>,Option<String>)=db.query_row("SELECT revision,(SELECT max(json_extract(payload_json,'$.revision')) FROM runtime_events WHERE task_id=runtime_tasks.task_id AND type='TASK_REOPENED'),plan_json FROM runtime_tasks WHERE task_id=?",
                    [&task],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
                if !workers_only && reopened.is_none_or(|r| r < current_revision) && product["tasks"][&draft].is_object() {
                    let assignments=nodes.iter().filter(|n|n.7==current_revision)
                        .filter_map(|n|n.9.as_deref().map(|node|(node,n.0.as_str())))
                        .collect::<std::collections::HashMap<_,_>>();
                    let plan=plan.as_deref().and_then(|p|serde_json::from_str(p).ok()).unwrap_or(Value::Null);
                    let preview=worker_plan(&plan,current_revision,&assignments);
                    if !preview.is_null() {product["tasks"][&draft]["workerPlan"]=preview;}
                }
                // The task timeline's own retained tool rows, grouped by call: a worker's
                // page shows its reads, searches, skill reads and other steps from them.
                let session:Option<String>=db.query_row("SELECT acp_session_id FROM workspace_executions WHERE execution_id=?",[&execution],|r|r.get(0)).optional()?;
                let mut calls=std::collections::HashMap::<String,Vec<(String,i64,i64,Option<i64>)>>::new();
                if let Some(session)=&session {
                    for row in db.prepare(&format!("SELECT json_extract(update_json,'$.toolCallId'),min(seq),max(seq),min({}) FROM host_updates
                        WHERE session_id=? AND json_valid(update_json) AND json_type(update_json,'$.toolCallId')='text'
                        GROUP BY 1 ORDER BY 2 DESC",ms("created_at")))?
                        .query_map([session],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,Option<i64>>(3)?)))? {
                        let (call,first,last,at)=row?;
                        if let Some((attempt,_))=call.split_once(':') { calls.entry(attempt.to_owned()).or_default().push((call.clone(),first,last,at)); }
                    }
                }
                // Every retained update of the presented workers' calls, read in one pass over the session
                // (oldest first, with its seq) instead of one session scan per call.
                let mut updates=std::collections::HashMap::<String,(Vec<i64>,Vec<String>)>::new();
                if let Some(session)=&session {
                    let needed:std::collections::HashSet<&str>=nodes.iter()
                        .filter(|n|params["workerId"].as_str().is_none_or(|w|w==n.0))
                        .filter_map(|n|n.8.as_deref().and_then(|a|calls.get(a)))
                        .flatten().map(|c|c.0.as_str()).collect();
                    if !needed.is_empty() {
                        let mut q=db.prepare("SELECT seq,json_extract(update_json,'$.toolCallId'),update_json FROM host_updates
                            WHERE session_id=? AND json_valid(update_json) AND json_type(update_json,'$.toolCallId')='text' ORDER BY seq")?;
                        let mut rows=q.query([session])?;
                        while let Some(r)=rows.next()? {
                            let call:String=r.get(1)?;
                            if needed.contains(call.as_str()) { let u=updates.entry(call).or_default(); u.0.push(r.get(0)?); u.1.push(r.get(2)?); }
                        }
                    }
                }
                // The task's command receipts, read once for all its workers (each worker filters its own below).
                let mut command_rows=None;
                // Each channel's write receipts by (path, content), oldest first (see the edit rows below).
                let mut receipts=std::collections::HashMap::<String,std::collections::HashMap<(String,String),Vec<i64>>>::new();
                // The plan revisions the workers ran under: a superseded worker names the one that replaced it.
                let revisions:std::collections::BTreeSet<i64>=nodes.iter().map(|n|n.7).collect();
                let mut worker_waits = external_job_displays(db, &task)?;
                for (id,role,goal,status,process,scope,node_result,revision,attempt,node,started,updated,delivery) in nodes {
                    if params["workerId"].as_str().is_some_and(|w|w!=id) {continue;}
                    let superseded=revision<current_revision || reopened.is_some_and(|r|revision<=r);
                    if command_rows.is_none() {
                        command_rows=Some(worker_command_rows(db, &task)?);
                    }
                    let mut activity=present_worker_commands(
                        command_rows.as_deref().unwrap_or_default(), Some(&id));
                    // Project writes the worker's own channel recorded (the host verifier never edits).
                    let mut edits=Vec::<(String,u64,u64)>::new();
                    // The n-th write of one content to one path by one channel is that
                    // channel's n-th completed request recording it (both commit together).
                    let mut seen=std::collections::HashMap::<(String,String,String),i64>::new();
                    let writes=db.prepare(&format!("SELECT e.id,e.payload_json,{} FROM runtime_events e JOIN trusted_channels c ON c.task_id=e.task_id AND c.channel_id=json_extract(e.payload_json,'$.channel_id')
                        WHERE e.task_id=? AND e.type='NATIVE_PROJECT_WRITTEN' AND c.assignment_id=? ORDER BY e.id",ms("e.created_at")))?
                        .query_map((&task,&id),|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,Option<i64>>(2)?)))?
                        .collect::<Result<Vec<_>,_>>()?;
                    // Totals and the n-th-write counting cover every write; only the newest rows before the
                    // cursor are looked up in full and listed (older ones are read on a later page).
                    let before=|event:i64,stamp:Option<i64>|cursor.is_none_or(|(a,s)|(stamp.unwrap_or(0),event)<(a,s));
                    let listed_from=writes.iter().filter(|(e,_,s)|before(*e,*s)).count().saturating_sub(PAGE);
                    let mut rank=0usize;
                    for (event,raw,stamp) in writes {
                        let v:Value=serde_json::from_str(&raw)?;
                        let listed=before(event,stamp) && {rank+=1;rank>listed_from};
                        let Some(path)=v["path"].as_str() else {continue};
                        let (add,del)=(v["add"].as_u64().unwrap_or(0),v["del"].as_u64().unwrap_or(0));
                        let (channel,sha)=(v["channel_id"].as_str().unwrap_or_default().to_owned(),v["sha256"].as_str().unwrap_or_default().to_owned());
                        let nth=seen.entry((channel.clone(),path.to_owned(),sha.clone())).or_insert(0);
                        let recorded:Option<(Option<String>,Option<bool>)>=if listed {
                            // The channel's complete write receipts, read once per task: each listed edit
                            // then looks its n-th receipt up by row instead of rescanning the channel's requests.
                            let own=match receipts.entry(channel.clone()) {
                                std::collections::hash_map::Entry::Occupied(e)=>e.into_mut(),
                                std::collections::hash_map::Entry::Vacant(e)=>{
                                    let mut by=std::collections::HashMap::<(String,String),Vec<i64>>::new();
                                    let mut q=db.prepare("SELECT rowid,json_extract(result_json,'$.reply.structuredContent.path'),json_extract(result_json,'$.reply.structuredContent.sha256')
                                        FROM runtime_requests WHERE task_id=? AND actor=? AND operation IN ('project_write','project_edit') AND json_valid(result_json)
                                          AND json_extract(result_json,'$.complete')=1 AND json_type(result_json,'$.reply.structuredContent.path')='text'
                                          AND json_type(result_json,'$.reply.structuredContent.sha256')='text' ORDER BY rowid")?;
                                    let mut rows=q.query((&task,&channel))?;
                                    while let Some(r)=rows.next()? { by.entry((r.get(1)?,r.get(2)?)).or_default().push(r.get(0)?); }
                                    e.insert(by)
                                }
                            };
                            match own.get(&(path.to_owned(),sha.clone())).and_then(|rows|rows.get(*nth as usize)) {
                                Some(row)=>db.query_row("SELECT json_extract(result_json,'$.reply.structuredContent.diff'),json_extract(result_json,'$.reply.structuredContent.diff_truncated') FROM runtime_requests WHERE rowid=?",
                                    [row],|r|Ok((r.get(0)?,r.get(1)?))).optional()?,
                                None=>None,
                            }
                        } else {None};
                        *nth+=1;
                        match edits.iter_mut().find(|e|e.0==path) {
                            Some(e)=>{e.1+=add;e.2+=del;}
                            None=>edits.push((path.to_owned(),add,del)),
                        }
                        if !listed {continue;}
                        let lines=match recorded {
                            Some((Some(diff),Some(false))) if diff_budget>0 => edit_hunk(&diff),
                            _ => Vec::new(),
                        };
                        diff_budget=diff_budget.saturating_sub(lines.iter().map(|l|l.len()+8).sum());
                        activity.push(json!({"sequence":event,"kind":"edit","text":"Edited","code":path,"at":stamp,
                            "diff":{"add":add,"del":del,"lines":lines}}));
                    }
                    // Commands and edits are windowed together below; a cut before the window is more pages, never a refusal.
                    let mut more=listed_from>0;
                    let mut floor:Option<(i64,i64)>=if more {activity.iter().filter(|a|a["kind"]=="edit").map(|a|(a["at"].as_i64().unwrap_or(0),a["sequence"].as_i64().unwrap_or(0))).min()} else {None};
                    // Its other tool steps (reads, skill reads, searches, Git, engine tools) as
                    // the task timeline shows them. Its Cortex commands and writes are above
                    // with their receipts, so only a refused one is repeated as a step. The
                    // newest steps fill what the bound leaves; a cut keeps `activityPartial` and its `activityCursor`.
                    // Refusals of this attempt's result submissions, by code only, oldest first.
                    // With each code, the outstanding items it named (paths, report ids or parts), if any.
                    let refusals = if let Some(attempt) = attempt.as_deref() {
                        worker_refusal_summary(db, &task, attempt)?
                    } else {
                        Value::Null
                    };
                    if let (Some(session),Some(own))=(&session,attempt.as_deref().and_then(|a|calls.get(a))) {
                        let mut steps=Vec::new();
                        for (call,first,last,stamp) in own {
                            if cursor.is_some_and(|(a,s)|(stamp.unwrap_or(0),STEP_SEQUENCE+first)>=(a,s)) {continue;}
                            if steps.len()==PAGE {more=true;floor=floor.max(Some(steps.iter().map(|i:&Value|(i["at"].as_i64().unwrap_or(0),i["sequence"].as_i64().unwrap_or(0))).min().unwrap()));break;}
                            let step=match updates.get(call.as_str()).filter(|u|u.0.last()==Some(last)) {
                                Some(read)=>{
                                    cortex_core::projections::tool_step_from(db,session,*last,read.1.last().expect("filtered above"),call,&read.1)?
                                }
                                None=>{
                                    let raw:Option<String>=db.query_row("SELECT update_json FROM host_updates WHERE session_id=? AND seq=?",(session,last),|r|r.get(0)).optional()?;
                                    raw.map(|raw|cortex_core::projections::tool_step(db,session,*last,&raw)).transpose()?.flatten()
                                }
                            };
                            let Some((text,status))=step else {continue};
                            let mut item=json!({"sequence":STEP_SEQUENCE+first,"kind":"tool","text":text,"at":stamp,"toolCallRef":call});
                            if let Some(body)=text.strip_prefix(STEP_PREFIX) {
                                let mut d:Value=serde_json::from_str(body)?;
                                let title=d["title"].as_str().unwrap_or("").to_owned();
                                let operation=title.rsplit("__").next().unwrap_or("").rsplit('.').next().unwrap_or("").trim().to_lowercase();
                                if matches!(operation.as_str(),"command_run"|"project_edit"|"project_write") && d["failure"].as_str().is_none_or(|f|f.trim().is_empty()) {continue;}
                                // Edit text and command output share one bound per read; beyond it a step names its target only.
                                let size=body.len();
                                if size>step_budget { for key in ["oldText","newText","output","input"] { if let Some(m)=d.as_object_mut() {m.remove(key);} } }
                                let args=d.to_string();
                                step_budget=step_budget.saturating_sub(args.len());
                                item["text"]=json!(if title.is_empty() {"Tool activity"} else {title.as_str()});
                                item["args"]=json!(args);
                            }
                            item["error"]=json!(status.as_deref()==Some("failed"));
                            steps.push(item);
                        }
                        // A refused result submission names its recorded refusal only when the
                        // binding is exact: as many failed submissions as recorded refusals of
                        // this attempt, and one refusal code (or one submission). Otherwise the
                        // step stays as recorded and the worker card carries the refusals.
                        let mut submits:Vec<usize>=steps.iter().enumerate().filter(|(_,s)|s["error"]==true
                            && s["text"].as_str().unwrap_or("").rsplit("__").next().unwrap_or("").rsplit('.').next().unwrap_or("").trim()=="result_submit")
                            .map(|(n,_)|n).collect();
                        submits.sort_by_key(|n|steps[*n]["sequence"].as_i64().unwrap_or(0));
                        if !submits.is_empty()
                            && refusals["count"].as_u64() == Some(submits.len() as u64)
                            && refusals["codes"].as_array().is_some_and(|codes| codes.len() == 1)
                        {
                            for n in submits { steps[n]["refusal"] = refusals["code"].clone(); }
                        }
                        activity.extend(steps);
                    }
                    if let (Some(session),Some(a))=(&session,attempt.as_deref()) {
                        let (notes,cut)=narration(db,session,a,&mut narration_budget,cursor)?;
                        if cut {
                            more=true;
                            if let Some(oldest)=notes.iter().map(|i|(i["at"].as_i64().unwrap_or(0),i["sequence"].as_i64().unwrap_or(0))).min() {floor=floor.max(Some(oldest));}
                        }
                        activity.extend(notes);
                    }
                    let key=|a:&Value|(a["at"].as_i64().unwrap_or(0),a["sequence"].as_i64().unwrap_or(0));
                    activity.retain(|a|cursor.is_none_or(|c|key(a)<c));
                    activity.sort_by_key(key);
                    // A page is the newest PAGE rows. Nothing is cut for good: the rest is read from `activityCursor`,
                    // and a row below a cut source's oldest supplied row waits for that source's next page.
                    if let Some(f)=floor {activity.retain(|a|key(a)>=f);}
                    if activity.len()>PAGE {activity.drain(..activity.len()-PAGE);more=true;}
                    // This worker's queued messages older than the product's window (or than the cursor's), the same way.
                    let (worker_messages,message_next)=match msg_cursor {
                        Some(before)=>{let (found,oldest,more_found)=guidance(db,&task,&draft,Some(&id),Some(before))?;(found,if more_found {oldest} else {None})}
                        None=>(Vec::new(),guidance_floor),
                    };
                    let page_cursor=cursor_text(if more {activity.first().map(key).or(floor)} else {None},message_next);
                    let worker_result=node_result.as_deref().and_then(|raw|serde_json::from_str::<Value>(raw).ok())
                        .filter(|r|r.is_object() && (status=="completed" || (status=="failed" && r["assignment_outcome"]=="failed")))
                        .map(|r|{
                            let reported=r["checks"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                            // A failure the runtime's fresh assessment still derives as closed by a later passing run of the same check,
                            // retracted or superseded is the check's history, not its state: the worker's current checks leave it out.
                            // A persisted reference alone is never taken on trust.
                            let settled=crate::machine::withdrawn_checks(db,&task,Some(id.as_str()),&r,reported);
                            let checks=reported.iter().zip(settled).filter(|(c,gone)|c.is_object() && !gone).map(|(c,_)|json!({"name":c["name"].as_str().unwrap_or(""),
                                "outcome":match c["outcome"].as_str(){Some(s @ ("passed"|"failed"|"not_run"|"unverified"))=>s,_=>"unverified"},
                                "detail":c["blocker"].as_str().unwrap_or(""),"source":"worker"})).collect::<Vec<_>>();
                            let summary=r["summary"].as_str().filter(|s|!s.is_empty()).map(|s|s.chars().take(8000).collect::<String>())
                                .unwrap_or_else(||if r["report_ref"].is_string() {"The worker's report holds its result.".to_owned()} else {String::new()});
                            let mut result=json!({"summary":summary,"checks":checks,
                                "edits":edits.iter().map(|(path,add,del)|json!({"path":path,"add":add,"del":del})).collect::<Vec<_>>()});
                            if let Some(report)=r["report_ref"].as_str() {result["reportId"]=json!(report);}
                            // The worker itself reported the assignment failed: the card says so.
                            if status == "failed" {
                                crate::native_results::add_failed_result_fields(&mut result, &r);
                            }
                            result
                        })
                        .filter(|r|!r["summary"].as_str().unwrap_or("").is_empty());
                    let review_info = if role.contains("review") {
                        let recorded = node_result.as_deref().and_then(|raw|serde_json::from_str::<Value>(raw).ok());
                        let outgoing = review_reruns.iter().find(|event| event["review"].as_str() == Some(id.as_str()));
                        let incoming = review_reruns.iter().find(|event| event["rerun"].as_str() == Some(id.as_str()));
                        let mut info = serde_json::Map::new();
                        if let Some(verdict)=recorded.as_ref().and_then(|r|r["verdict"].as_str()).filter(|v| matches!(*v,"APPROVE"|"REQUEST_CHANGES"|"BLOCK"|"INCOMPLETE")) {
                            info.insert("verdict".into(),json!(verdict));
                            // The stage was approved but the reviewer reported a goal outcome
                            // as not delivered: the task went back to planning, not to verification.
                            let undelivered=recorded.as_ref().and_then(|r|r["goal_coverage"].as_array())
                                .is_some_and(|c|c.iter().any(|g|g["delivered"]==false));
                            if verdict=="APPROVE"&&undelivered { info.insert("goalNotMet".into(),json!(true)); }
                        }
                        if let Some(items)=recorded.as_ref().and_then(|r|r["not_covered"].as_array()) {
                            let covered=items.iter().filter_map(|item|{
                                let mut part=json!({"item":item["item"].as_str()?.to_owned(),"reason":item["reason"].as_str()?.to_owned()});
                                // The dead-end kind the reviewer named (for example `tool_unavailable`), when it named one.
                                if let Some(kind)=item["blocker"].as_str().or(item["blocker"]["kind"].as_str()) {part["blocker"]=json!(kind);}
                                Some(part)
                            }).collect::<Vec<_>>();
                            if !covered.is_empty() { info.insert("notCovered".into(),json!(covered)); }
                        }
                        if let Some(event)=outgoing.or(incoming) {
                            info.insert("rerun".into(),json!({
                                "reason":event["reason"].as_str().unwrap_or("The previous review did not cover the whole change."),
                                "previousWorkerId":event["review"].as_str().unwrap_or(""),
                                "followUpWorkerId":event["rerun"].as_str().unwrap_or(""),
                            }));
                        }
                        if info.is_empty() { Value::Null } else { Value::Object(info) }
                    } else { Value::Null };
                    let route=worker_route(db,&task,&id)?;
                    let live = matches!(process.as_str(), "ready" | "starting");
                    let (elapsed, running_since) = crate::notifier::progress::attempt_elapsed(
                        started, if live {None} else {updated}, live);
                    let tokens = attempt.as_ref().and_then(|a| usage.get(a)).copied()
                        .and_then(crate::notifier::progress::visible_tokens);
                    workers.push(json!({"id":id,"taskId":draft,"executionId":execution,"role":role.trim_start_matches("worker-"),
                        "status":worker_status(&status,&process,&state),
                        "lane":if role.contains("review"){"review"}else{"execution"},"goal":goal,"now":null,"waitsFor":null,
                        "scope":serde_json::from_str::<Value>(&scope)?,"route":route,"attempt":null,"elapsedMs":elapsed,"runningSince":running_since,
                        "context":null,"usage":tokens,"activity":activity,"result":worker_result,"review":review_info,"messages":[]}));
                    // Present only when they apply, so a current worker keeps its recorded shape.
                    let worker=workers.last_mut().expect("pushed above");
                    if workspace_protocol::worker_labels::is_adaptive(&role) {
                        let modules = worker_display_competencies(db, &task, &id, delivery.as_deref())?;
                        worker["competencies"] = json!(modules);
                        worker["roleLabel"] = json!(workspace_protocol::worker_labels::display_label(
                            &role, modules.iter().map(String::as_str)));
                    }
                    if let Some(wait) = attempt.as_ref().and_then(|a| worker_waits.remove(&(id.clone(), a.clone()))) {worker["externalWait"] = wait;}
                    if superseded {worker["superseded"]=json!(true);}
                    if let Some(next)=&page_cursor {worker["activityPartial"]=json!(true);worker["activityCursor"]=json!(next);}
                    if !worker_messages.is_empty() {worker["messages"]=json!(worker_messages);}
                    // Why a worker with no result ended, from recorded facts only. An older
                    // store without the event simply has no reason.
                    if worker["result"].is_null() && (status=="cancelled" || status=="failed") {
                        let stopped:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM runtime_events WHERE task_id=? AND type='WORKER_STOPPED_BY_OWNER' AND json_extract(payload_json,'$.assignment_ref')=?)",(&task,&id),|r|r.get(0))?;
                        let lost:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM runtime_events WHERE task_id=? AND type='ASSIGNMENT_RETRIED' AND json_extract(payload_json,'$.previous_assignment')=? AND json_extract(payload_json,'$.failure_class')='worker_lost')",(&task,&id),|r|r.get(0))?;
                        let coordinator_reason: Option<String> = db.query_row(
                            "SELECT json_extract(payload_json,'$.reason') FROM runtime_events
                             WHERE task_id=? AND type='WORKER_STOPPED_BY_COORDINATOR'
                             AND json_extract(payload_json,'$.assignment_ref')=? ORDER BY id DESC LIMIT 1",
                            (&task, &id), |r| r.get(0),
                        ).optional()?;
                        let ended=if let Some(reason) = coordinator_reason {
                            worker["stopReason"]=json!(reason);
                            if process=="ambiguous" {worker["stopUnconfirmed"]=json!(true);}
                            Some("stopped_by_coordinator")
                        } else if stopped {Some("stopped_by_owner")} else if status=="cancelled" {Some("cancelled_by_coordinator")} else if lost {Some("worker_lost")} else {None};
                        if let Some(ended) = ended {worker["endedReason"]=json!(ended);}
                    }
                    if !refusals.is_null() {
                        worker["resultRefusals"] = refusals;
                    }
                    // A worker the coordinator cancelled whose session is still being stopped.
                    if status=="cancelled" && !matches!(process.as_str(),"terminated"|"ambiguous") {worker["stopping"]=json!(true);}
                    // The plan node this worker ran (its retries share it) and, for a worker of an
                    // earlier plan, the plan revision that replaced it.
                    if let Some(node)=&node {worker["node"]=json!(node);}
                    if revision<current_revision {worker["replacedIn"]=json!(revisions.range(revision+1..).next().copied().unwrap_or(current_revision));}
                    // The dead-end kind of a worker that reported its assignment failed.
                    if status=="failed" {
                        if let Some(kind)=node_result.as_deref().and_then(|raw|serde_json::from_str::<Value>(raw).ok())
                            .and_then(|r|r["blocker"]["kind"].as_str().map(str::to_owned)) {worker["blockerKind"]=json!(kind);}
                    }
                }
            }
            apply_accepted_result_numbers(&mut product, accepted_ordinals);
            let mut value=json!({"product":product,"workers":workers});
            // Over the frame, the oldest rows of the largest worker pages wait for their cursor; only a read
            // that cannot be brought under the frame by that is refused.
            if fit_frame(&mut value)? {partial.insert("size".into(),json!(true));}
            if !partial.is_empty() {value["partial"]=Value::Object(partial);}
            Ok((value,completed))
        })?).await?;
        // Review uses the saved acceptance identity, not its display ordinal.
        let records = completed
            .iter()
            .map(|(draft, execution, _, _)| {
                (execution.clone(), facts["product"]["tasks"][draft].clone())
            })
            .collect();
        // Native check receipts and Git presentation facts use different digest
        // domains. Compare native results with a fresh native observation only.
        if !completed.is_empty()
            || facts["product"]["tasks"]
                .as_object()
                .is_some_and(|tasks| tasks.values().any(|task| task["result"].is_object()))
        {
            let current = match observing.0.take() {
                // A deferring read waits for the folder observation only briefly. A result's
                // own record (summary, version, runtime checks) is shown at once; what
                // depends on the folder (Accept, staleness, the review notes) is pending
                // until the read that follows, never computed from a missing observation.
                Some(mut started) if defer => {
                    match tokio::time::timeout(OBSERVATION_WAIT, &mut started).await {
                        Ok(observed) => observed.ok().and_then(|observed| observed.ok()),
                        Err(_) => {
                            drop(started);
                            pending_reviews(&mut facts, &completed);
                            return Ok(facts);
                        }
                    }
                }
                Some(started) => started.await.ok().and_then(|observed| observed.ok()),
                None => native_effects::observe_digest(self.host.root.clone())
                    .await
                    .ok(),
            };
            // A finished result carries the same review actions and acceptance
            // availability as Python's `result_projection`, never a fixed refusal.
            let reviews = self.reviews(project, records, current.clone(), true).await?;
            let mut observed_by_task = std::collections::BTreeMap::new();
            for ((draft, _, synthesis, ordinal), (mut actions, work, observed)) in
                completed.iter().zip(reviews)
            {
                observed_by_task.insert(draft.as_str(), observed);
                let task = &mut facts["product"]["tasks"][draft];
                if !task["result"].is_object() {
                    task["result"] = json!({"checks":[],"digest":null,"sourceVersion":"0"});
                }
                let result = &mut task["result"];
                identify(result, &actions);
                if let Some(Value::Array(skipped)) = actions
                    .as_object_mut()
                    .and_then(|actions| actions.remove("notRunChecks"))
                {
                    // Keep receipt indices stable for owner reruns. These appended rows
                    // describe checks that did not execute and are not rerun targets.
                    if let Some(checks) = result["checks"].as_array_mut() {
                        for row in skipped {
                            if !checks.contains(&row) {
                                checks.push(row);
                            }
                        }
                    }
                }
                result["kind"] = json!(if work { "work" } else { "answer" });
                result["acceptanceAvailable"] = json!(actions["accept"] == true);
                // A result from an earlier version is read-only and keeps its identity
                // (see `task_facts::earlier_version`); its summary may not exist here.
                let earlier = actions["earlierVersion"] == true;
                result["summary"] = json!(synthesis.as_deref().unwrap_or(if earlier {
                    "This result is from an earlier version of the app. Its summary is not available here."
                } else {
                    "Native result summary unavailable."
                }));
                result["version"] = json!(ordinal);
                if let Some(notes) = actions["reviewWarnings"]
                    .as_array()
                    .filter(|a| !a.is_empty())
                {
                    task["result"]["warnings"] = json!(notes);
                }
                task["reviewActions"] = actions;
                // Check receipts past the bound were not read: Accept is never computed from a partial set.
                if task["result"]["checksPartial"] == true {
                    task["result"]["acceptanceAvailable"] = json!(false);
                    task["reviewActions"]["accept"] = json!(false);
                    task["reviewActions"]["reason"] = json!(RECEIPTS_PARTIAL_REASON);
                    task["reviewActions"]["unblockAction"] = json!("request_changes");
                }
            }
            if let Some(tasks) = facts["product"]["tasks"].as_object_mut() {
                for (draft, task) in tasks.iter_mut().filter(|(_, task)| task["result"].is_object()) {
                    // A result with no recorded workspace digest (an answer, or work not yet
                    // verified) carries an identity placeholder. It is not a claim about the
                    // files, so it is never labelled stale; a verified digest that no longer
                    // matches the folder stays stale.
                    let placeholder = task["reviewActions"]["workspaceChanged"] != true
                        && task["result"]["digest"]
                            .as_str()
                            .is_some_and(|d| d.starts_with("result:"));
                    // A project-folder sprint task whose own recorded writes still hold
                    // what it wrote: later tasks' writes do not make its result stale.
                    let own_writes = task["reviewActions"]["ownWritesOnly"] == true;
                    // The app's own commit of exactly this result moves HEAD, which the
                    // folder's digest covers; the committed result itself is unchanged.
                    let committed = task["work"] == "merged"
                        && task["integration"]["method"] == "commit"
                        && task["integration"]["digest"].is_string()
                        && task["integration"]["digest"] == task["result"]["digest"];
                    let ordinary_commit = task["reviewActions"]["acceptedCommitCurrent"] == true;
                    if let Some(actions) = task["reviewActions"].as_object_mut() {
                        actions.remove("ownWritesOnly");
                        actions.remove("acceptedCommitCurrent");
                    }
                    task["workspaceDigest"] =
                        if placeholder || own_writes || committed || ordinary_commit {
                            task["result"]["digest"].clone()
                        } else if let Some(observed) = observed_by_task.get(draft.as_str()) {
                            json!(observed)
                        } else if task["checkout"]["kind"] == "worktree" {
                            Value::Null
                        } else {
                            json!(current)
                        };
                }
            }
        }
        Ok(facts)
    }
}
type WorkerCommandRow = (i64, String, Value, Option<String>, Option<i64>, bool, Option<String>);

fn worker_command_rows(db: &rusqlite::Connection, task: &str) -> CoreResult<Vec<WorkerCommandRow>> {
    let mut q = db.prepare(&format!(
        "WITH broker AS MATERIALIZED (
            SELECT actor, json_extract(result_json,'$.tool_call_ref') AS ref
            FROM runtime_requests WHERE task_id=?1 AND operation IN ('command_run','outside_command')
                AND json_type(result_json,'$.tool_call_ref')='text'
            GROUP BY actor,ref HAVING count(*)=1
         ), starts AS MATERIALIZED (
            SELECT json_extract(payload_json,'$.ref') AS ref FROM runtime_events
            WHERE task_id=?1 AND type='NATIVE_COMMAND_STARTED'
            GROUP BY ref HAVING count(*)=1
         )
         SELECT e.id,e.type,e.payload_json,c.assignment_id,{},c.channel_id IS NOT NULL,
                CASE WHEN s.ref IS NOT NULL THEN c.attempt_id END
         FROM runtime_events e
         LEFT JOIN trusted_channels c ON e.type='NATIVE_COMMAND_STARTED'
             AND c.task_id=e.task_id AND c.channel_id=json_extract(e.payload_json,'$.channel_id')
         LEFT JOIN broker b ON b.actor=c.channel_id AND b.ref=json_extract(e.payload_json,'$.ref')
         LEFT JOIN starts s ON s.ref=b.ref
         WHERE e.task_id=?1 AND e.type IN ('NATIVE_COMMAND_STARTED','NATIVE_COMMAND_FINISHED')
         ORDER BY e.id", ms("e.created_at")
    ))?;
    let rows = q.query_map([task], |r| Ok((r.get(0)?,r.get(1)?,r.get::<_,String>(2)?,
        r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?)))?;
    rows.map(|r| {
        let (event, kind, raw, assignment, stamp, on_channel, attempt) = r?;
        Ok((event, kind, serde_json::from_str(&raw)?, assignment, stamp, on_channel, attempt))
    }).collect()
}

#[cfg(test)]
pub(crate) fn worker_commands(
    db: &rusqlite::Connection, task: &str, worker: &str,
) -> CoreResult<Vec<Value>> {
    Ok(present_worker_commands(&worker_command_rows(db, task)?, Some(worker)))
}

fn present_worker_commands(
    rows: &[WorkerCommandRow], worker: Option<&str>,
) -> Vec<Value> {
    let mut result = Vec::new();
    let mut started = std::collections::HashMap::new();
    for (event, kind, v, assignment, stamp, on_channel, attempt) in rows {
        let running = kind == "NATIVE_COMMAND_STARTED";
        let reference = if running { &v["ref"] } else { &v["receipt"]["tool_call_ref"] };
        let key = reference.as_str().unwrap_or_default();
        if running {
            started.insert(key, (assignment.as_deref(), *on_channel, stamp, attempt.as_deref(), v["verificationRun"].as_str(), v["verificationIndex"].as_u64(), v["revision"].as_i64()));
        }
        let (owner, on_channel, started_at, attempt, run, index, revision) = started.get(key).copied()
            .unwrap_or((None, false, stamp, None, None, None, None));
        // Coordinator calls are not worker activity. Unowned host verification
        // retains its existing worker and never gets a broker-output reference.
        let own = worker.is_some() && owner == worker;
        // A worker shows only its own attempts' commands; `None` lists the runtime's unowned verification commands.
        if !own && (worker.is_some() || on_channel || owner.is_some()) {
            continue;
        }
        if !running {
            result.retain(|a: &Value| a["toolCallRef"] != *reference);
        }
        let argv = if running { &v["argv"] } else { &v["receipt"]["argv"] };
        let text: String = if own {
            argv.as_array().filter(|a| !a.is_empty() && a.iter().all(Value::is_string))
                .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>()
                    .join(" ").chars().take(2000).collect::<String>())
                .map(|t| crate::machine::redact_display_text(&t))
                .unwrap_or_else(|| "Command".into())
        } else {
            {
            let argv = if running { &v["argv"] } else { &v["receipt"]["argv"] };
            argv.as_array().filter(|a| !a.is_empty() && a.iter().all(Value::is_string))
                .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ").chars().take(2000).collect::<String>())
                .map(|t| crate::machine::redact_display_text(&t))
                .unwrap_or_else(|| "Host verification".into())
        }
        };
        let observation = &v["receipt"]["observation"];
        let state = if running {"running"} else if observation["complete"] == true && observation["exit_code"] == 0 {
            "passed"
        } else if observation["failure"] == "owner_stopped" {"stopped"} else {"failed"};
        let mut item = json!({"sequence":event,"kind":"command","text":text,"at":started_at.or(*stamp),
            "toolCallRef":reference,"command":{"state":state,"exit":observation["exit_code"],
                "took":null,"tail":"","reason":observation["failure"]}});
        if let Some(run) = run {
            item["verificationRun"] = json!(run);
            item["verificationIndex"] = json!(index);
            item["verificationRevision"] = json!(revision);
        }
        if let (true, Some(attempt)) = (own, attempt) {
            item["commandOutputRef"] = json!({"attemptId":attempt,"toolCallRef":reference});
        }
        result.push(item);
    }
    result
}

#[cfg(test)]
mod tests {
    #[test]
    fn projects_latest_external_job_snapshot_per_assignment_attempt() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE runtime_events(id INTEGER PRIMARY KEY, task_id TEXT, type TEXT, payload_json TEXT)").unwrap();
        for (task, kind, attempt, status) in [("t", "external_job", "old", "open"), ("t", "external_job", "a", "open"),
            ("t", "external_job", "a", "ready"), ("t", "command", "a", "open"), ("other", "external_job", "a", "open")] {
            let payload = serde_json::json!({"kind":kind,"status":status,"assignment_ref":"w","attempt_id":attempt,
                "job":{"run_id":"ci-42","path":"/private"},"last_observation":{"state":"running","observed_at_ms":123},
                "external_job_outcome":if status=="ready" {serde_json::json!({"state":"success"})} else {serde_json::Value::Null},
                "next_probe_ms":456,"deadline_ms":789});
            db.execute("INSERT INTO runtime_events(task_id,type,payload_json) VALUES(?,'WORKER_WAIT_CHANGED',?)", (task,payload.to_string())).unwrap();
        }
        let rows = super::external_job_displays(&db,"t").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[&("w".into(),"old".into())]["nextCheck"],456);
        assert_eq!(rows[&("w".into(),"a".into())],serde_json::json!({"runId":"ci-42","open":false,"state":"success","observedAt":123,"nextCheck":null,"deadline":789}));
    }

    use super::*;

    #[test]
    fn verification_command_run_identity_survives_completion_and_legacy() {
        let row = |id, kind: &str, payload| (id, kind.to_owned(), payload, None, Some(id), false, None);
        let rows = vec![
            row(1, "NATIVE_COMMAND_STARTED", json!({"ref":"a","argv":["one"],"verificationRun":"run-a","verificationIndex":0,"revision":7})),
            row(2, "NATIVE_COMMAND_FINISHED", json!({"receipt":{"tool_call_ref":"a","argv":["one"],"observation":{"complete":true,"exit_code":0}}})),
            row(3, "NATIVE_COMMAND_STARTED", json!({"ref":"b","argv":["two"],"verificationRun":"run-b"})),
            row(4, "NATIVE_COMMAND_STARTED", json!({"ref":"c","argv":["old"]})),
        ];
        let result = present_worker_commands(&rows, None);
        assert_eq!(result.len(), 3);
        assert_eq!(result[0]["verificationRun"], "run-a");
        assert_eq!(result[0]["verificationIndex"], 0);
        assert_eq!(result[0]["verificationRevision"], 7);
        assert_eq!(result[0]["command"]["state"], "passed");
        assert_eq!(result[1]["verificationRun"], "run-b");
        assert_eq!(result[1]["command"]["state"], "running");
        assert!(result[2].get("verificationRun").is_none());
    }

    #[test]
    fn worker_labels_use_recorded_plan_and_exact_delivery() {
        let plan = json!({"tasks":[
            {"id":"ui","role":"worker-general","objective":"Build the UI","competencies":["ux","frontend"]},
            {"id":"scan","role":"explorer","objective":"Inspect","competencies":["security"]},
            {"id":"base","role":"worker-general","objective":"Implement","competencies":[]}
        ]});
        let preview = worker_plan(&plan, 4, &std::collections::HashMap::from([("ui", "assigned-ui")]));
        assert_eq!(preview["revision"], 4);
        assert_eq!(preview["nodes"][0]["workerId"], "assigned-ui");
        assert_eq!(preview["nodes"][0]["who"], "general");
        assert_eq!(preview["nodes"][0]["roleLabel"], "Frontend / UX developer");
        assert_eq!(preview["nodes"][1]["roleLabel"], "Security investigator");
        assert!(preview["nodes"][1]["workerId"].is_null());
        assert_eq!(preview["nodes"][2]["roleLabel"], "Developer");
        assert!(worker_plan(&Value::Null, 0, &std::collections::HashMap::new()).is_null());

        // No current plan tables are needed to label an already delivered historical attempt.
        let db = rusqlite::Connection::open_in_memory().unwrap();
        assert_eq!(
            worker_display_competencies(&db, "task", "exact", Some(r#"{"competency_modules":[{"id":"mobile"}]}"#)).unwrap(),
            ["mobile"],
        );
        assert!(worker_display_competencies(&db, "task", "exact", Some(r#"{"competency_modules":[]}"#)).unwrap().is_empty());
    }

    #[test]
    fn worker_refusal_summary_includes_latest_after_display_cap() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE runtime_events(id INTEGER PRIMARY KEY,task_id TEXT,type TEXT,payload_json TEXT);").unwrap();
        let insert = |task: &str, attempt: &str, code: &str, missing: Value| {
            db.execute("INSERT INTO runtime_events(task_id,type,payload_json) VALUES (?,'WORKER_RESULT_REFUSED',?)",
                (task,json!({"attempt":attempt,"code":code,"missing":missing}).to_string())).unwrap();
        };
        assert!(worker_refusal_summary(&db,"task","attempt").unwrap().is_null());
        insert("task","attempt","command_not_settled",json!(["old item"]));
        insert("task","attempt","open_failed_check",json!(["short history latest"]));
        assert_eq!(worker_refusal_summary(&db,"task","attempt").unwrap(), json!({
            "count":2,"code":"open_failed_check",
            "codes":["command_not_settled","open_failed_check"],"missing":["short history latest"]
        }));
        for _ in 0..99 {
            insert("task","attempt","command_not_settled",json!(["old item"]));
        }
        insert("task","attempt","open_failed_check",json!(["latest item"]));
        insert("task","other","ignored",json!([]));
        insert("other","attempt","ignored",json!([]));
        assert_eq!(worker_refusal_summary(&db,"task","attempt").unwrap(), json!({
            "count":102,"code":"open_failed_check",
            "codes":["command_not_settled","open_failed_check"],"missing":["latest item"]
        }));
    }

    /// A worker's page holds that worker's own narration, from the history the Conversation no longer shows it in: only
    /// messages whose identity carries its attempt (older builds' rows too), chunks of one message joined, in order with its steps.
    #[test]
    fn a_workers_page_carries_only_its_own_narration() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE host_transcript(session_id TEXT, seq INTEGER, kind TEXT, text TEXT, message_id TEXT, created_at TEXT);").unwrap();
        for (seq, kind, text, id) in [
            (0, "agent_message", "Coordinator says hi.", Some("xa_c:m1")),
            (1, "agent_message", "Running the focused ", Some("xa_w:m2")),
            (2, "agent_message", "test suites.", Some("xa_w:m2")),
            (3, "agent_message", "Other worker.", Some("xa_x:m3")),
            (4, "agent_message", "Then the typecheck.", Some("xa_w:m4")),
            (5, "agent_message", "No identity.", None),
            (6, "user_message", "Owner.", None),
            (7, "agent_message", "Lookalike attempt.", Some("xa_wx:m5")),
        ] {
            db.execute("INSERT INTO host_transcript VALUES ('s',?,?,?,?,'2026-11-15T10:00:00.000000+00:00')", rusqlite::params![seq, kind, text, id]).unwrap();
        }
        let mut budget = 10_000;
        let (notes, partial) = narration(&db, "s", "xa_w", &mut budget, None).unwrap();
        assert!(!partial);
        let texts: Vec<_> = notes.iter().map(|n| n["text"].as_str().unwrap()).collect();
        assert_eq!(
            texts,
            ["Running the focused test suites.", "Then the typecheck."]
        );
        assert!(notes
            .iter()
            .all(|n| n["kind"] == "note" && n["sequence"].as_i64().unwrap() > STEP_SEQUENCE));
        assert!(notes[0]["sequence"].as_i64() < notes[1]["sequence"].as_i64());
        // A small shared budget keeps the newest message and says the page is partial.
        let mut budget = 25;
        let (notes, partial) = narration(&db, "s", "xa_w", &mut budget, None).unwrap();
        assert!(partial);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0]["text"], "Then the typecheck.");
    }
    /// A reply over the frame loses its oldest rows to a cursor, never to a refusal; the cursor reads them back.
    /// The frame fit accounts for each cut by sizes instead of serializing the reply again after it, and
    /// still cuts exactly what serializing after every cut would: the same rows, cursors and messages.
    /// A board read with hundreds of worker pages took most of a minute in that loop.
    #[test]
    fn the_frame_fit_cuts_what_reserializing_after_every_cut_would() {
        fn reference(value: &mut Value) -> bool {
            let limit = workspace_protocol::FRAME_BYTES - 2048;
            let key = |a: &Value| (a["at"].as_i64().unwrap_or(0), a["sequence"].as_i64().unwrap_or(0));
            let mut trimmed = false;
            while serde_json::to_vec(&*value).unwrap().len() > limit {
                trimmed = true;
                let largest = value["workers"].as_array().into_iter().flatten().enumerate()
                    .map(|(n, w)| (n, w["activity"].as_array().map_or(0, |a| a.iter().map(|i| i.to_string().len()).sum::<usize>())))
                    .filter(|(n, size)| *size > 0 && value["workers"][*n]["activity"].as_array().is_some_and(|a| !a.is_empty()))
                    .max_by_key(|(_, size)| *size);
                if let Some((n, _)) = largest {
                    let worker = &mut value["workers"][n];
                    let items = worker["activity"].as_array_mut().unwrap();
                    let drop = items.len().div_ceil(2);
                    let dropped: Vec<Value> = items.drain(..drop).collect();
                    let boundary = match items.first() {
                        Some(first) => key(first),
                        None => { let last = key(dropped.last().unwrap()); (last.0, last.1 + 1) }
                    };
                    worker["activityPartial"] = json!(true);
                    let messages = worker["activityCursor"].as_str().and_then(parse_cursor).map(|c| c.1).filter(|m| *m != (0, 0));
                    worker["activityCursor"] = json!(cursor_text(Some(boundary), messages));
                    continue;
                }
                let m = value["product"]["messages"].as_array_mut().unwrap();
                assert!(!m.is_empty());
                let n = m.len().div_ceil(2);
                m.drain(..n);
            }
            trimmed
        }
        // Many workers of uneven sizes, some already paged, with a long queue of messages.
        let workers: Vec<Value> = (0..60)
            .map(|w| {
                let items: Vec<Value> = (0..(w % 37 + 3))
                    .map(|i| json!({"sequence":i,"at":1000+i,"kind":"tool","text":"y".repeat(1 + (w * 7919 + i * 104729) % 900)}))
                    .collect();
                let mut worker = json!({"id":format!("w{w}"),"activity":items});
                if w % 5 == 0 {
                    worker["activityPartial"] = json!(true);
                    worker["activityCursor"] = json!(cursor_text(Some((1, 2)), Some((3, 4))));
                }
                worker
            })
            .collect();
        let messages: Vec<Value> = (0..400).map(|i| json!({"id":i,"text":"m".repeat(3000)})).collect();
        for scale in [1usize, 20] {
            let mut value = json!({"product":{"messages":messages},"workers":workers});
            for w in value["workers"].as_array_mut().unwrap() {
                for item in w["activity"].as_array_mut().unwrap() {
                    item["text"] = json!(item["text"].as_str().unwrap().repeat(scale));
                }
            }
            let mut expected = value.clone();
            let cut = reference(&mut expected);
            assert_eq!(fit_frame(&mut value).unwrap(), cut);
            assert_eq!(value, expected, "scale {scale}");
            assert!(serde_json::to_vec(&value).unwrap().len() <= workspace_protocol::FRAME_BYTES - 2048);
        }
        // Over the frame with no activity left to page, the oldest queued messages go, as before.
        let mut value = json!({"product":{"messages":(0..4000).map(|i| json!({"id":i,"text":"m".repeat(3000)})).collect::<Vec<_>>()},"workers":[]});
        let mut expected = value.clone();
        assert!(reference(&mut expected));
        assert!(fit_frame(&mut value).unwrap());
        assert_eq!(value, expected);
    }
    #[test]
    fn an_oversized_reply_trims_the_oldest_activity_and_names_its_cursor() {
        let big = "x".repeat(200_000);
        let items: Vec<Value> = (0..60)
            .map(|i| json!({"sequence":i,"at":1000+i,"kind":"note","text":big}))
            .collect();
        let mut value = json!({"product":{"messages":[]},"workers":[{"id":"w","activity":items}]});
        assert!(serde_json::to_vec(&value).unwrap().len() > workspace_protocol::FRAME_BYTES);
        assert!(fit_frame(&mut value).unwrap());
        let kept = value["workers"][0]["activity"].as_array().unwrap();
        assert!(!kept.is_empty() && kept.len() < 60);
        assert_eq!(kept.last().unwrap()["sequence"], 59, "the newest rows stay");
        assert_eq!(value["workers"][0]["activityPartial"], true);
        let ((at, sequence), _) =
            parse_cursor(value["workers"][0]["activityCursor"].as_str().unwrap()).unwrap();
        assert_eq!(
            (at, sequence),
            (
                kept[0]["at"].as_i64().unwrap(),
                kept[0]["sequence"].as_i64().unwrap()
            )
        );
        assert!(
            serde_json::to_vec(&value).unwrap().len() <= workspace_protocol::FRAME_BYTES - 2048
        );
        assert!(parse_cursor("na1.1.x").is_none() && parse_cursor("nh2.1.2").is_none());
    }
    #[test]
    fn check_snapshot_excludes_old_revisions_and_never_relabels_stale_passes() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE runtime_tasks(task_id TEXT,revision INTEGER);
            INSERT INTO runtime_tasks VALUES ('t',2);
            CREATE TABLE runtime_events(id INTEGER PRIMARY KEY,task_id TEXT,type TEXT,payload_json TEXT);").unwrap();
        for (id, revision, argv, digest) in [
            (1, 1, "old", "old"),
            (2, 2, "first", "first"),
            (3, 2, "second", "second"),
        ] {
            let event = json!({"receipt":{"revision":revision,"argv":[argv],"revision_digest":digest,
                "tool_call_ref":format!("c-{id}"),"observation":{"complete":true,"exit_code":0}}});
            db.execute(
                "INSERT INTO runtime_events VALUES (?,'t','NATIVE_COMMAND_FINISHED',?)",
                (id, event.to_string()),
            )
            .unwrap();
        }
        let snapshot = checks(&db, "t").unwrap();
        assert_eq!(snapshot["checks"].as_array().unwrap().len(), 2);
        assert_eq!(snapshot["checks"][0]["name"], "first");
        assert_eq!(snapshot["checks"][0]["outcome"], "unverified");
        assert_eq!(snapshot["checks"][1]["outcome"], "passed");
        assert_eq!(snapshot["digest"], "second");
        assert_eq!(snapshot["sourceVersion"], "3");
    }
    /// Live run: right after Request changes the task kept its plan revision until
    /// its next baseline, so the accepted result's host check came back as a
    /// phantom "Result v2". Receipts before the latest reopen are not presented.
    #[test]
    fn a_reopened_task_presents_no_checks_of_its_superseded_result() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE runtime_tasks(task_id TEXT,revision INTEGER);
            INSERT INTO runtime_tasks VALUES ('t',1);
            CREATE TABLE runtime_events(id INTEGER PRIMARY KEY,task_id TEXT,type TEXT,payload_json TEXT);").unwrap();
        let receipt = |id: i64, argv: &str| {
            let event = json!({"receipt":{"revision":1,"argv":[argv],"revision_digest":"d",
                "tool_call_ref":format!("c-{id}"),"observation":{"complete":true,"exit_code":0}}});
            db.execute(
                "INSERT INTO runtime_events VALUES (?,'t','NATIVE_COMMAND_FINISHED',?)",
                (id, event.to_string()),
            )
            .unwrap();
        };
        receipt(394, "node");
        assert_eq!(
            checks(&db, "t").unwrap()["checks"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        db.execute("INSERT INTO runtime_events VALUES (408,'t','TASK_REOPENED','{\"previous\":\"COMPLETED\",\"revision\":1}')", []).unwrap();
        // Another task's reopen fences nothing here.
        db.execute(
            "INSERT INTO runtime_events VALUES (409,'other','TASK_REOPENED','{}')",
            [],
        )
        .unwrap();
        let reopened = checks(&db, "t").unwrap();
        assert_eq!(reopened["checks"], json!([]), "{reopened}");
        assert_eq!(reopened["digest"], Value::Null);
        // The next result's own receipt is presented again.
        receipt(478, "node-again");
        let next = checks(&db, "t").unwrap();
        assert_eq!(next["checks"].as_array().unwrap().len(), 1);
        assert_eq!(next["checks"][0]["name"], "node-again");
        assert_eq!(next["sourceVersion"], "478");
    }
    /// The recorded diff of a Cortex write, as `native_project` formats it.
    fn recorded(path: &str, old: &str, new: &str) -> String {
        format!(
            "--- {path}\n+++ {path}\n@@ -1,{} +1,{} @@\n{}{}",
            old.lines().count(),
            new.lines().count(),
            old.lines().map(|l| format!("-{l}\n")).collect::<String>(),
            new.lines().map(|l| format!("+{l}\n")).collect::<String>()
        )
    }
    #[test]
    fn an_edit_shows_its_changed_lines_with_a_little_context() {
        // A new file is all additions.
        assert_eq!(
            edit_hunk(&recorded("ARCHITECTURE.md", "", "# Architecture\n\n- a\n")),
            ["@@ -0,0 +1,3 @@", "+# Architecture", "+", "+- a"]
        );
        // One replaced line in the middle keeps three lines on each side.
        let old = (1..=10).map(|n| format!("line {n}\n")).collect::<String>();
        let new = old.replace("line 5\n", "line five\n-dash\n");
        assert_eq!(
            edit_hunk(&recorded("a.txt", &old, &new)),
            [
                "@@ -2,7 +2,8 @@",
                " line 2",
                " line 3",
                " line 4",
                "-line 5",
                "+line five",
                "+-dash",
                " line 6",
                " line 7",
                " line 8"
            ]
        );
        // Appended at the end, near the start of the file.
        assert_eq!(
            edit_hunk(&recorded("b.txt", "one\n", "one\ntwo\n")),
            ["@@ -1,1 +1,2 @@", " one", "+two"]
        );
        // No change, another shape, or nothing recorded: no lines, never an empty hunk.
        assert!(edit_hunk(&recorded("c.txt", "same\n", "same\n")).is_empty());
        assert!(edit_hunk("--- a\n+++ a\n@@ -1,1 +1,1 @@\n+new\n-old\n").is_empty());
        assert!(edit_hunk("").is_empty());
        // Bounded and redacted.
        let long = edit_hunk(&recorded(
            "d.txt",
            "",
            &(0..500).map(|n| format!("{n}\n")).collect::<String>(),
        ));
        assert_eq!(long.len(), 202);
        assert_eq!(long[201], "… 300 more lines in Changes");
        let secret = edit_hunk(&recorded(
            "e.env",
            "",
            "OPENAI_API_KEY=sk-proj-abcdefghijklmnopqrstuvwxyz0123456789\n",
        ));
        assert!(
            !secret
                .concat()
                .contains("abcdefghijklmnopqrstuvwxyz0123456789"),
            "{secret:?}"
        );
    }
    #[test]
    fn result_number_counts_completions_across_empty_reworks() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE runtime_events(id INTEGER PRIMARY KEY,task_id TEXT,type TEXT,payload_json TEXT);").unwrap();
        let cancelled = json!({"previous":"EXECUTING","state":"CANCELLED"});
        let reworked = json!({"previous":"CANCELLED","origin":"owner_rework"});
        let completed = json!({"previous":"RECONCILING","state":"COMPLETED"});
        for (id, task, kind, payload) in [
            (2, "t", "TASK_STATE_CHANGED", cancelled.clone()),
            (4, "t", "TASK_REOPENED", reworked.clone()),
            (7, "t", "SYNTHESIS_RUNTIME_COMPOSED", json!({})),
            (8, "t", "TASK_STATE_CHANGED", completed.clone()),
            (9, "t", "NATIVE_TURN_SETTLED", json!({})),
            (12, "t", "TASK_REOPENED", json!({"previous":"COMPLETED"})),
            (16, "t", "SYNTHESIS_SUBMITTED", json!({})),
            (17, "t", "TASK_STATE_CHANGED", cancelled),
            (19, "t", "TASK_REOPENED", reworked),
            (20, "other", "TASK_STATE_CHANGED", completed.clone()),
            (25, "t", "SYNTHESIS_SUBMITTED", json!({})),
            (26, "t", "TASK_STATE_CHANGED", completed),
        ] {
            db.execute(
                "INSERT INTO runtime_events VALUES (?,?,?,?)",
                (id, task, kind, payload.to_string()),
            )
            .unwrap();
        }
        // Cancel/rework before the first result doesn't reserve v1. An unpublished
        // synthesis doesn't count, even when it was retained before cancellation.
        assert_eq!(completed_result_count(&db, "t", Some(7)).unwrap(), 0);
        assert_eq!(completed_result_count(&db, "t", Some(8)).unwrap(), 1);
        assert_eq!(completed_result_count(&db, "t", Some(9)).unwrap(), 1);
        assert_eq!(completed_result_count(&db, "t", Some(25)).unwrap(), 1);
        assert_eq!(completed_result_count(&db, "t", None).unwrap(), 2);
    }
    #[test]
    fn running_worker_is_never_failed_while_its_channel_starts() {
        assert_eq!(worker_status("running", "starting", "RUNNING"), "working");
        assert_eq!(worker_status("running", "ready", "RUNNING"), "working");
        assert_eq!(
            worker_status("completed", "terminated", "RUNNING"),
            "completed"
        );
        assert_eq!(
            worker_status("cancelled", "terminated", "PAUSED"),
            "cancelled"
        );
        // An unsettled node keeps a non-terminal label until its outcome is recorded.
        assert_eq!(worker_status("running", "terminated", "RUNNING"), "unknown");
        assert_eq!(worker_status("running", "ambiguous", "EXECUTING"), "unknown");
        assert_eq!(worker_status("failed", "terminated", "RUNNING"), "failed");
        assert_eq!(
            worker_status("running", "terminated", "WAITING_USER"),
            "paused"
        );
        // One label for a failed worker, whether or not the task waits for the owner.
        assert_eq!(worker_status("failed", "terminated", "WAITING_USER"), "failed");
    }
}
impl NativeHost {
    pub(super) async fn owner_verify(
        &self,
        task: &str,
        owner: &ownership::OwnerEpoch,
        argv: &[String],
    ) -> CoreResult<Value> {
        self.owner_verify_mode(task, owner, argv, crate::native_cargo::Mode::Ordinary, None, None).await
    }
    pub(super) async fn owner_verify_mode(
        &self,
        task: &str,
        owner: &ownership::OwnerEpoch,
        argv: &[String],
        mode: crate::native_cargo::Mode,
        expected_revision: Option<i64>,
        run: Option<(&str, usize)>,
    ) -> CoreResult<Value> {
        let run = run.map(|(id, index)| (id.to_owned(), index));
        let shared = crate::native_shared_verification::selection(argv)?;
        let checkout = self.execution_checkout(task, owner).await?;
        let root = checkout.path().to_owned();
        let reference = format!("native-command:{}", native_effects::identity()?);
        let (cancel, receiver) = watch::channel(false);
        let (done, finished) = watch::channel(false);
        let t = task.to_owned();
        let o = owner.clone();
        let a = argv.to_vec();
        let reference_copy = reference.clone();
        self.commands.lock().await.insert(
            reference.clone(),
            RunningCommand {
                task: task.into(),
                channel: String::new(), // Runtime-owned verification has no model channel.
                cancel: cancel.clone(),
                done: finished,
            },
        );
        let prepared = async {
            let (initial_task, initial_owner) = (t.clone(), o.clone());
            let initial = recv(self.executor.write(move |db| {
                ownership::check_tx(db, &initial_task, &initial_owner)?;
                domain::task_tx(db, &initial_task)
            })?).await?;
            let permit = crate::native_resources::admit(
                &self.executor, task, None, owner.epoch,
                if shared.is_some() { crate::native_resources::Work::Light }
                else { crate::native_resources::Work::command(argv) },
                || async {
                    if *cancel.borrow() {
                        return Err(CoreError::Refused("owner_stopped"));
                    }
                    let (task, owner) = (task.to_owned(), owner.clone());
                    recv(self.executor.write(move |db| {
                        ownership::check_tx(db, &task, &owner)?;
                        if domain::task_tx(db, &task)? != initial
                            || expected_revision.is_some_and(|expected|
                                initial != (cortex_core::TaskState::Verifying, expected))
                        {
                            return Err(CoreError::Refused("verification_intent_missing"));
                        }
                        Ok(())
                    })?).await
                },
            ).await?;
            let revision = recv(self.executor.write(move |db| {
                ownership::check_tx(db, &t, &o)?;
                let (state, revision) = domain::task_tx(db, &t)?;
                if (state, revision) != initial {
                    return Err(CoreError::Refused("verification_intent_missing"));
                }
                lifecycle::event_tx(
                    db,
                    &t,
                    "NATIVE_COMMAND_STARTED",
                    json!({"ref":reference_copy,"argv":a,"revision":revision,"verificationRun":run.as_ref().map(|r| &r.0),"verificationIndex":run.as_ref().map(|r| r.1)}),
                )?;
                Ok(revision)
            })?).await?;
            Ok::<_, CoreError>((revision, permit))
        }
        .await;
        let (revision, _permit) = match prepared {
            Ok(admitted) => admitted,
            Err(error) => {
                done.send_replace(true);
                self.commands.lock().await.remove(&reference);
                return Err(error);
            }
        };
        let result = if let Some(spec) = shared {
            let pending = crate::native_shared_verification::verify(root.clone(), spec, receiver);
            tokio::pin!(pending);
            loop {
                tokio::select! {
                    result = &mut pending => break result,
                    _ = tokio::time::sleep(std::time::Duration::from_millis(250)) => {
                        let (task, owner) = (task.to_owned(), owner.clone());
                        let current = self.executor.write(move |db| {
                            ownership::check_tx(db, &task, &owner)?;
                            if domain::task_tx(db, &task)? != (cortex_core::TaskState::Verifying, revision) {
                                return Err(CoreError::Refused("verification_intent_missing"));
                            }
                            Ok(())
                        });
                        let current = match current { Ok(wait) => recv(wait).await, Err(error) => Err(error) };
                        if let Err(error) = current { break Err(error); }
                    }
                }
            }
        } else if let Some(selection) = crate::native_cargo::selection(argv)
            .filter(|_| mode != crate::native_cargo::Mode::Ordinary)
        {
            native_effects::verify_cargo(
                root.clone(), checkout.worktree.as_ref().map(|_| self.root.clone()),
                argv, &selection, mode, receiver,
            ).await
        } else if checkout.worktree.is_some() {
            native_effects::verify_worktree(root.clone(), self.root.clone(), argv, receiver).await
        } else {
            native_effects::verify_cancelled(root.clone(), argv, receiver).await
        };
        let mut receipt = match result {
            Ok(r) => r,
            Err(e) => {
                json!({"argv":argv,"observation":{"complete":false,"exit_code":null,"failure":e.code()}})
            }
        };
        receipt["tool_call_ref"] = json!(reference);
        receipt["owner_epoch"] = json!(owner.epoch);
        receipt["revision"] = json!(revision);
        if let Some(worktree) = &checkout.worktree {
            receipt["checkout"] = cortex_core::workspace::worktrees::receipt_binding(worktree, &self.root, owner.epoch);
            receipt["task"] = json!(task);
            receipt["cwd"] = json!(root);
            if receipt["observation"]["output_truncated"] == true {
                receipt["observation"]["complete"] = json!(false);
                receipt["observation"]["failure"] = json!("output_truncated");
            }
        }
        let fresh = match self.execution_checkout(task, owner).await {
            Ok(current) if current.path() == root => native_effects::observe(root).await,
            Ok(_) => Err(CoreError::Refused("worktree_binding_invalid")),
            Err(e) => Err(e),
        };
        match fresh {
            Ok(fresh) => {
                if !fresh.incomplete && !fresh.metadata_only && !fresh.cap_reached && receipt["cargo_artifact"].is_object() {
                    receipt["cargo_artifact"]["source_digest"] = json!(fresh.project_digest);
                }
                receipt["revision_digest"] = json!(fresh.project_digest.unwrap_or_default())
            }
            Err(error) => {
                receipt["revision_digest"] = json!("");
                receipt["observation"]["complete"] = json!(false);
                receipt["observation"]["failure"] = json!(error.code());
            }
        }
        if *cancel.borrow() {
            receipt["observation"]["complete"] = json!(false);
            receipt["observation"]["failure"] = json!("owner_stopped");
        }
        // The verifier sandbox mounts deliverable files read-only.
        crate::native_change_set::add(
            &mut receipt["observation"],
            &crate::native_change_set::unchanged("read_only"),
        );
        let t = task.to_owned();
        let raw = receipt.clone();
        let recorded = recv(self.executor.write(move |db| {
            lifecycle::event_tx(db, &t, "NATIVE_COMMAND_FINISHED", json!({"receipt":raw}))?;
            Ok(())
        })?)
        .await;
        done.send_replace(true);
        self.commands.lock().await.remove(&reference);
        recorded?;
        Ok(receipt)
    }
}
