use super::{canonical, coordinates_with, holdings_tx, overlaps, root_tx, safe_path};
use crate::{
    channels::Identity,
    error::refuse,
    lifecycle::{event_tx, request_tx, waits},
    CoreError, CoreResult,
};
use rusqlite::{Connection, OptionalExtension, Transaction};
use serde_json::{json, Value};

pub const SHARED_FILE_COORDINATION: &str = "shared_file_coordination";
const ASKED: &str = "SHARED_FILE_CLARIFICATION_ASKED";
const ANSWERED: &str = "SHARED_FILE_CLARIFICATION_ANSWERED";

fn field<'a>(value: &'a Value, key: &str) -> CoreResult<&'a str> {
    value[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(CoreError::Refused("invalid_shared_file_coordination"))
}

fn binding(db: &Connection, task: &str, assignment: &str) -> CoreResult<Option<Value>> {
    db.query_row(
        "SELECT p.attempt_id,c.channel_id,o.epoch
         FROM runtime_nodes n JOIN runtime_tasks t USING(task_id)
         JOIN task_owners o USING(task_id)
         JOIN delegation_provisioning p ON p.task_id=n.task_id AND p.idempotency_key=n.assignment_ref
         JOIN trusted_channels c ON c.channel_id=p.channel_id AND c.task_id=n.task_id AND c.attempt_id=p.attempt_id
         WHERE n.task_id=? AND n.assignment_ref=? AND n.revision=t.revision
           AND t.state='EXECUTING' AND n.status='running' AND n.result_json IS NULL
           AND p.status='ready' AND p.owner_epoch=o.epoch AND c.owner_epoch=o.epoch
           AND c.role='worker' AND c.revoked_at IS NULL AND (c.expires_at IS NULL OR c.expires_at>?)",
        (task, assignment, crate::now()),
        |r| Ok(json!({"task_id":task,"assignment_ref":assignment,"attempt_id":r.get::<_,String>(0)?,
            "channel_id":r.get::<_,String>(1)?,"owner_epoch":r.get::<_,i64>(2)?})),
    ).optional().map_err(CoreError::from)
}

fn public(exchange: &Value, response: &Value, caller: &Value) -> Value {
    let outgoing = exchange["asker"] == *caller;
    let peer = &exchange[if outgoing { "holder" } else { "asker" }];
    json!({"exchange_id":exchange["exchange_id"],"path":exchange["path"],
        "question":exchange["question"],"response":response,
        "direction":if outgoing {"outgoing"} else {"incoming"},
        "peer_task_id":peer["task_id"],"peer_assignment_ref":peer["assignment_ref"]})
}

fn response(db: &Connection, exchange: &Value) -> CoreResult<Value> {
    let answer: Option<String> = db
        .query_row(
            "SELECT json_extract(payload_json,'$.response') FROM runtime_events
         WHERE task_id=? AND type=? AND json_extract(payload_json,'$.exchange_id')=?",
            (
                field(&exchange["asker"], "task_id")?,
                ANSWERED,
                field(exchange, "exchange_id")?,
            ),
            |row| row.get(0),
        )
        .optional()?;
    Ok(json!(answer))
}

fn ask(db: &Transaction<'_>, caller: &Value, args: &Value) -> CoreResult<Value> {
    let path = field(args, "path")?;
    let question = field(args, "question")?;
    if !matches!(question, "interface_change" | "release_timing")
        || path == "."
        || canonical(path) != path
    {
        return refuse("invalid_shared_file_coordination");
    }
    let (task, assignment) = (field(caller, "task_id")?, field(caller, "assignment_ref")?);
    let root = root_tx(db, task)?;
    if !safe_path(&root, path) || std::path::Path::new(&root).join(path).is_dir() {
        return refuse("invalid_shared_file_coordination");
    }
    let wait = waits::current_tx(db, task, assignment)?
        .filter(|w| {
            w["kind"] == "access"
                && w["status"] == "open"
                && w["reason"] == "active_writer_conflict"
                && w["paths"]
                    .as_array()
                    .is_some_and(|paths| paths.iter().any(|p| p == path))
        })
        .ok_or(CoreError::Refused("shared_file_wait_required"))?;
    if !waits::valid_tx(db, &wait)? {
        return refuse("shared_file_wait_required");
    }
    let peer_task = field(args, "peer_task_id")?;
    let peer_assignment = field(args, "peer_assignment_ref")?;
    if peer_task == task && peer_assignment == assignment {
        return refuse("shared_file_overlap_required");
    }
    let requested = format!("{}/{}", root.trim_end_matches('/'), path);
    let holder = holdings_tx(db)?
        .into_iter()
        .find(|h| {
            h.task == peer_task
                && h.assignment.as_deref() == Some(peer_assignment)
                && h.paths.iter().any(|held| overlaps(held, &requested))
        })
        .ok_or(CoreError::Refused("shared_file_overlap_required"))?;
    if !coordinates_with(db, &holder, task, assignment)? {
        return refuse("shared_file_overlap_required");
    }
    let target = binding(db, peer_task, peer_assignment)?
        .ok_or(CoreError::Refused("shared_file_overlap_required"))?;
    let existing: Option<String> = db.query_row(
        "SELECT payload_json FROM runtime_events WHERE task_id=?1 AND type=?2
         AND json_extract(payload_json,'$.wait_id')=?3 AND json_extract(payload_json,'$.holder.channel_id')=?4
         AND json_extract(payload_json,'$.path')=?5 AND json_extract(payload_json,'$.question')=?6 LIMIT 1",
        (task, ASKED, field(&wait, "wait_id")?, field(&target, "channel_id")?, path, question),
        |row| row.get(0),
    ).optional()?;
    if let Some(existing) = existing {
        let exchange: Value = serde_json::from_str(&existing)?;
        return Ok(public(&exchange, &response(db, &exchange)?, caller));
    }
    let count: u32 = db.query_row(
        "SELECT count(*) FROM runtime_events WHERE task_id=? AND type=?
         AND json_extract(payload_json,'$.asker.channel_id')=?",
        (task, ASKED, field(caller, "channel_id")?),
        |row| row.get(0),
    )?;
    if count >= 16 {
        return refuse("shared_file_exchange_limit");
    }
    let exchange = json!({"exchange_id":format!("xfc_{}", uuid::Uuid::new_v4().simple()),
        "wait_id":wait["wait_id"],"asker":caller,"holder":target,"path":path,"question":question});
    event_tx(db, task, ASKED, exchange.clone())?;
    Ok(public(&exchange, &Value::Null, caller))
}

fn answer(db: &Transaction<'_>, caller: &Value, args: &Value) -> CoreResult<Value> {
    let id = field(args, "exchange_id")?;
    let choice = field(args, "response")?;
    let raw: Option<String> = db
        .query_row(
            "SELECT payload_json FROM runtime_events WHERE type=?
         AND json_extract(payload_json,'$.exchange_id')=?
         AND json_extract(payload_json,'$.holder.channel_id')=?",
            (ASKED, id, field(caller, "channel_id")?),
            |row| row.get(0),
        )
        .optional()?;
    let exchange: Value =
        serde_json::from_str(&raw.ok_or(CoreError::Refused("shared_file_exchange_not_found"))?)?;
    if exchange["holder"] != *caller {
        return refuse("shared_file_exchange_not_found");
    }
    if !matches!(
        (exchange["question"].as_str(), choice),
        (
            Some("interface_change"),
            "unchanged" | "changing" | "needs_coordinator"
        ) | (
            Some("release_timing"),
            "still_working" | "ready_to_recheck" | "needs_coordinator"
        )
    ) {
        return refuse("invalid_shared_file_coordination");
    }
    let asker = &exchange["asker"];
    let (task, assignment) = (field(asker, "task_id")?, field(asker, "assignment_ref")?);
    if binding(db, task, assignment)?.as_ref() != Some(asker) {
        return refuse("shared_file_exchange_not_found");
    }
    let path = field(&exchange, "path")?;
    let root = root_tx(db, task)?;
    let requested = format!("{}/{}", root.trim_end_matches('/'), path);
    let holder = holdings_tx(db)?
        .into_iter()
        .find(|h| {
            h.task == caller["task_id"].as_str().unwrap_or_default()
                && h.assignment.as_deref() == caller["assignment_ref"].as_str()
                && h.paths.iter().any(|held| overlaps(held, &requested))
        })
        .ok_or(CoreError::Refused("shared_file_overlap_required"))?;
    if !coordinates_with(db, &holder, task, assignment)? {
        return refuse("shared_file_overlap_required");
    }
    let existing = response(db, &exchange)?;
    if existing.is_null() {
        event_tx(
            db,
            task,
            ANSWERED,
            json!({"exchange_id":id,"response":choice}),
        )?;
    } else if existing != choice {
        return refuse("payload_conflict");
    }
    Ok(public(&exchange, &json!(choice), caller))
}

/// A bounded, pull-only exchange of structured file coordination signals.
/// The service reauthenticates the exact channel before entering this route.
pub fn shared_file_coordination(
    db: &Transaction<'_>,
    identity: &Identity,
    channel: &str,
    args: &Value,
) -> CoreResult<Value> {
    let action = field(args, "action")?;
    let allowed: &[&str] = match action {
        "ask" => &[
            "action",
            "request_key",
            "path",
            "peer_task_id",
            "peer_assignment_ref",
            "question",
        ],
        "respond" => &["action", "request_key", "exchange_id", "response"],
        "inbox" => &["action", "before_exchange_id"],
        _ => return refuse("invalid_shared_file_coordination"),
    };
    if args
        .as_object()
        .is_none_or(|args| args.keys().any(|key| !allowed.contains(&key.as_str())))
    {
        return refuse("invalid_shared_file_coordination");
    }
    let assignment = identity
        .assignment
        .as_deref()
        .filter(|_| {
            identity.role == "worker"
                && identity.stage.as_deref() == Some("execution")
                && !identity.read_only
        })
        .ok_or(CoreError::Refused("wrong_channel"))?;
    let caller = binding(db, &identity.task, assignment)?
        .filter(|bound| {
            bound["channel_id"] == channel
                && bound["attempt_id"] == identity.attempt
                && bound["owner_epoch"] == identity.epoch
        })
        .ok_or(CoreError::Refused("channel_authority_refused"))?;
    match action {
        "inbox" => {
            let before = args.get("before_exchange_id").map(|_| -> CoreResult<i64> {
                let id = field(args, "before_exchange_id")?;
                db.query_row("SELECT id FROM runtime_events WHERE type=?1
                    AND json_extract(payload_json,'$.exchange_id')=?2
                    AND (?3 IN (json_extract(payload_json,'$.asker.channel_id'),json_extract(payload_json,'$.holder.channel_id')))",
                    (ASKED, id, channel), |row| row.get::<_, i64>(0))
                    .optional()?.ok_or(CoreError::Refused("shared_file_exchange_not_found"))
            }).transpose()?;
            let rows = db.prepare("SELECT payload_json FROM runtime_events WHERE type=?1
                AND (?2 IN (json_extract(payload_json,'$.asker.channel_id'),json_extract(payload_json,'$.holder.channel_id')))
                AND (?3 IS NULL OR id<?3)
                ORDER BY id DESC LIMIT 17")?
                .query_map((ASKED, channel, before), |row| row.get::<_,String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            let mut messages = Vec::new();
            for row in rows.iter().take(16) {
                let exchange: Value = serde_json::from_str(row)?;
                if exchange["asker"] == caller || exchange["holder"] == caller {
                    messages.push(public(&exchange, &response(db, &exchange)?, &caller));
                }
            }
            let next = if rows.len() > 16 {
                messages
                    .last()
                    .and_then(|message| message.get("exchange_id"))
                    .cloned()
            } else {
                None
            };
            Ok(json!({"exchanges":messages,"next_before_exchange_id":next}))
        }
        action @ ("ask" | "respond") => request_tx(
            db,
            &identity.task,
            channel,
            field(args, "request_key")?,
            SHARED_FILE_COORDINATION,
            args,
            || {
                if action == "ask" {
                    ask(db, &caller, args)
                } else {
                    answer(db, &caller, args)
                }
            },
        ),
        _ => refuse("invalid_shared_file_coordination"),
    }
}
