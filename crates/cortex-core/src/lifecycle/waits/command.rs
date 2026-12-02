//! Assignment-local wait for an already-authorized broker command.
use super::{change_tx, current_tx, domain, field, projection_tx, request_tx, valid_tx};
use crate::{CoreError, CoreResult, error::refuse};
use rusqlite::{Connection, OptionalExtension, Transaction};
use serde_json::{Value, json};

fn receipt(
    db: &Connection,
    task: &str,
    channel: &str,
    reference: &str,
) -> CoreResult<Option<(String, Value)>> {
    let raw: Option<(String, String)> = db.query_row(
        "SELECT operation, CASE WHEN json_extract(result_json,'$.tool_call_ref')=?3
          THEN result_json ELSE json_extract(result_json,'$.reply.structuredContent') END
         FROM runtime_requests WHERE task_id=?1 AND actor=?2
         AND operation IN ('command_run','outside_command')
         AND (json_extract(result_json,'$.tool_call_ref')=?3 OR
              (operation='outside_command' AND json_extract(result_json,'$.complete')=1
               AND json_extract(result_json,'$.reply.isError')=0
               AND json_extract(result_json,'$.reply.structuredContent.settled')=1
               AND json_extract(result_json,'$.reply.structuredContent.tool_call_ref')=?3))",
        (task,channel,reference), |r| Ok((r.get(0)?,r.get(1)?)),
    ).optional()?;
    raw.map(|(op, raw)| Ok((op, serde_json::from_str(&raw)?)))
        .transpose()
}

fn outcome(
    db: &Connection,
    task: &str,
    reference: &str,
    operation: &str,
    receipt: &Value,
) -> CoreResult<Option<Value>> {
    if receipt["settled"] == true {
        let known = receipt["complete"] == true && receipt["exit_code"].as_i64().is_some();
        return Ok(Some(
            json!({"state":if known {"exited"} else {"incomplete"},
            "tool_call_ref":reference,"operation":operation,"complete":receipt["complete"],"settled":true,
            "exit_code":receipt["exit_code"],"signal":receipt["signal"],"failure":receipt["failure"],
            "output_complete":receipt["output_complete"],"large_output_id":receipt["large_output_id"],"retained_truncated":receipt["retained_truncated"]}),
        ));
    }
    let unknown: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM runtime_events WHERE task_id=?
        AND type='NATIVE_COMMAND_RECOVERED' AND json_extract(payload_json,'$.ref')=?
        AND json_extract(payload_json,'$.handle_state')='unknown')",
        (task, reference),
        |r| r.get(0),
    )?;
    Ok(unknown.then(|| unknown_outcome(reference, operation)))
}

fn unknown_outcome(reference: &str, operation: &str) -> Value {
    json!({"state":"unknown","tool_call_ref":reference,"operation":operation,
        "complete":false,"settled":false,"exit_code":null,"failure":"command_outcome_unknown"})
}

pub fn request_command_tx(
    db: &Transaction<'_>,
    identity: &crate::channels::Identity,
    channel: &str,
    session: &str,
    reference: &str,
    key: &str,
) -> CoreResult<Value> {
    if identity.role != "worker"
        || !matches!(identity.stage.as_deref(), Some("execution" | "review"))
    {
        return refuse("worker_required");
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
    let mut wait = json!({"kind":"command","wait_id":format!("ww_{}", uuid::Uuid::new_v4().simple()),
        "task_id":task,"assignment_ref":assignment,"attempt_id":identity.attempt,"channel_id":channel,
        "owner_epoch":identity.epoch,"engine_session_ref":session,"revision":revision,"node_id":node,
        "created_at":crate::now(),"status":"open","tool_call_ref":reference});
    if !valid_tx(db, &wait)? {
        return refuse("stale_worker_authority");
    }
    let selected = request_tx(
        db,
        task,
        channel,
        key,
        "command_wait",
        &json!({"tool_call_ref":reference}),
        || {
            let (operation, receipt) = receipt(db, task, channel, reference)?
                .ok_or(CoreError::Refused("unknown_command_ref"))?;
            if let Some(outcome) = outcome(db, task, reference, &operation, &receipt)? {
                return Ok(outcome);
            }
            if operation == "outside_command" && receipt["wait_supported"] != true {
                return refuse("command_wait_unsupported");
            }
            if projection_tx(db, task)?.iter().any(|w| {
                w["kind"] == "command"
                    && w["channel_id"] == channel
                    && w["tool_call_ref"] == reference
            }) {
                return refuse("command_wait_already_requested");
            }
            super::check_mutation_tx(db, task, assignment)?;
            wait["operation"] = json!(operation);
            change_tx(db, &mut wait)?;
            Ok(
                json!({"state":"waiting","tool_call_ref":reference,"wait_id":wait["wait_id"],
            "message":"End this turn. Cortex will resume this assignment with the command outcome."}),
            )
        },
    )?;
    if let Some(wait_id) = selected["wait_id"].as_str() {
        if let Some(previous) = projection_tx(db, task)?
            .into_iter()
            .find(|wait| wait["wait_id"] == wait_id)
        {
            if matches!(
                previous["status"].as_str(),
                Some("resumed" | "orphaned" | "cancelled")
            ) {
                let (operation, receipt) = receipt(db, task, channel, reference)?
                    .ok_or(CoreError::Refused("unknown_command_ref"))?;
                return Ok(outcome(db, task, reference, &operation, &receipt)?
                    .unwrap_or_else(|| unknown_outcome(reference, &operation)));
            }
        }
    }
    Ok(selected)
}

pub fn refresh_command_tx(
    db: &Transaction<'_>,
    wait: &mut Value,
    monitor_gone: bool,
) -> CoreResult<()> {
    if wait["kind"] != "command" || wait["status"] != "open" {
        return Ok(());
    }
    let task = field(wait, "task_id")?;
    if domain::task_tx(db, task)?.0 == crate::TaskState::Paused {
        return Ok(());
    }
    if !valid_tx(db, wait)? {
        wait["status"] = json!("orphaned");
        wait["reason"] = json!("continuation_binding_lost");
        return change_tx(db, wait);
    }
    let reference = field(wait, "tool_call_ref")?;
    let operation = field(wait, "operation")?;
    let retained = match receipt(db, task, field(wait, "channel_id")?, reference)? {
        Some((op, receipt)) if op == operation => {
            outcome(db, task, reference, operation, &receipt)?
        }
        _ => Some(unknown_outcome(reference, operation)),
    };
    if let Some(result) =
        retained.or_else(|| monitor_gone.then(|| unknown_outcome(reference, operation)))
    {
        wait["command_outcome"] = result;
        wait["status"] = json!("ready");
        change_tx(db, wait)?;
    }
    Ok(())
}

pub fn check_command_lease_tx(
    db: &Transaction<'_>,
    task: &str,
    assignment: &str,
    reference: &str,
) -> CoreResult<()> {
    if let Some(wait) = current_tx(db, task, assignment)? {
        if wait["kind"] == "command"
            && wait["status"] == "open"
            && wait["tool_call_ref"] == reference
            && valid_tx(db, &wait)?
        {
            return Ok(());
        }
    }
    super::check_mutation_tx(db, task, assignment)
}

/// A new session may reconcile these outcomes, but it cannot replay their
/// delivery or cite them as its own checks. Never return argv or output here.
pub fn command_wait_history(
    db: &Connection,
    task: &str,
    assignment: Option<&str>,
) -> CoreResult<Vec<Value>> {
    let mut rows = db.prepare("SELECT w.payload_json FROM runtime_events w
        WHERE w.task_id=?1 AND w.type='WORKER_WAIT_CHANGED' AND json_extract(w.payload_json,'$.kind')='command'
        AND (?2 IS NULL OR EXISTS (SELECT 1 FROM runtime_nodes n JOIN runtime_tasks t USING(task_id)
            WHERE n.task_id=w.task_id AND n.revision=t.revision AND n.assignment_ref=?2
            AND n.node_id=json_extract(w.payload_json,'$.node_id')
            AND n.revision=json_extract(w.payload_json,'$.revision')))
        AND NOT EXISTS (SELECT 1 FROM runtime_events later WHERE later.task_id=w.task_id AND later.type=w.type
            AND later.id>w.id AND json_extract(later.payload_json,'$.wait_id')=json_extract(w.payload_json,'$.wait_id'))
        ORDER BY w.id DESC LIMIT 4")?;
    let candidates = rows
        .query_map((task, assignment), |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    candidates.into_iter().map(|raw| {
        let wait: Value = serde_json::from_str(&raw)?;
        let reference = field(&wait,"tool_call_ref")?;
        let operation = field(&wait,"operation")?;
        let record = receipt(db, task, field(&wait,"channel_id")?, reference)?;
        let outcome = if let Some((op, record)) = record.filter(|(op, _)| op == operation) {
            outcome(db, task, reference, &op, &record)?
        } else { None };
        Ok(json!({"tool_call_ref":reference,"operation":operation,"wait_state":wait["status"],
            "attempt":wait["attempt_id"],"outcome":outcome.unwrap_or_else(|| unknown_outcome(reference,operation))}))
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channels::Identity;
    use rusqlite::Connection;

    #[test]
    fn command_wait_uses_same_channel_and_delivers_once() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../../store/schema.sql"))
            .unwrap();
        let db = db.transaction().unwrap();
        db.execute_batch("INSERT INTO tasks VALUES ('t','/project','now');
            INSERT INTO runtime_tasks(task_id,state,revision,goal,created_at,updated_at)
              VALUES ('t','EXECUTING',1,'work','now','now');
            INSERT INTO task_owners VALUES ('t','owner',1,'now');
            INSERT INTO runtime_nodes VALUES ('t',1,'n','worker-backend-dev','Work','[]','[]','execution','running','a',NULL);
            INSERT INTO delegation_provisioning(idempotency_key,task_id,attempt_id,role_id,step,status,channel_id,engine_session_ref,owner_epoch,created_at,updated_at)
              VALUES ('a','t','attempt','worker-backend-dev','ready','ready','channel','session',1,'now','now');
            INSERT INTO trusted_channels(channel_id,secret_hash,task_id,principal_thread_id,role,attempt_id,owner_epoch,issued_at)
              VALUES ('channel','fixture','t','thread','worker','attempt',1,'now');").unwrap();
        let identity = Identity {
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
        let save = |request: &str, channel: &str, operation: &str, evidence: Value| {
            db.execute(
                "INSERT OR REPLACE INTO runtime_requests VALUES ('t',?,?,?,'bound',?)",
                (request, channel, operation, evidence.to_string()),
            )
            .unwrap();
        };
        save(
            "foreign",
            "other",
            "command_run",
            json!({"tool_call_ref":"foreign"}),
        );
        save(
            "legacy",
            "channel",
            "outside_command",
            json!({"tool_call_ref":"legacy","complete":false}),
        );
        save(
            "owned",
            "channel",
            "outside_command",
            json!({"tool_call_ref":"owned","wait_supported":true,"complete":false}),
        );
        let request = |reference: &str, key: &str| {
            request_command_tx(&db, &identity, "channel", "session", reference, key)
        };
        assert_eq!(
            request("foreign", "cannot").unwrap_err().code(),
            "unknown_command_ref"
        );
        assert_eq!(
            request("legacy", "unsupported").unwrap_err().code(),
            "command_wait_unsupported"
        );
        save(
            "interrupted",
            "channel",
            "command_run",
            json!({"tool_call_ref":"interrupted","settled":true,"complete":false,
                "signal":15,"failure":"command_interrupted","output_complete":false}),
        );
        let interrupted = request("interrupted", "read-interrupted").unwrap();
        assert_eq!(interrupted["state"], "incomplete");
        assert_eq!(interrupted["settled"], true);
        assert!(interrupted["exit_code"].is_null());
        assert_eq!(interrupted["failure"], "command_interrupted");
        assert!(current_tx(&db, "t", "a").unwrap().is_none());

        // Legacy unsupervised host commands wrap the terminal receipt in a
        // reply. Only a settled successful observation on this channel counts.
        for (reference, channel, operation, is_error, settled) in [
            ("wrapped", "channel", "outside_command", false, true),
            ("foreign-wrapped", "other", "outside_command", false, true),
            ("failed-wrapper", "channel", "outside_command", true, true),
            ("open-wrapper", "channel", "outside_command", false, false),
            ("different-tool", "channel", "command_run", false, true),
        ] {
            save(
                reference, channel, operation,
                json!({"complete":true,"reply":{"isError":is_error,"structuredContent":{
                    "tool_call_ref":reference,"settled":settled,"complete":false,
                    "failure":"owner_stopped",
                }}}),
            );
            let result = request(reference, &format!("read-{reference}"));
            if reference == "wrapped" {
                let result = result.unwrap();
                assert_eq!(result["state"], "incomplete");
                assert_eq!(result["failure"], "owner_stopped");
            } else {
                assert_eq!(result.unwrap_err().code(), "unknown_command_ref");
            }
        }
        assert!(current_tx(&db, "t", "a").unwrap().is_none());

        let waiting = request("owned", "wait").unwrap();
        assert_eq!(waiting["state"], "waiting");
        assert_eq!(request("owned", "wait").unwrap(), waiting);
        assert_eq!(
            request("owned", "again").unwrap_err().code(),
            "command_wait_already_requested"
        );
        assert_eq!(
            super::super::check_mutation_tx(&db, "t", "a")
                .unwrap_err()
                .code(),
            "worker_waiting_for_command"
        );
        check_command_lease_tx(&db, "t", "a", "owned").unwrap();
        assert!(check_command_lease_tx(&db, "t", "a", "foreign").is_err());
        assert!(
            super::super::claim_tx(&db, "t", "a", "session")
                .unwrap()
                .is_none()
        );
        save(
            "owned",
            "channel",
            "outside_command",
            json!({"tool_call_ref":"owned","settled":true,"complete":true,"exit_code":7,"large_output_id":"output"}),
        );
        let mut wait = current_tx(&db, "t", "a").unwrap().unwrap();
        refresh_command_tx(&db, &mut wait, false).unwrap();
        assert_eq!(wait["command_outcome"]["exit_code"], 7);
        let delivery = super::super::claim_tx(&db, "t", "a", "session")
            .unwrap()
            .unwrap();
        assert!(
            super::super::claim_tx(&db, "t", "a", "session")
                .unwrap()
                .is_none()
        );
        super::super::finish_tx(
            &db,
            "t",
            waiting["wait_id"].as_str().unwrap(),
            delivery["wait"]["delivery_id"].as_str().unwrap(),
            None,
        )
        .unwrap();
        assert_eq!(request("owned", "wait").unwrap()["exit_code"], 7);

        save(
            "unknown",
            "channel",
            "command_run",
            json!({"tool_call_ref":"unknown","complete":false}),
        );
        request("unknown", "wait-unknown").unwrap();
        let mut wait = current_tx(&db, "t", "a").unwrap().unwrap();
        refresh_command_tx(&db, &mut wait, true).unwrap();
        assert_eq!(wait["command_outcome"]["state"], "unknown");
        assert_eq!(wait["command_outcome"]["complete"], false);
        assert_eq!(wait["command_outcome"]["settled"], false);
        super::super::cancel_tx(&db, "t", Some("a"), "owner_stopped", "cancelled").unwrap();
        assert!(
            super::super::claim_tx(&db, "t", "a", "session")
                .unwrap()
                .is_none()
        );
        let history = command_wait_history(&db, "t", Some("a")).unwrap();
        assert_eq!(history[0]["wait_state"], "cancelled");
        assert_eq!(history[0]["outcome"]["state"], "unknown");
        assert_eq!(history[1]["outcome"]["exit_code"], 7);
        db.execute(
            "UPDATE runtime_nodes SET assignment_ref='replacement' WHERE task_id='t'",
            [],
        )
        .unwrap();
        assert_eq!(
            command_wait_history(&db, "t", Some("replacement")).unwrap(),
            history
        );
        assert!(
            command_wait_history(&db, "t", Some("unrelated"))
                .unwrap()
                .is_empty()
        );
    }
}
