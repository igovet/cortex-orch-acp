//! Owner-selected release policy and runtime-observed qualification evidence.
use super::domain;
use crate::{CoreResult, error::refuse, ownership::OwnerEpoch};
use rusqlite::{Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const INSTALLED_CASES: [&str; 4] = ["x11-clean", "x11-upgrade", "wayland-clean", "wayland-upgrade"];

pub const PROFILE_ID: &str = "cortex_desktop_deb_v1";
const GATES: [&str; 6] = [
    "package_stamp",
    "generated_contracts",
    "pinned_dependencies",
    "no_paid_suite",
    "archive_build",
    "installed_desktop",
];
const REQUIRED: &str = "RELEASE_QUALIFICATION_REQUIRED";
const STARTED: &str = "RELEASE_QUALIFICATION_STARTED";
const OBSERVED: &str = "RELEASE_QUALIFICATION_OBSERVED";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    CortexDesktopDebV1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    Dev,
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub profile: Profile,
    pub channel: Channel,
}

impl Policy {
    fn gates(self) -> &'static [&'static str] {
        match self.profile {
            Profile::CortexDesktopDebV1 => &GATES,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateOutcome {
    Passed,
    Failed,
    Incomplete,
    NotRun,
}

pub const MAX_RUST_FAILURES: usize = 32;
pub const MAX_FAILURE_LOG_BYTES: usize = 32 * 1024;
pub const RUST_FAILURE_PREFIX: &str = "test-fast: rust-failure ";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RustFailureKind {
    Test,
    Harness,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RustFailure {
    pub kind: RustFailureKind,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
}

impl RustFailure {
    pub fn valid(&self) -> bool {
        fn identifier(value: &str) -> bool {
            value.len() <= 256
                && value.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
                && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"_:.-".contains(&b))
        }
        identifier(&self.name)
            && self.harness.as_deref().is_none_or(|name| {
                self.kind == RustFailureKind::Test && identifier(name)
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FailureLogRef {
    pub id: String,
    pub sha256: String,
    pub size_bytes: usize,
}

impl FailureLogRef {
    pub fn valid_id(id: &str) -> bool {
        sha256(id)
    }

    pub fn valid(&self) -> bool {
        sha256(&self.id) && sha256(&self.sha256) && (1..=MAX_FAILURE_LOG_BYTES).contains(&self.size_bytes)
    }
}

/// Bounded exit and test-stage diagnostics from a trusted gate subprocess.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GateDiagnostic {
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub test_fast_failures: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rust_failures: Vec<RustFailure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_ref: Option<FailureLogRef>,
}

impl GateDiagnostic {
    pub fn valid_for(&self, gate: &str) -> bool {
        self.rust_failures.len() <= MAX_RUST_FAILURES
            && self.rust_failures.iter().all(|failure| gate == "no_paid_suite" && failure.valid())
            && self.log_ref.as_ref().is_none_or(|reference| gate == "no_paid_suite" && reference.valid())
            && self.test_fast_failures.len() <= 40
            && self.test_fast_failures.iter().all(|line| {
                gate == "no_paid_suite" && super::completion::test_fast_failure_line(line)
            })
    }
}

/// A matching stamp is not by itself evidence of the binary's source.
/// Only the trusted producer can create this value; tools cannot submit it.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Observation {
    pub source_digest: String,
    pub archive_sha256: Option<String>,
    pub source_archive_bound: bool,
    pub archive_path: Option<std::path::PathBuf>,
    pub runner_sha256: String,
    pub prior_sha256: String,
    pub fake_peer_sha256: String,
    pub installed_cases: Vec<String>,
    pub gates: BTreeMap<String, GateOutcome>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub gate_diagnostics: BTreeMap<String, GateDiagnostic>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Run {
    revision: i64,
    owner_epoch: i64,
    context: i64,
    intent: i64,
    policy: Policy,
    observation: Observation,
}

pub fn bind_tx(db: &Transaction<'_>, task: &str, policy: Policy) -> CoreResult<()> {
    if policy_for(db, task)?.is_some() {
        return refuse("release_qualification_already_bound");
    }
    super::event_tx(db, task, REQUIRED, serde_json::to_value(policy)?)?;
    Ok(())
}

pub fn policy_for(db: &Connection, task: &str) -> CoreResult<Option<Policy>> {
    latest(db, task, REQUIRED)
}

fn latest<T: serde::de::DeserializeOwned>(db: &Connection, task: &str, kind: &str) -> CoreResult<Option<T>> {
    let raw: Option<String> = db.query_row(
        "SELECT payload_json FROM runtime_events WHERE task_id=? AND type=? ORDER BY id DESC LIMIT 1",
        (task, kind), |row| row.get(0),
    ).optional()?;
    raw.map(|value| serde_json::from_str(&value).map_err(Into::into)).transpose()
}

fn sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Clone)]
pub struct Intent {
    id: i64,
    revision: i64,
    context: i64,
    policy: Policy,
    source: String,
}

fn context(db: &Connection, task: &str) -> CoreResult<i64> {
    Ok(db.query_row("SELECT coalesce(max(id),0) FROM runtime_events WHERE task_id=?
        AND type IN ('PLAN_ACCEPTED','TASK_REOPENED','TASK_OWNER_REACQUIRED','OWNER_TASK_RESOLVED','USER_FORCE_FINISHED')", [task], |r| r.get(0))?)
}

pub fn begin_tx(db: &Transaction<'_>, task: &str, owner: &OwnerEpoch,
    policy: Policy, source: String, request_id: &str,
) -> CoreResult<Intent> {
    crate::ownership::check_tx(db, task, owner)?;
    let (state, revision) = domain::task_tx(db, task)?;
    if revision <= 0 || !matches!(state, crate::TaskState::Reconciling | crate::TaskState::AnswerReady)
        || policy_for(db, task)? != Some(policy) || !sha256(&source)
    {
        return refuse("release_qualification_not_available");
    }
    if db.query_row("SELECT EXISTS(SELECT 1 FROM runtime_events WHERE task_id=? AND type=?
        AND json_extract(payload_json,'$.requestId')=?)", (task, STARTED, request_id), |r| r.get::<_,bool>(0))? {
        return refuse("release_qualification_request_replayed");
    }
    let context = context(db, task)?;
    let id = super::event_tx(db, task, STARTED, json!({"requestId":request_id,"revision":revision,
        "ownerEpoch":owner.epoch,"context":context,"policy":policy,"sourceDigest":source}))?;
    Ok(Intent { id, revision, context, policy, source })
}

fn latest_intent(db: &Connection, task: &str) -> CoreResult<Option<i64>> {
    Ok(db.query_row("SELECT max(id) FROM runtime_events WHERE task_id=? AND type=?", (task, STARTED), |r| r.get(0))?)
}

/// A run cannot survive another start, a replan, a reopen, or an owner change.
pub fn record_tx(db: &Transaction<'_>, task: &str, owner: &OwnerEpoch,
    intent: Intent, observation: Observation,
) -> CoreResult<()> {
    crate::ownership::check_tx(db, task, owner)?;
    let (state, current) = domain::task_tx(db, task)?;
    if !matches!(state, crate::TaskState::Reconciling | crate::TaskState::AnswerReady)
        || current != intent.revision || policy_for(db, task)? != Some(intent.policy)
        || context(db, task)? != intent.context || latest_intent(db, task)? != Some(intent.id)
        || latest::<Run>(db, task, OBSERVED)?.is_some_and(|r| r.intent == intent.id)
    {
        return refuse("release_qualification_binding_changed");
    }
    if observation.source_digest != intent.source
        || observation.archive_sha256.as_deref().is_some_and(|sha| !sha256(sha))
        || (observation.source_archive_bound && (observation.archive_sha256.is_none()
            || observation.archive_path.is_none()
            || ![&observation.prior_sha256, &observation.runner_sha256, &observation.fake_peer_sha256]
                .into_iter().all(|sha| sha256(sha))))
        || (observation.gates.get("installed_desktop") == Some(&GateOutcome::Passed)
            && (observation.installed_cases.len() != 4
                || !INSTALLED_CASES.iter().all(|case| observation.installed_cases.iter().any(|actual| actual == case))))
        || observation.gates.keys().any(|id| !intent.policy.gates().contains(&id.as_str()))
        || observation.gate_diagnostics.iter().any(|(gate, diagnostic)| {
            !matches!(observation.gates.get(gate), Some(GateOutcome::Failed | GateOutcome::Incomplete))
                || !diagnostic.valid_for(gate)
        })
    {
        return refuse("invalid_release_qualification_observation");
    }
    let run = Run { revision: intent.revision, owner_epoch: owner.epoch, context: intent.context,
        intent: intent.id, policy: intent.policy, observation };
    super::event_tx(db, task, OBSERVED, serde_json::to_value(run)?)?;
    Ok(())
}

/// Only typed runtime-owned facts project release qualification. A plan, tool
/// report, synthesis and ordinary/legacy task cannot supply this status.
pub fn status(db: &Connection, task: &str, source: Option<&str>) -> CoreResult<Option<Value>> {
    let Some(policy) = policy_for(db, task)? else { return Ok(None) };
    let run = latest::<Run>(db, task, OBSERVED)?;
    let intent = latest_intent(db, task)?;
    let context = context(db, task)?;
    let (revision, epoch): (i64, Option<i64>) = db.query_row(
        "SELECT t.revision, o.epoch FROM runtime_tasks t LEFT JOIN task_owners o USING(task_id) WHERE t.task_id=?",
        [task], |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let mut reason = match &run {
        None => Some(if intent.is_some() { "checks_required" } else { "not_run" }),
        Some(r) if r.revision != revision || Some(r.owner_epoch) != epoch || r.policy != policy
            || r.context != context || Some(r.intent) != intent => Some("binding_changed"),
        Some(_) if source.is_none() => Some("source_unobservable"),
        Some(r) if Some(r.observation.source_digest.as_str()) != source => Some("source_changed"),
        Some(r) if !r.observation.source_archive_bound => Some("source_archive_unbound"),
        _ => None,
    };
    let binding_current = !matches!(reason, Some("not_run" | "binding_changed" | "source_unobservable" | "source_changed"));
    let mut all_passed = true;
    let gates = policy.gates().iter().map(|id| {
        let outcome = run.as_ref().filter(|_| binding_current)
            .and_then(|r| r.observation.gates.get(*id)).copied().unwrap_or(GateOutcome::NotRun);
        all_passed &= outcome == GateOutcome::Passed;
        json!({"id":id,"status":outcome})
    }).collect::<Vec<_>>();
    if reason.is_none() && !all_passed {
        reason = Some("checks_required");
    }
    let state = match reason {
        None => "qualified",
        Some("not_run") => "pending",
        Some(_) => "blocked",
    };
    let diagnostics = run.as_ref().filter(|_| binding_current)
        .map(|r| &r.observation.gate_diagnostics);
    Ok(Some(json!({"diagnostics":diagnostics,"profile":policy.profile,"channel":policy.channel,"state":state,"reason":reason,
        "checkoutSourceDigest":source,"sourceDigest":run.as_ref().map(|r| &r.observation.source_digest),
        "archiveSha256":run.as_ref().and_then(|r| r.observation.archive_sha256.as_ref()), "gates":gates})))
}

pub fn archive(db: &Connection, task: &str, source: Option<&str>) -> CoreResult<Option<(std::path::PathBuf, String)>> {
    if !status(db, task, source)?.is_some_and(|value| value["state"] == "qualified") {
        return Ok(None);
    }
    let run = latest::<Run>(db, task, OBSERVED)?;
    Ok(run.and_then(|run| run.observation.archive_path.zip(run.observation.archive_sha256)))
}

pub fn draft_status(policy: Policy) -> Value {
    json!({"profile":policy.profile,"channel":policy.channel,"state":"pending","reason":"not_run",
        "checkoutSourceDigest":null,"sourceDigest":null,"archiveSha256":null,
        "gates":policy.gates().iter().map(|id| json!({"id":id,"status":GateOutcome::NotRun})).collect::<Vec<_>>()})
}

pub fn require(db: &Connection, task: &str, source: Option<&str>) -> CoreResult<()> {
    if status(db, task, source)?.is_some_and(|status| status["state"] != "qualified") {
        return refuse("release_qualification_required");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_release_qualification_binds_complete_run_to_exact_task_and_context() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../store/schema.sql")).unwrap();
        let db = db.transaction().unwrap();
        for task in ["release", "ordinary"] {
            db.execute("INSERT INTO tasks VALUES (?,'/project','now')", [task]).unwrap();
            db.execute("INSERT INTO runtime_tasks(task_id,revision,state,goal,created_at,updated_at)
                VALUES (?,1,'RECONCILING','requested work','now','now')", [task]).unwrap();
        }
        let task = "release";
        let owner = crate::ownership::acquire_tx(&db, task, "owner", None).unwrap();
        let policy = Policy { profile: Profile::CortexDesktopDebV1, channel: Channel::Dev };
        let source = "a".repeat(64);
        let alternate = "b".repeat(64);
        let archive_digest = "c".repeat(64);
        let good = || Observation {
            source_digest: source.clone(), archive_sha256: Some(archive_digest.clone()),
            source_archive_bound: true, archive_path: Some("/state/candidate.deb".into()),
            runner_sha256: "d".repeat(64), prior_sha256: "e".repeat(64), fake_peer_sha256: "f".repeat(64),
            gate_diagnostics: BTreeMap::new(),
            installed_cases: INSTALLED_CASES.map(str::to_owned).to_vec(),
            gates: GATES.into_iter().map(|id| (id.to_owned(), GateOutcome::Passed)).collect(),
        };
        assert!(status(&db, "ordinary", Some(&source)).unwrap().is_none());
        require(&db, "ordinary", None).unwrap();
        bind_tx(&db, task, policy).unwrap();
        assert_eq!(require(&db, task, Some(&source)).unwrap_err().code(), "release_qualification_required");
        let begin = |key| begin_tx(&db, task, &owner, policy, source.clone(), key).unwrap();
        let stale = begin("first");
        assert!(begin_tx(&db, task, &owner, policy, source.clone(), "first").is_err());
        let next = begin("next");
        assert!(record_tx(&db, task, &owner, stale, good()).is_err());
        let mut wrong_source = good();
        wrong_source.source_digest = alternate.clone();
        assert!(record_tx(&db, task, &owner, next.clone(), wrong_source).is_err());
        let mut omitted = good();
        omitted.gates.remove("package_stamp");
        record_tx(&db, task, &owner, next.clone(), omitted).unwrap();
        assert!(record_tx(&db, task, &owner, next, good()).is_err());
        assert!(require(&db, task, Some(&source)).is_err());
        let mut failed = good();
        failed.gates.insert("no_paid_suite".into(), GateOutcome::Incomplete);
        record_tx(&db, task, &owner, begin("incomplete"), failed).unwrap();
        assert!(require(&db, task, Some(&source)).is_err());
        let mut wrong_cases = good();
        wrong_cases.installed_cases[0] = "invented".into();
        assert!(record_tx(&db, task, &owner, begin("wrong-cases"), wrong_cases).is_err());
        let mut unbound = good();
        unbound.source_archive_bound = false;
        record_tx(&db, task, &owner, begin("unbound"), unbound).unwrap();
        assert!(require(&db, task, Some(&source)).is_err());
        record_tx(&db, task, &owner, begin("exact"), good()).unwrap();
        require(&db, task, Some(&source)).unwrap();
        assert_eq!(archive(&db, task, Some(&source)).unwrap().unwrap().1, archive_digest);
        assert!(archive(&db, task, Some(&alternate)).unwrap().is_none());
        assert!(require(&db, task, None).is_err());
        super::super::event_tx(&db, task, "TASK_REOPENED", json!({})).unwrap();
        assert!(require(&db, task, Some(&source)).is_err());
        let stale = begin("pre-replan");
        super::super::event_tx(&db, task, "PLAN_ACCEPTED", json!({})).unwrap();
        assert!(record_tx(&db, task, &owner, stale, good()).is_err());
        assert_eq!(policy_for(&db, task).unwrap(), Some(policy));
        record_tx(&db, task, &owner, begin("after-replan"), good()).unwrap();
        super::super::event_tx(&db, task, "USER_FORCE_FINISHED", json!({})).unwrap();
        assert!(require(&db, task, Some(&source)).is_err());
    }
}
