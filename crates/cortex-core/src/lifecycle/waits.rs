//! Durable assignment-local waits. Python: orchestration/worker_waits.py:18-292.
//! A claimed delivery is never replayed. Process recovery orphans it; owner
//! pause preserves decisions, but cannot revive the old channel or session.
use super::{domain, event_tx, request_tx};
use crate::{error::refuse, CoreError, CoreResult, TaskState};
use rusqlite::{Connection, OptionalExtension, Transaction};
use serde_json::{json, Value};
use std::collections::BTreeMap;

mod command;
mod external_job;
pub use external_job::{external_job_wait_history, observe_external_job_tx, request_external_job_tx};
pub use command::{check_command_lease_tx, command_wait_history, refresh_command_tx, request_command_tx};

pub(crate) fn field<'a>(v: &'a Value, key: &str) -> CoreResult<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(CoreError::Refused("invalid_worker_wait"))
}
pub fn projection_tx(db: &rusqlite::Connection, task: &str) -> CoreResult<Vec<Value>> {
    let rows=db.prepare("SELECT id,payload_json FROM runtime_events WHERE task_id=? AND type='WORKER_WAIT_CHANGED' ORDER BY id")?
        .query_map([task],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?)))?.collect::<Result<Vec<_>,_>>()?;
    let mut map = BTreeMap::new();
    for (id, s) in rows {
        let mut v: Value = serde_json::from_str(&s)?;
        v["event_id"] = json!(id);
        map.insert(field(&v, "wait_id")?.to_owned(), v);
    }
    let mut values: Vec<_> = map.into_values().collect();
    values.sort_by_key(|v| v["event_id"].as_i64().unwrap_or(0));
    Ok(values)
}
pub fn current_tx(db: &Transaction<'_>, task: &str, assignment: &str) -> CoreResult<Option<Value>> {
    Ok(projection_tx(db, task)?
        .into_iter()
        .rev()
        .find(|v| v["assignment_ref"] == assignment && active(v)))
}
fn active(v: &Value) -> bool {
    ["open", "ready", "resuming"].contains(&v["status"].as_str().unwrap_or(""))
}
pub fn change_tx(db: &Transaction<'_>, wait: &mut Value) -> CoreResult<()> {
    let task = field(wait, "task_id")?.to_owned();
    if let Some(o) = wait.as_object_mut() {
        o.remove("event_id");
    }
    event_tx(db, &task, "WORKER_WAIT_CHANGED", wait.clone())?;
    Ok(())
}
pub fn preserved_tx(db: &Transaction<'_>, w: &Value) -> CoreResult<bool> {
    // A command receipt is retained for the replacement worker, but delivery
    // remains bound to the worker session that opened the wait.
    if matches!(w["kind"].as_str(), Some("command" | "external_job")) {
        return Ok(false);
    }
    if w["continuation_required"] == true
        && w["reason"] == "native_session_lost"
        && (w["kind"].is_null() || w["kind"] == "question")
    {
        // A new native owner may retain an answer for a positively settled
        // legacy worker. This does not revive its revoked channel or session.
        let adopted: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM runtime_events
            WHERE task_id=? AND type='NATIVE_TASK_ADOPTED'
            AND json_extract(payload_json,'$.owner_epoch')=?) AND EXISTS(
            SELECT 1 FROM delegation_provisioning WHERE task_id=? AND idempotency_key=?
            AND attempt_id=? AND status='terminated') AND NOT EXISTS(
            SELECT 1 FROM capacity_reservations WHERE task_id=? AND state!='released')",
            rusqlite::params![
                field(w, "task_id")?,
                w["owner_epoch"].as_i64(),
                field(w, "task_id")?,
                field(w, "assignment_ref")?,
                field(w, "attempt_id")?,
                field(w, "task_id")?
            ],
            |r| r.get(0),
        )?;
        if adopted {
            return Ok(true);
        }
    }
    if w["owner_paused"] != true || w["continuation_required"] != true {
        return Ok(false);
    }
    Ok(
        domain::pause_saved_tx(db, field(w, "task_id")?)?.is_some_and(|saved| {
            saved["waitIds"]
                .as_array()
                .is_some_and(|ids| ids.contains(&w["wait_id"]))
        }),
    )
}
pub fn valid_tx(db: &Transaction<'_>, w: &Value) -> CoreResult<bool> {
    let task = field(w, "task_id")?;
    let (state, revision) = domain::task_tx(db, task)?;
    let preserved = preserved_tx(db, w)?;
    if !(matches!(state, TaskState::Executing | TaskState::Reviewing)
        || preserved && state == TaskState::Paused)
        || w["revision"].as_i64() != Some(revision)
    {
        return Ok(false);
    }
    let epoch: Option<i64> = db
        .query_row(
            "SELECT epoch FROM task_owners WHERE task_id=?",
            [task],
            |r| r.get(0),
        )
        .optional()?;
    if epoch != w["owner_epoch"].as_i64() {
        return Ok(false);
    }
    let stopped: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_stopped WHERE task_id=?)",
        [task],
        |r| r.get(0),
    )?;
    if stopped {
        return Ok(false);
    }
    let assignment = field(w, "assignment_ref")?;
    if preserved {
        return Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM runtime_nodes WHERE task_id=? AND assignment_ref=? AND revision=? AND status='running')",
            (task,assignment,revision),|r|r.get(0))?);
    }
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM runtime_nodes n JOIN delegation_provisioning p
        ON n.task_id=p.task_id AND n.assignment_ref=p.idempotency_key JOIN trusted_channels c ON c.channel_id=p.channel_id
        WHERE n.task_id=? AND n.assignment_ref=? AND n.revision=? AND n.status='running'
        AND p.attempt_id=? AND p.engine_session_ref IS ? AND c.channel_id=? AND c.owner_epoch=?
        AND c.role='worker' AND c.revoked_at IS NULL AND (c.expires_at IS NULL OR c.expires_at>?)
        AND (? OR (c.task_id=n.task_id AND c.attempt_id=p.attempt_id AND c.assignment_id=n.assignment_ref
            AND p.owner_epoch=c.owner_epoch AND p.role_id=n.role AND p.step='ready' AND p.status='ready'
            AND n.stage=? AND n.result_json IS NULL)))",
        rusqlite::params![task,assignment,revision,field(w,"attempt_id")?,field(w,"engine_session_ref")?,
            field(w,"channel_id")?,w["owner_epoch"].as_i64(),crate::now(),w["kind"] != "external_job",
            if state == TaskState::Executing { "execution" } else { "review" }],|r|r.get(0))?)
}
pub fn check_mutation_tx(db: &Transaction<'_>, task: &str, assignment: &str) -> CoreResult<()> {
    if let Some(wait) = current_tx(db, task, assignment)? {
        if matches!(wait["status"].as_str(), Some("open" | "ready")) {
            return refuse(match wait["kind"].as_str() {
                Some("command") => "worker_waiting_for_command",
                Some("external_job") => "worker_waiting_for_external_job",
                _ => "worker_waiting_for_answer",
            });
        }
    }
    Ok(())
}
#[derive(Debug, Clone)]
pub struct QuestionForm {
    pub question: String,
    pub options: Vec<Value>,
}

/// Annotate the stored option without changing its label or moving it.
pub fn recommended_options(
    mut options: Vec<Value>,
    recommended: &Value,
    default_to_first: bool,
) -> CoreResult<Vec<Value>> {
    if options.iter().any(|option| option.get("recommended").is_some()) {
        return refuse("question_recommendation_invalid");
    }
    let position = if recommended.is_null() && default_to_first {
        1
    } else {
        recommended.as_u64().ok_or(CoreError::Refused("question_recommendation_invalid"))?
    };
    let option = usize::try_from(position)
        .ok()
        .and_then(|i| i.checked_sub(1))
        .and_then(|i| options.get_mut(i))
        .ok_or(CoreError::Refused("question_recommendation_invalid"))?;
    if option.is_string() {
        *option = json!({"label":option.clone()});
    }
    option
        .as_object_mut()
        .ok_or(CoreError::Refused("invalid_question_form"))?
        .insert("recommended".into(), json!(true));
    Ok(options)
}

pub(super) fn recommended_position(options: &[Value]) -> Option<usize> {
    options.iter().position(|o| o["recommended"] == true).map(|i| i + 1)
}

/// Options with metadata share the persisted JSON array with legacy string labels.
pub fn option_label(option: &Value) -> Option<&str> {
    option.as_str().or_else(|| option["label"].as_str())
}

pub(super) fn valid_question_option(option: &Value, max_label: usize) -> bool {
    let bounded = |s: &str, max| !s.trim().is_empty() && s.chars().count() <= max;
    option_label(option).is_some_and(|s| bounded(s, max_label))
        && option.as_object().is_none_or(|o| {
            o.keys().all(|k| matches!(k.as_str(), "label" | "detail" | "recommended"))
                && o.get("recommended").is_none_or(|value| value == true)
                && o.get("detail")
                    .is_none_or(|d| d.as_str().is_some_and(|s| bounded(s, 1000)))
        })
}

fn labels(options: &[Value]) -> Vec<String> {
    options
        .iter()
        .filter_map(option_label)
        .map(str::to_owned)
        .collect()
}

fn validate_forms(forms: &[QuestionForm]) -> CoreResult<()> {
    if forms.is_empty() || forms.len() > 8 {
        return refuse("invalid_question_batch");
    }
    for f in forms {
        if f.question.trim().is_empty()
            || f.question.chars().count() > 8000
            || f.options.len() < 2
            || f.options.len() > 8
            || f.options
                .iter()
                .any(|o| !valid_question_option(o, if o.is_object() { 1000 } else { 8000 }))
        {
            return refuse("invalid_question_form");
        }
    }
    Ok(())
}
/// A question's identity: its text and its set of options, lowercased with spacing
/// collapsed and trailing punctuation dropped.
fn question_identity(question: &str, options: &[String]) -> (String, Vec<String>) {
    let norm = |s: &str| {
        super::review::normalize_text(s)
            .trim_end_matches(['?', '.', '!', ':', '…', ' '])
            .to_owned()
    };
    let mut options: Vec<String> = options.iter().map(|o| norm(o)).collect();
    options.sort();
    (norm(question), options)
}
/// An earlier question of this task, asked by a coordinator or a worker, that the
/// owner answered and that equals `question` with `options` ([`question_identity`]):
/// its id and the owner's answer. Only answers since the newest reopen or owner
/// message count; a question asked before them may be asked again.
pub fn answered_question_tx(
    db: &rusqlite::Connection,
    task: &str,
    question: &str,
    options: &[String],
) -> CoreResult<Option<(String, String)>> {
    let since = super::review::repeat_window_tx(db, task)?;
    let wanted = question_identity(question, options);
    let rows = db
        .prepare(
            "SELECT q.id,q.text,q.options_json,coalesce(q.answer_text,'') FROM pending_questions q
             WHERE q.task_id=?1 AND q.status='answered' AND (?2=0 OR EXISTS(SELECT 1 FROM runtime_events e
                 WHERE e.task_id=?1 AND e.id>?2 AND e.type='NATIVE_QUESTION_ANSWERED'
                 AND json_extract(e.payload_json,'$.question_id')=q.id))
             ORDER BY q.rowid DESC LIMIT 256",
        )?
        .query_map((task, since), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (id, text, options, answer) in rows {
        let matches = |identity| wanted == identity || substantially_same(&wanted, &identity);
        let options = labels(&serde_json::from_str::<Vec<Value>>(&options).unwrap_or_default());
        if matches(question_identity(&text, &options)) {
            return Ok(Some((id, answer)));
        }
        if let Some(source) = question_source_tx(db, task, &id)? {
            let question = source["question"].as_str().unwrap_or_default();
            let options = source["options"].as_array().map(Vec::as_slice).unwrap_or(&[]);
            if matches(question_identity(question, &labels(options))) {
                return Ok(Some((id.clone(), worker_answer_tx(db, task, &id)?.unwrap_or(answer))));
            }
        }
    }
    Ok(None)
}
fn question_source_tx(db: &Connection, task: &str, id: &str) -> CoreResult<Option<Value>> {
    let source: Option<String> = db.query_row(
        "SELECT payload_json FROM runtime_events WHERE task_id=? AND type='WORKER_QUESTION_SOURCE_RECORDED'
         AND json_extract(payload_json,'$.question_id')=? ORDER BY id DESC LIMIT 1",
        (task, id), |r| r.get(0),
    ).optional()?;
    Ok(source.map(|raw| serde_json::from_str(&raw)).transpose()?)
}

fn worker_answer_tx(db: &Connection, task: &str, id: &str) -> CoreResult<Option<String>> {
    Ok(db.query_row(
        "SELECT json_extract(payload_json,'$.worker_answer') FROM runtime_events
         WHERE task_id=? AND type='NATIVE_QUESTION_ANSWERED'
         AND json_extract(payload_json,'$.question_id')=? ORDER BY id DESC LIMIT 1",
        (task, id), |r| r.get(0),
    ).optional()?.flatten())
}

/// The refusal of a question set whose members the owner already answered: every
/// repeated member with the earlier answer, and `LOOP_BROKEN`. `None` when no member
/// repeats an answered question. The owner is never asked the same question twice.
pub(crate) fn already_answered_tx(
    db: &Transaction<'_>,
    task: &str,
    node: Option<&str>,
    forms: &[QuestionForm],
) -> CoreResult<Option<Value>> {
    let mut answers = Vec::new();
    for f in forms {
        if let Some((id, answer)) = answered_question_tx(db, task, &f.question, &labels(&f.options))? {
            answers.push(json!({"question":f.question,"question_id":id,"answer":answer}));
        }
    }
    if answers.is_empty() {
        return Ok(None);
    }
    for a in &answers {
        let (question, mut options) = (a["question"].as_str().unwrap_or(""), Vec::new());
        if let Some(f) = forms.iter().find(|f| f.question == question) {
            options = labels(&f.options);
            options.sort();
        }
        event_tx(
            db,
            task,
            "LOOP_BROKEN",
            json!({"key":super::review::loop_key("owner_question", node.unwrap_or(""),
                    &format!("{question}\n{}", options.join("\n"))),
                "kind":"owner_question","node":node,"action":"earlier_answer_returned",
                "question_id":a["question_id"],"limits":[]}),
        )?;
    }
    let mut v = json!({"outcome":"refused","error":"question_already_answered","recorded":false,
        "answers":answers,
        "next":"The owner already answered this exact question; nothing was asked again. Continue from the recorded answer above. Ask only a question that is genuinely new."});
    if answers.len() == 1 {
        v["question_id"] = answers[0]["question_id"].clone();
        v["answer"] = answers[0]["answer"].clone();
    }
    Ok(Some(v))
}
/// Channel identity is obtained by the adapter, not accepted as model-selected
/// authority. Recheck its exact task/attempt/epoch and assignment in this transaction.
pub fn request_tx_bound(
    db: &Transaction<'_>,
    task: &str,
    channel: &str,
    key: &str,
    forms: &[QuestionForm],
) -> CoreResult<Value> {
    request_tx_bound_topics(db, task, channel, key, forms, &[])
}
/// `request_tx_bound` with each form's optional short `topic` label (1 to 24
/// characters), kept with the question in the wait record and its question
/// event, where the decision projection and batch question forms read it.
pub fn request_tx_bound_topics(
    db: &Transaction<'_>,
    task: &str,
    channel: &str,
    key: &str,
    forms: &[QuestionForm],
    topics: &[Option<String>],
) -> CoreResult<Value> {
    request_question(db, task, channel, key, forms, topics, None)
}

/// Read only the exact recorded receipt before opening an independent mediation turn.
pub fn question_replay_tx(
    db: &Transaction<'_>, task: &str, channel: &str, key: &str,
    forms: &[QuestionForm], topics: &[Option<String>],
) -> CoreResult<Option<Value>> {
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM runtime_requests WHERE task_id=? AND actor=? AND request_key=?)",
        (task, channel, key), |row| row.get(0),
    )?;
    if !exists {
        return Ok(None);
    }
    request_tx(db, task, channel, key, "ask_question", &question_payload(forms, topics),
        || refuse("question_receipt_missing")).map(Some)
}

pub struct QuestionPresentation<'a> {
    pub forms: &'a [QuestionForm],
    pub topics: &'a [Option<String>],
}

pub fn request_mediated_question_tx(
    db: &Transaction<'_>, task: &str, channel: &str, key: &str,
    source: QuestionPresentation<'_>, owner: QuestionPresentation<'_>,
) -> CoreResult<Value> {
    request_question(db, task, channel, key, source.forms, source.topics, Some(owner))
}

fn question_payload(forms: &[QuestionForm], topics: &[Option<String>]) -> Value {
    // An absent topic keeps the historical request digest.
    json!({"forms":forms.iter().enumerate().map(|(i,f)|{
        let mut v=json!({"question":f.question,"options":f.options});
        if let Some(Some(t))=topics.get(i) {v["topic"]=json!(t);}
        v}).collect::<Vec<_>>()})
}

fn request_question(
    db: &Transaction<'_>, task: &str, channel: &str, key: &str,
    forms: &[QuestionForm], topics: &[Option<String>], owner: Option<QuestionPresentation<'_>>,
) -> CoreResult<Value> {
    validate_forms(forms)?;
    let valid_topics = |forms: &[QuestionForm], topics: &[Option<String>]| {
        topics.len() <= forms.len() && topics.iter().flatten()
            .all(|t| !t.trim().is_empty() && t.chars().count() <= 24)
    };
    if !valid_topics(forms, topics) {
        return refuse("question_topic_invalid");
    }
    let mediated = owner.is_some();
    let (display, display_topics) = match owner {
        Some(owner) => {
            validate_forms(owner.forms)?;
            if !valid_topics(owner.forms, owner.topics)
                || owner.forms.len() != forms.len()
                || owner.forms.iter().zip(forms).any(|(shown, source)| {
                    shown.options.len() != source.options.len()
                        || recommended_position(&shown.options) != recommended_position(&source.options)
                })
            {
                return refuse("worker_question_mediation_invalid");
            }
            (owner.forms, owner.topics)
        }
        None => (forms, topics),
    };
    let topic = |i: usize| display_topics.get(i).cloned().flatten();
    let row:Option<(String,String,Option<String>,i64)>=db.query_row(
        "SELECT n.assignment_ref,p.attempt_id,p.engine_session_ref,c.owner_epoch FROM trusted_channels c
        JOIN delegation_provisioning p ON p.channel_id=c.channel_id AND p.task_id=c.task_id AND p.attempt_id=c.attempt_id
        JOIN runtime_nodes n ON n.task_id=p.task_id AND n.assignment_ref=p.idempotency_key
        JOIN runtime_tasks t ON t.task_id=n.task_id AND t.revision=n.revision
        JOIN task_owners o ON o.task_id=c.task_id AND o.epoch=c.owner_epoch
        WHERE c.task_id=? AND c.channel_id=? AND c.role='worker' AND c.revoked_at IS NULL
        AND (c.expires_at IS NULL OR c.expires_at>?) AND n.status='running' AND t.state IN ('EXECUTING','REVIEWING')",
        (task,channel,crate::now()),|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
    let (assignment, attempt, session, epoch) =
        row.ok_or(CoreError::Refused("stale_worker_authority"))?;
    let payload = question_payload(forms, topics);
    request_tx(db, task, channel, key, "ask_question", &payload, || {
        check_mutation_tx(db, task, &assignment)?;
        // A question the owner already answered is not asked again: the reply
        // carries the earlier answer and no wait is opened.
        let node: Option<String> = db
            .query_row(
                "SELECT node_id FROM runtime_nodes WHERE task_id=? AND assignment_ref=?",
                (task, &assignment),
                |r| r.get(0),
            )
            .optional()?;
        if let Some(mut refused) = already_answered_tx(db, task, node.as_deref(), forms)? {
            refused["complete"] = json!(true);
            refused["status"] = json!("answered");
            return Ok(refused);
        }
        let (state, revision) = domain::task_tx(db, task)?;
        let mut questions = Vec::new();
        for (i, f) in display.iter().enumerate() {
            let id = format!("pq_{}", uuid::Uuid::new_v4().simple());
            db.execute("INSERT INTO pending_questions(id,task_id,assignment_ref,dedup_key,text,options_json,status,created_at)
                VALUES (?,?,?,?,?,?,'open',?)",
                (&id,task,&assignment,format!("{channel}:{key}:{i}"),&f.question,json!(f.options).to_string(),crate::now()))?;
            if mediated {
                event_tx(db, task, "WORKER_QUESTION_SOURCE_RECORDED",
                    json!({"question_id":id,"question":forms[i].question,"options":forms[i].options,
                        "topic":topics.get(i).cloned().flatten()}))?;
            }
            let mut q = json!({"question_id":id,"question":f.question,"options":labels(&f.options)});
            if let Some(position) = recommended_position(&f.options) {
                q["recommended"] = json!(position);
            }
            if let Some(t) = topic(i) {
                q["topic"] = json!(t);
            }
            questions.push(q);
        }
        let mut w = json!({"wait_id":format!("ww_{}",uuid::Uuid::new_v4().simple()),"task_id":task,
            "assignment_ref":assignment,"attempt_id":attempt,"channel_id":channel,"owner_epoch":epoch,
            "engine_session_ref":session,"revision":revision,"created_at":crate::now(),"status":"open",
            "question_id":questions[0]["question_id"],"question":display[0].question,"options":questions[0]["options"]});
        if let Some(position) = questions[0].get("recommended") {
            w["recommended"] = position.clone();
        }
        if forms.len() > 1 {
            w["batch_id"] = json!(format!("qb_{}", uuid::Uuid::new_v4().simple()));
            w["questions"] = json!(questions);
        }
        if session.as_deref().is_none_or(str::is_empty) {
            event_tx(
                db,
                task,
                "USER_QUESTION_REQUESTED",
                json!({"question_id":w["question_id"],"resume_state":state,"questions":questions}),
            )?;
            domain::state_tx(db, task, TaskState::WaitingUser, None)?;
            return Ok(
                json!({"question_id":w["question_id"],"state":"WAITING_USER","complete":true}),
            );
        }
        change_tx(db, &mut w)?;
        Ok(
            json!({"question_id":w["question_id"],"wait_id":w["wait_id"],"status":"waiting_for_answer","complete":true,"questions":questions}),
        )
    })
}
fn question_ids(w: &Value) -> Vec<String> {
    match w["questions"].as_array() {
        Some(q) => q
            .iter()
            .filter_map(|q| q["question_id"].as_str().map(str::to_owned))
            .collect(),
        None => w["question_id"]
            .as_str()
            .map(str::to_owned)
            .into_iter()
            .collect(),
    }
}
pub fn cancel_tx(
    db: &Transaction<'_>,
    task: &str,
    assignment: Option<&str>,
    reason: &str,
    status: &str,
) -> CoreResult<()> {
    for mut w in projection_tx(db, task)? {
        if active(&w) && assignment.is_none_or(|a| w["assignment_ref"] == a) {
            w["status"] = json!(status);
            w["reason"] = json!(reason);
            change_tx(db, &mut w)?;
            for q in question_ids(&w) {
                db.execute(
                    "UPDATE pending_questions SET status='cancelled' WHERE id=? AND status='open'",
                    [q],
                )?;
            }
        }
    }
    Ok(())
}
/// Authority-loss cleanup that survives a refused answer. `answer_tx` cancels a
/// wait whose authority is gone, but a caller that then refuses (desktop
/// `superseded`) rolls that cancellation back with its transaction, leaving a
/// question pending that can never be answered and a wait the driver keeps
/// waiting on. The refusing caller runs this in its own committed transaction.
pub fn cancel_unauthorized_tx(db: &Transaction<'_>, task: &str) -> CoreResult<usize> {
    let mut cancelled = 0;
    for mut w in projection_tx(db, task)? {
        if active(&w) && !valid_tx(db, &w)? {
            w["status"] = json!("cancelled");
            w["reason"] = json!("authority_lost");
            change_tx(db, &mut w)?;
            for q in question_ids(&w) {
                db.execute(
                    "UPDATE pending_questions SET status='cancelled' WHERE id=? AND status='open'",
                    [q],
                )?;
            }
            cancelled += 1;
        }
    }
    Ok(cancelled)
}
/// Closes an interrupted worker wait that can never continue: its native session
/// was lost (`continuation_required`) and its delivery is neither preserved
/// nor bound to a live channel. Retire it while the task executes or reviews so
/// the lost-worker retry and queued messages can proceed. A command outcome
/// remains available through its original receipt.
pub fn cancel_lost_tx(db: &Transaction<'_>, task: &str) -> CoreResult<usize> {
    if !matches!(
        domain::task_tx(db, task)?.0,
        TaskState::Executing | TaskState::Reviewing
    ) {
        return Ok(0);
    }
    let mut cancelled = 0;
    for mut w in projection_tx(db, task)? {
        let lost = w["status"] == "open"
            || (w["status"] == "ready"
                && matches!(w["kind"].as_str(), Some("command" | "external_job")));
        if lost && w["continuation_required"] == true && !valid_tx(db, &w)? {
            w["status"] = json!("cancelled");
            w["reason"] = json!("authority_lost");
            change_tx(db, &mut w)?;
            for q in question_ids(&w) {
                db.execute(
                    "UPDATE pending_questions SET status='cancelled' WHERE id=? AND status='open'",
                    [q],
                )?;
            }
            cancelled += 1;
        }
    }
    Ok(cancelled)
}
/// Exact question answer and wait readiness commit together, including batches.
pub fn answer_tx(
    db: &Transaction<'_>,
    task: &str,
    question: &str,
    text: &str,
    source: &str,
    session: Option<&str>,
) -> CoreResult<bool> {
    answer_selected_tx(db, task, question, text, source, session, None)
}

/// The owner wire adapter has already verified the selected option ID.
pub fn answer_selected_tx(
    db: &Transaction<'_>, task: &str, question: &str, text: &str, source: &str,
    session: Option<&str>, selected: Option<usize>,
) -> CoreResult<bool> {
    if !["text", "elicitation"].contains(&source) || text.trim().is_empty() {
        return refuse("question_answer_invalid");
    }
    let open: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pending_questions WHERE task_id=? AND id=? AND status='open')",
        (task, question),
        |r| r.get(0),
    )?;
    if !open {
        return Ok(false);
    }
    let state = domain::task_tx(db, task)?.0;
    if state == TaskState::Paused {
        return Ok(false);
    }
    let mut wait = projection_tx(db, task)?
        .into_iter()
        .rev()
        .find(|w| question_ids(w).iter().any(|q| q == question));
    if let Some(w) = wait.as_mut() {
        if w["status"] != "open" || !valid_tx(db, w)? {
            if active(w) {
                w["status"] = json!("cancelled");
                w["reason"] = json!("authority_lost");
                change_tx(db, w)?;
            }
            for q in question_ids(w) {
                db.execute(
                    "UPDATE pending_questions SET status='cancelled' WHERE id=? AND status='open'",
                    [q],
                )?;
            }
            return Ok(false);
        }
        if w["kind"] == "access" {
            return Ok(false);
        }
    } else if state.terminal() {
        return Ok(false);
    }
    let node_question: bool = db.query_row(
        "SELECT dedup_key LIKE 'obstacle:%' FROM pending_questions WHERE task_id=? AND id=?",
        (task, question), |r| r.get(0),
    )?;
    if node_question && !super::obstacles::node_question_is_current(db, task, question)? {
        return Ok(false);
    }
    let mut worker_answer = None;
    let mut lift_text = text;
    if let Some(selected) = selected {
      if let Some(original) = question_source_tx(db, task, question)? {
        let raw: String = db.query_row(
            "SELECT options_json FROM pending_questions WHERE task_id=? AND id=?",
            (task, question), |r| r.get(0),
        )?;
        let options: Vec<Value> = serde_json::from_str(&raw)?;
        let shown = options.get(selected).and_then(option_label).ok_or(CoreError::Refused("invalid_question_form"))?;
            let original = option_label(&original["options"][selected])
                .ok_or(CoreError::Refused("invalid_question_form"))?;
            let suffix = text.strip_prefix(shown)
                .ok_or(CoreError::Refused("question_answer_invalid"))?;
            if !suffix.is_empty() && !suffix.starts_with("\n\n") {
                return refuse("question_answer_invalid");
            }
            worker_answer = Some(format!("{original}{suffix}"));
            // Only an explicit owner comment can carry a steering directive here.
            lift_text = suffix.trim_start();
        }
    }
    db.execute("UPDATE pending_questions SET status='answered',answer_text=?,answer_source=?,answered_at=? WHERE id=?",
        (text,source,crate::now(),question))?;
    // The owner's answer is an owner message: an `allow-write: <path>` in it lifts that
    // write protection exactly like the desktop's Remove control (owner store
    // 2026-11-23: the coordinator offered the directive as an answer option, the
    // answer lifted nothing, and the same question was asked again). An invalid or
    // undenied path lifts nothing and never refuses the answer.
    if let Ok(lifted) = super::steering::parse_lifts(lift_text) {
        let held = super::steering::write_denials(db, task)?;
        for path in lifted.iter().filter(|p| held.contains(p)) {
            super::steering::lift_tx(db, task, path, &format!("answer:{question}"))?;
        }
    }
    event_tx(
        db,
        task,
        "NATIVE_QUESTION_ANSWERED",
        {
            let mut payload = json!({"question_id":question,"session_id":session,"answer_source":source});
            if let Some(worker_answer) = worker_answer { payload["worker_answer"] = json!(worker_answer); }
            payload
        },
    )?;
    if node_question {
        event_tx(db, task, "OWNER_DECISION_ANSWERED", json!({"question_id":question,"answer_source":source}))?;
        if state == TaskState::Executing {
            let assignment: String = db.query_row(
                "SELECT assignment_ref FROM pending_questions WHERE task_id=? AND id=?",
                (task, question), |r| r.get(0),
            )?;
            super::obstacles::retry_unblocked_assignment_tx(db, task, Some(&assignment))?;
        }
        return Ok(true);
    }
    if let Some(w) = wait.as_mut() {
        for q in question_ids(w) {
            let answered: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM pending_questions WHERE id=? AND status='answered')",
                [q],
                |r| r.get(0),
            )?;
            if !answered {
                return Ok(true);
            }
        }
        w["status"] = json!("ready");
        w["answer_source"] = json!(source);
        w["answer_session_id"] = json!(session);
        w["answer_ref"] = json!(format!("{}:answer", field(w, "question_id")?));
        change_tx(db, w)?;
        event_tx(
            db,
            task,
            "WORKER_USER_ANSWER_RECEIVED",
            json!({"wait_id":w["wait_id"],"question_id":w["question_id"],
            "assignment_ref":w["assignment_ref"],"answer_source":source}),
        )?;
    } else {
        let saved:Option<String>=db.query_row("SELECT payload_json FROM runtime_events WHERE task_id=? AND type='USER_QUESTION_REQUESTED' ORDER BY id DESC LIMIT 1",
            [task],|r|r.get(0)).optional()?;
        let saved: Value =
            serde_json::from_str(&saved.ok_or(CoreError::Refused("runtime_question_missing"))?)?;
        let members = if saved["questions"].is_array() {
            question_ids(&saved)
        } else {
            vec![field(&saved, "question_id")?.to_owned()]
        };
        if !members.iter().any(|q| q == question) {
            return refuse("runtime_question_mismatch");
        }
        for q in &members {
            let answered: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM pending_questions WHERE id=? AND status='answered')",
                [q],
                |r| r.get(0),
            )?;
            if !answered {
                return Ok(true);
            }
        }
        event_tx(
            db,
            task,
            "USER_ANSWER_RECEIVED",
            json!({"question_id":saved["question_id"],"answer_source":source}),
        )?;
        // A coordinator question ends its engine turn while the task waits for
        // the owner. Persist the relaunch obligation with the answer so the
        // native host can start a fresh coordinator turn after this transaction.
        if saved["coordinator"] == true {
            event_tx(
                db,
                task,
                "NATIVE_COORDINATOR_RELAUNCH_REQUIRED",
                json!({"question_id": question, "resume_state": "PLANNING"}),
            )?;
        }
        super::skill_proposals::record_decision(db, task, &saved, text)?;
        let normalized = text
            .trim()
            .to_lowercase()
            .trim_end_matches(['.', '!'])
            .to_owned();
        // Force-finish keywords belong only to the runtime's own stop question.
        // A coordinator or worker question may legitimately offer "Stop" as an
        // option; its text is an ordinary answer and never cancels the task.
        let runtime_stop = saved["runtime_stop"] == true;
        let force = runtime_stop
            && [
                "/cortex-finish",
                "закрыть как есть",
                "завершить задачу",
                "заверши задачу",
                "закрыть задачу",
                "закрой задачу",
                "finish the task",
                "close the task",
                "close as is",
                "finish now",
                "стоп",
                "остановить",
                "остановить задачу",
                "останови задачу",
                "stop",
                "stop the task",
            ]
            .contains(&normalized.as_str());
        let stop_option = runtime_stop
            && [
                "2",
                "finish",
                "завершить",
                "finish: close the task as is, without certifying unfinished work",
                "завершить: закрыть задачу как есть, без подтверждения незавершённой работы",
            ]
            .contains(&normalized.as_str());
        if members.len() == 1 && (force || stop_option) {
            db.execute(
                "INSERT OR IGNORE INTO task_stopped(task_id,stopped_at) VALUES (?,?)",
                (task, crate::now()),
            )?;
            domain::cancel_task_tx(db, task, "user_force_finished")?;
            event_tx(
                db,
                task,
                "USER_FORCE_FINISHED",
                json!({"question_id":question}),
            )?;
        } else if state == TaskState::WaitingUser {
            let target: TaskState = field(&saved, "resume_state")?
                .parse()
                .map_err(CoreError::Refused)?;
            if !super::allowed(state, target) && target != TaskState::Recovering {
                return refuse("invalid_resume_state");
            }
            domain::state_tx(db, task, target, None)?;
        }
    }
    Ok(true)
}
pub fn claim_tx(
    db: &Transaction<'_>,
    task: &str,
    assignment: &str,
    session: &str,
) -> CoreResult<Option<Value>> {
    let Some(mut w) = current_tx(db, task, assignment)? else {
        return Ok(None);
    };
    if w["status"] != "ready"
        || domain::task_tx(db, task)?.0 == TaskState::Paused
        || w["continuation_required"] == true
    {
        return Ok(None);
    }
    if !valid_tx(db, &w)? || w["engine_session_ref"] != session {
        w["status"] = json!("orphaned");
        w["reason"] = json!("continuation_binding_lost");
        change_tx(db, &mut w)?;
        return Ok(None);
    }
    let answer = if w["kind"] == "command" {
        let result = w["command_outcome"].as_object().ok_or(CoreError::Refused("command_outcome_unknown"))?;
        json!(format!("Cortex continued this assignment after the command you selected. Retained outcome: {}. Inspect retained output if needed; an incomplete or unknown outcome is not a pass. A repeat is a new command, only if safe and needed.", json!(result)))
    } else if w["kind"] == "external_job" {
        let outcome = w["external_job_outcome"].as_object().ok_or(CoreError::Refused("external_job_outcome_unknown"))?;
        json!(format!("Cortex continued this assignment after observing an existing external job. Retained observation: {}. Treat this as the producer’s stated status; verification still requires its own evidence.", json!(outcome)))
    } else if w["kind"] == "access" {
        // Access decisions must be freshly revalidated by the policy provider.
        crate::scheduler::policy::revalidate_access_tx(db, &mut w)?;
        w["access_decision"].clone()
    } else {
        let mut answers = Vec::new();
        for q in question_ids(&w) {
            let a:Option<(String,String)>=db.query_row("SELECT answer_text,answer_source FROM pending_questions WHERE id=? AND status='answered'",
                [&q],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
            let (text, source) = a.ok_or(CoreError::Refused("worker_wait_answer_missing"))?;
            if !["text", "elicitation"].contains(&source.as_str()) {
                return refuse("worker_wait_answer_missing");
            }
            let answer = worker_answer_tx(db, task, &q)?.unwrap_or(text);
            answers.push(json!({"question_id":q,"answer":answer,"answer_ref":format!("{q}:answer")}));
        }
        if answers.len() == 1 {
            answers[0]["answer"].clone()
        } else {
            json!(answers)
        }
    };
    w["status"] = json!("resuming");
    w["delivery_id"] = json!(format!("wc_{}", uuid::Uuid::new_v4().simple()));
    change_tx(db, &mut w)?;
    event_tx(db, task, "WORKER_CONTINUATION_STARTED", w.clone())?;
    Ok(Some(json!({"wait":w,"answer":answer})))
}
pub fn finish_tx(
    db: &Transaction<'_>,
    task: &str,
    wait_id: &str,
    delivery_id: &str,
    failure: Option<&str>,
) -> CoreResult<bool> {
    for mut w in projection_tx(db, task)? {
        if w["wait_id"] == wait_id && w["status"] == "resuming" && w["delivery_id"] == delivery_id {
            w["status"] = json!(if failure.is_some() {
                "orphaned"
            } else {
                "resumed"
            });
            w["failure_kind"] = json!(failure);
            change_tx(db, &mut w)?;
            return Ok(true);
        }
    }
    Ok(false)
}
pub fn recover_deliveries_tx(db: &Transaction<'_>, task: &str) -> CoreResult<()> {
    for mut w in projection_tx(db, task)? {
        if w["status"] == "resuming" {
            w["status"] = json!("orphaned");
            w["reason"] = json!("answer_continuation_unconfirmed");
            change_tx(db, &mut w)?;
        }
    }
    Ok(())
}

fn tokens(text: &str) -> std::collections::BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3)
        .map(str::to_owned)
        .collect()
}
fn jaccard(a: &std::collections::BTreeSet<String>, b: &std::collections::BTreeSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    a.intersection(b).count() as f64 / a.union(b).count() as f64
}
/// Two questions that ask the same thing in other words: high word overlap of the
/// question text, or of the text together with the options.
fn substantially_same(a: &(String, Vec<String>), b: &(String, Vec<String>)) -> bool {
    let (qa, qb) = (tokens(&a.0), tokens(&b.0));
    let all = |q: &std::collections::BTreeSet<String>, o: &[String]| {
        let mut s = q.clone();
        s.extend(o.iter().flat_map(|o| tokens(o)));
        s
    };
    jaccard(&qa, &qb) >= 0.7 || jaccard(&all(&qa, &a.1), &all(&qb, &b.1)) >= 0.6
}
