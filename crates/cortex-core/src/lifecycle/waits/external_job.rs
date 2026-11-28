//! Durable observation of an existing external job by a trusted host reader.
use super::{domain, event_tx, field, projection_tx, request_tx, valid_tx};
use crate::{error::refuse, CoreError, CoreResult, TaskState};
use rusqlite::{Connection, OptionalExtension, Transaction};
use serde_json::{json, Value};

const PROBE_INTERVAL_MS: i64 = 2_000;
const MAX_TIMEOUT_SECONDS: u64 = 3_600;

fn bounded_id(value: &str) -> bool {
    !value.trim().is_empty() && value.chars().count() <= 128 && !value.chars().any(char::is_control)
}

fn relative_status_path(path: &str) -> bool {
    path.chars().count() <= 4096
        && !path.chars().any(char::is_control)
        && (path.ends_with(".json") || path.ends_with(".jsonl"))
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

fn record_tx(db: &Transaction<'_>, wait: &mut Value) -> CoreResult<()> {
    let task = field(wait, "task_id")?.to_owned();
    wait.as_object_mut()
        .ok_or(CoreError::Refused("invalid_worker_wait"))?
        .remove("event_id");
    let event_id = event_tx(db, &task, "WORKER_WAIT_CHANGED", wait.clone())?;
    wait["event_id"] = json!(event_id);
    Ok(())
}

fn exact_tx(
    db: &Transaction<'_>,
    task: &str,
    assignment: &str,
    wait_id: &str,
) -> CoreResult<Option<Value>> {
    let saved: Option<(i64, String)> = db.query_row(
        "SELECT id,payload_json FROM runtime_events WHERE task_id=? AND type='WORKER_WAIT_CHANGED'
         AND json_extract(payload_json,'$.wait_id')=? ORDER BY id DESC LIMIT 1",
        (task,wait_id), |row| Ok((row.get(0)?,row.get(1)?)),
    ).optional()?;
    let Some((id, payload)) = saved else {
        return Ok(None);
    };
    let mut wait: Value = serde_json::from_str(&payload)?;
    if wait["kind"] != "external_job" || wait["assignment_ref"] != assignment {
        return Ok(None);
    }
    wait["event_id"] = json!(id);
    Ok(Some(wait))
}

fn reply(wait: &Value) -> Value {
    let admissible = matches!(wait["status"].as_str(), Some("open" | "ready" | "resuming"));
    let outcome = &wait["external_job_outcome"];
    let state = if matches!(wait["status"].as_str(), Some("cancelled" | "orphaned")) {
        wait["status"].clone()
    } else if !outcome.is_null() {
        outcome["state"].clone()
    } else if admissible {
        json!("waiting")
    } else {
        wait["status"].clone()
    };
    let mut reply = json!({"state":state,"wait_id":wait["wait_id"],"job":wait["job"],
        "deadline_ms":wait["deadline_ms"],"next_probe_ms":wait["next_probe_ms"]});
    if !outcome.is_null() {
        reply["external_job_outcome"] = outcome.clone();
    }
    if state == "waiting" {
        reply["message"] = json!("End this turn. Cortex will resume the assignment with the retained external-job observation or deadline.");
    }
    reply
}

pub fn request_external_job_tx(
    db: &Transaction<'_>,
    identity: &crate::channels::Identity,
    channel: &str,
    session: &str,
    path: &str,
    run_id: &str,
    key: &str,
    timeout_seconds: u64,
) -> CoreResult<Value> {
    if identity.role != "worker"
        || !matches!(identity.stage.as_deref(), Some("execution" | "review"))
    {
        return refuse("worker_required");
    }
    if identity.session.as_deref() != Some(session) {
        return refuse("stale_worker_authority");
    }
    if !relative_status_path(path)
        || !bounded_id(run_id)
        || !(1..=MAX_TIMEOUT_SECONDS).contains(&timeout_seconds)
    {
        return refuse("invalid_external_job_wait");
    }
    let task = &identity.task;
    let assignment = identity
        .assignment
        .as_deref()
        .ok_or(CoreError::Refused("worker_required"))?;
    let (_, revision) = domain::task_tx(db, task)?;
    let node: String = db.query_row(
        "SELECT node_id FROM runtime_nodes WHERE task_id=? AND revision=? AND assignment_ref=?",
        (task, revision, assignment),
        |row| row.get(0),
    )?;
    let now = chrono::Utc::now().timestamp_millis();
    let mut wait = json!({"kind":"external_job","wait_id":format!("ww_{}", uuid::Uuid::new_v4().simple()),
        "task_id":task,"assignment_ref":assignment,"attempt_id":identity.attempt,"channel_id":channel,
        "owner_epoch":identity.epoch,"engine_session_ref":session,"revision":revision,"node_id":node,
        "created_at":crate::now(),"status":"open","job":{"path":path,"run_id":run_id},"last_observation":null,
        "deadline_ms":now + timeout_seconds as i64 * 1_000,"next_probe_ms":now});
    if !valid_tx(db, &wait)? {
        return refuse("stale_worker_authority");
    }
    let selected = request_tx(
        db,
        task,
        channel,
        key,
        "external_job_wait",
        &json!({"path":path,"run_id":run_id,"timeout_seconds":timeout_seconds}),
        || {
            if projection_tx(db, task)?.iter().any(|old| {
                old["kind"] == "external_job"
                    && old["channel_id"] == channel
                    && old["job"] == wait["job"]
            }) {
                return refuse("external_job_wait_already_requested");
            }
            super::check_mutation_tx(db, task, assignment)?;
            record_tx(db, &mut wait)?;
            Ok(reply(&wait))
        },
    )?;
    let selected_id = field(&selected, "wait_id")?;
    let wait = exact_tx(db, task, assignment, selected_id)?
        .filter(|wait| {
            wait["channel_id"] == channel
                && wait["engine_session_ref"] == session
                && wait["revision"] == revision
        })
        .ok_or(CoreError::Refused("stale_worker_authority"))?;
    Ok(reply(&wait))
}

/// The trusted reader records one bounded status fact. Compare the exact retained
/// event, not merely the assignment or wait id, before accepting a later result.
pub fn observe_external_job_tx(
    db: &Transaction<'_>,
    task: &str,
    assignment: &str,
    wait_id: &str,
    expected_event_id: i64,
    state: &str,
    reason: Option<&str>,
) -> CoreResult<Option<Value>> {
    observe_at_tx(
        db,
        task,
        assignment,
        wait_id,
        expected_event_id,
        state,
        reason,
        chrono::Utc::now().timestamp_millis(),
    )
}

fn observe_at_tx(
    db: &Transaction<'_>,
    task: &str,
    assignment: &str,
    wait_id: &str,
    expected_event_id: i64,
    state: &str,
    reason: Option<&str>,
    now: i64,
) -> CoreResult<Option<Value>> {
    if !matches!(
        state,
        "pending" | "running" | "success" | "failure" | "error" | "deadline"
    ) {
        return refuse("invalid_external_job_observation");
    }
    let Some(mut wait) = exact_tx(db, task, assignment, wait_id)? else {
        return Ok(None);
    };
    if wait["kind"] != "external_job"
        || wait["status"] != "open"
        || wait["wait_id"] != wait_id
        || wait["event_id"].as_i64() != Some(expected_event_id)
        || wait["continuation_required"] == true
        || domain::task_tx(db, task)?.0 == TaskState::Paused
        || !valid_tx(db, &wait)?
    {
        return Ok(None);
    }
    let deadline = wait["deadline_ms"]
        .as_i64()
        .ok_or(CoreError::Refused("invalid_worker_wait"))?;
    let (state, reason) = if now >= deadline {
        ("deadline", Some("external_job_deadline"))
    } else if state == "deadline" {
        return Ok(None);
    } else {
        (
            state,
            reason.filter(|reason| {
                !reason.is_empty()
                    && reason.len() <= 80
                    && reason
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            }),
        )
    };
    let mut observation = json!({"state":state,"observed_at_ms":now});
    if let Some(reason) = reason {
        observation["reason"] = json!(reason);
    }
    wait["last_observation"] = observation.clone();
    if matches!(state, "pending" | "running") {
        wait["next_probe_ms"] = json!(deadline.min(now.saturating_add(PROBE_INTERVAL_MS)));
    } else {
        wait["next_probe_ms"] = Value::Null;
        wait["status"] = json!("ready");
        observation["job"] = wait["job"].clone();
        wait["external_job_outcome"] = observation;
    }
    record_tx(db, &mut wait)?;
    Ok(Some(wait))
}

/// A replacement worker sees the retained external status from the same node
/// and revision. Old status is context only and grants no continuation.
pub fn external_job_wait_history(
    db: &Connection,
    task: &str,
    assignment: Option<&str>,
) -> CoreResult<Vec<Value>> {
    let mut rows = db.prepare(
        "SELECT w.payload_json FROM runtime_events w
         WHERE w.task_id=?1 AND w.type='WORKER_WAIT_CHANGED'
         AND json_extract(w.payload_json,'$.kind')='external_job'
         AND (?2 IS NULL OR EXISTS (
            SELECT 1 FROM runtime_nodes n JOIN runtime_tasks t USING(task_id)
            WHERE n.task_id=w.task_id AND n.revision=t.revision AND n.assignment_ref=?2
            AND n.node_id=json_extract(w.payload_json,'$.node_id')
            AND n.revision=json_extract(w.payload_json,'$.revision')))
         AND NOT EXISTS (
            SELECT 1 FROM runtime_events later WHERE later.task_id=w.task_id AND later.type=w.type
            AND later.id>w.id AND json_extract(later.payload_json,'$.wait_id')=json_extract(w.payload_json,'$.wait_id'))
         ORDER BY w.id DESC LIMIT 4",
    )?;
    let result = rows.query_map((task, assignment), |row| row.get::<_, String>(0))?
        .map(|raw| {
            let wait: Value = serde_json::from_str(&raw?)?;
            Ok(json!({"job":wait["job"],"wait_state":wait["status"],
                "attempt":wait["attempt_id"],"deadline_ms":wait["deadline_ms"],
                "last_observation":wait["last_observation"],"outcome":wait["external_job_outcome"]}))
        })
        .collect();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channels::Identity;

    fn connection() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../../store/schema.sql"))
            .unwrap();
        db.execute_batch("INSERT INTO tasks VALUES ('t','/project','now');
            INSERT INTO runtime_tasks(task_id,state,revision,goal,created_at,updated_at)
              VALUES ('t','EXECUTING',1,'work','now','now');
            INSERT INTO task_owners VALUES ('t','owner',1,'now');
            INSERT INTO runtime_nodes VALUES ('t',1,'n','worker-backend-dev','Work','[]','[]','execution','running','a',NULL);
            INSERT INTO delegation_provisioning(idempotency_key,task_id,attempt_id,role_id,step,status,channel_id,engine_session_ref,owner_epoch,created_at,updated_at)
              VALUES ('a','t','attempt','worker-backend-dev','ready','ready','channel','session',1,'now','now');
            INSERT INTO trusted_channels(channel_id,secret_hash,task_id,principal_thread_id,role,attempt_id,owner_epoch,issued_at,assignment_id)
              VALUES ('channel','fixture','t','thread','worker','attempt',1,'now','a');").unwrap();
        db
    }

    fn request(db: &Transaction<'_>, path: &str, run: &str, key: &str) -> CoreResult<Value> {
        let worker = Identity {
            task: "t".into(),
            attempt: "attempt".into(),
            principal: "thread".into(),
            epoch: 1,
            role: "worker".into(),
            profile: Some("worker-backend-dev".into()),
            stage: Some("execution".into()),
            read_only: false,
            assignment: Some("a".into()),
            session: Some("session".into()),
        };
        request_external_job_tx(db, &worker, "channel", "session", path, run, key, 5)
    }

    #[test]
    fn exact_event_cas_deadline_and_single_delivery() {
        let mut db = connection();
        let db = db.transaction().unwrap();
        for path in [
            "/status.json",
            "../status.json",
            "a//status.json",
            "status.txt",
        ] {
            assert_eq!(
                request(&db, path, "run-41", "bad").unwrap_err().code(),
                "invalid_external_job_wait"
            );
        }
        let original = request(&db, "ci/status.jsonl", "run-41", "key").unwrap();
        let wait_id = original["wait_id"].as_str().unwrap();
        let deadline = original["deadline_ms"].as_i64().unwrap();
        assert_eq!(
            request(&db, "ci/status.jsonl", "run-41", "key").unwrap(),
            original
        );
        assert_eq!(
            request(&db, "ci/status.jsonl", "run-42", "key")
                .unwrap_err()
                .code(),
            "payload_conflict"
        );
        assert_eq!(
            request(&db, "ci/status.jsonl", "run-41", "second")
                .unwrap_err()
                .code(),
            "external_job_wait_already_requested"
        );
        assert_eq!(
            super::super::check_mutation_tx(&db, "t", "a")
                .unwrap_err()
                .code(),
            "worker_waiting_for_external_job"
        );
        let first = exact_tx(&db, "t", "a", wait_id).unwrap().unwrap()["event_id"]
            .as_i64()
            .unwrap();
        assert!(observe_at_tx(
            &db,
            "t",
            "wrong",
            wait_id,
            first,
            "success",
            None,
            deadline - 3000
        )
        .unwrap()
        .is_none());
        let running = observe_at_tx(
            &db,
            "t",
            "a",
            wait_id,
            first,
            "running",
            None,
            deadline - 3000,
        )
        .unwrap()
        .unwrap();
        assert_eq!(running["next_probe_ms"], deadline - 1000);
        assert!(observe_at_tx(
            &db,
            "t",
            "a",
            wait_id,
            first,
            "success",
            None,
            deadline - 1000
        )
        .unwrap()
        .is_none());
        let event = running["event_id"].as_i64().unwrap();
        assert!(observe_at_tx(
            &db,
            "t",
            "a",
            wait_id,
            event,
            "deadline",
            None,
            deadline - 1
        )
        .unwrap()
        .is_none());
        let finished = observe_at_tx(&db, "t", "a", wait_id, event, "success", None, deadline)
            .unwrap()
            .unwrap();
        assert_eq!(finished["status"], "ready");
        assert_eq!(finished["external_job_outcome"]["state"], "deadline");
        assert_eq!(
            request(&db, "ci/status.jsonl", "run-41", "key").unwrap()["state"],
            "deadline"
        );
        let delivery = super::super::claim_tx(&db, "t", "a", "session")
            .unwrap()
            .unwrap();
        assert!(delivery["answer"].as_str().unwrap().contains("producer"));
        assert!(super::super::claim_tx(&db, "t", "a", "session")
            .unwrap()
            .is_none());
        let id = delivery["wait"]["delivery_id"].as_str().unwrap();
        assert!(super::super::finish_tx(&db, "t", wait_id, id, None).unwrap());
        assert!(!super::super::finish_tx(&db, "t", wait_id, id, None).unwrap());
    }

    #[test]
    fn revoked_or_rebound_sessions_cannot_record_or_replay_prior_results() {
        let mut db = connection();
        let db = db.transaction().unwrap();
        let original = request(&db, "ci/status.json", "run-41", "key").unwrap();
        let wait_id = original["wait_id"].as_str().unwrap();
        let deadline = original["deadline_ms"].as_i64().unwrap();
        let event = exact_tx(&db, "t", "a", wait_id).unwrap().unwrap()["event_id"]
            .as_i64()
            .unwrap();
        let ready = observe_at_tx(
            &db,
            "t",
            "a",
            wait_id,
            event,
            "success",
            Some("sensitive prose"),
            deadline - 1,
        )
        .unwrap()
        .unwrap();
        assert!(ready["external_job_outcome"].get("reason").is_none());

        let mut interrupted = ready;
        interrupted["owner_paused"] = json!(true);
        interrupted["continuation_required"] = json!(true);
        super::super::change_tx(&db, &mut interrupted).unwrap();
        db.execute(
            "UPDATE trusted_channels SET revoked_at='now' WHERE channel_id='channel'",
            [],
        )
        .unwrap();
        assert!(super::super::claim_tx(&db, "t", "a", "session")
            .unwrap()
            .is_none());
        assert_eq!(super::super::cancel_lost_tx(&db, "t").unwrap(), 1);
        assert_eq!(
            exact_tx(&db, "t", "a", wait_id).unwrap().unwrap()["status"],
            "cancelled"
        );
        assert_eq!(
            request(&db, "ci/status.json", "run-41", "key")
                .unwrap_err()
                .code(),
            "stale_worker_authority"
        );
        db.execute(
            "UPDATE runtime_nodes SET assignment_ref='replacement' WHERE assignment_ref='a'",
            [],
        )
        .unwrap();
        let history = external_job_wait_history(&db, "t", Some("replacement")).unwrap();
        assert_eq!(history[0]["job"]["run_id"], "run-41");
        assert_eq!(history[0]["wait_state"], "cancelled");
        assert_eq!(history[0]["outcome"]["state"], "success");
        assert!(external_job_wait_history(&db, "t", Some("other"))
            .unwrap()
            .is_empty());
    }
}
