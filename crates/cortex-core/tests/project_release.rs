#[allow(unused_imports)]
mod support;
use cortex_core::{
    lifecycle::{
        self,
        completion::{
            add_review_tx, complete_tx, execution_baseline_tx, record_verification_tx,
            retain_check_tx, EvidenceSnapshot,
        },
        project_release::{
            self as gate, Artifact, Check, CheckObservation, Designation, PolicyDefinition, Source,
        },
    },
    ownership::OwnerEpoch,
    ports::CommandObservation,
    workspace, Store,
};
use serde_json::{json, Value};
use support::Project;

const REF: &str = "refs/heads/main";
const VERIFIED: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const COMMIT: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn setup() -> (Project, Store) {
    let project = Project::new();
    let store = project.open();
    store
        .write(|db| {
            for (id, path) in [
                ("p", project.0.clone()),
                ("other", project.0.join("unrelated")),
            ] {
                db.execute(
                    "INSERT INTO workspace_projects VALUES (?,?,'owner','now',1)",
                    (id, path.to_str().unwrap()),
                )?;
            }
            Ok(())
        })
        .unwrap();
    (project, store)
}

fn definition() -> PolicyDefinition {
    PolicyDefinition {
        reference: REF.into(),
        source_version: "c".repeat(64),
        checks: vec![
            Check {
                repository_id: 10,
                workflow_id: 20,
                job: "Unit tests".into(),
                artifact: None,
            },
            Check {
                repository_id: 10,
                workflow_id: 21,
                job: "Package".into(),
                artifact: Some("package".into()),
            },
        ],
    }
}

fn register(store: &Store, definition: &PolicyDefinition) -> Designation {
    store
        .write(|db| gate::register_tx(db, "p", "owner", definition))
        .unwrap()
}

fn core_payload(
    request: &str,
    operation: &str,
    target: &str,
    version: &str,
    payload: Value,
) -> Value {
    json!({"protocol":{"major":1,"minor":15},"requestId":request,"projectId":"p",
        "actorId":"owner","operation":operation,"target":target,"expectedVersion":version,"ownerEpoch":null,"payload":payload})
}

fn draft(
    store: &Store,
    name: &str,
    designation: Option<&Designation>,
) -> cortex_core::CoreResult<Value> {
    let mut payload = json!({"description":"Ordinary fixture plan for policy enforcement","checkout":{"kind":"main"}});
    if let Some(designation) = designation {
        payload["projectReleaseQualification"] = serde_json::to_value(designation)?;
    }
    Ok(workspace::create_draft(
        store,
        "p",
        "owner",
        &core_payload(name, "tasks.create", "p", "0", payload),
    )?
    .receipt)
}

fn start(store: &Store, name: &str, draft: &Value) -> cortex_core::CoreResult<Value> {
    workspace::start_native(
        store,
        "p",
        "owner",
        &core_payload(
            name,
            "tasks.start",
            draft["target"].as_str().unwrap(),
            draft["entityVersion"].as_str().unwrap(),
            json!({}),
        ),
    )
}

fn evidence(task: &str) -> EvidenceSnapshot {
    EvidenceSnapshot {
        project_digest: Some(VERIFIED.into()),
        head: Some(COMMIT.into()),
        ignored_digest: Some("1".repeat(64)),
        artifacts: [(format!("r_{task}"), "f".repeat(64))].into(),
        ..Default::default()
    }
}

/// Run verification and synthesis through the regular completion APIs. The
/// fixture plan contains only a regular repository check, unrelated to CI.
fn ready(store: &Store, task: &str, owner: &OwnerEpoch) {
    let report = format!("r_{task}");
    let e = evidence(task);
    let argv = [
        "/usr/bin/cmp".to_owned(),
        "/dev/null".to_owned(),
        "/dev/null".to_owned(),
    ];
    store.write(|db| {
        let plan = json!({"tasks":[],"verification":[argv]});
        db.execute("UPDATE runtime_tasks SET state='PLAN_READY',revision=1,plan_json=? WHERE task_id=?",
            (plan.to_string(), task))?;
        lifecycle::event_tx(db, task, "PLAN_ACCEPTED", json!({"revision":1,"plan":plan}))?;
        execution_baseline_tx(db, task, &e)?;
        db.execute("INSERT INTO reports VALUES (?,?,'report','fixture.md','now')", (&report, task))?;
        db.execute("INSERT INTO runtime_nodes VALUES (?,1,'work','worker-explorer','Work','[]','[]','execution','completed',NULL,?)",
            (task, json!({"report_ref":report,"report_digest":e.artifacts[&report],"checks":[]}).to_string()))?;
        add_review_tx(db, task, &e)?;
        retain_check_tx(db, task, owner, "ordinary-check", &argv,
            &CommandObservation { complete:true, exit_code:Some(0), receipt_ref:"ordinary-check".into() }, &e)?;
        record_verification_tx(db, task, &["ordinary-check".into()], &e)?;
        lifecycle::reconciliation::submit_synthesis_tx(db, task,
            &json!({"outcomes":[{"id":"goal","status":"done","evidence":report}],"text":"Fixture result"}))?;
        Ok(())
    }).unwrap();
}

fn started(store: &Store, name: &str, designation: Option<&Designation>) -> (String, OwnerEpoch) {
    let draft = draft(store, &format!("create-{name}"), designation).unwrap();
    let result = start(store, &format!("start-{name}"), &draft).unwrap();
    let task = result["task"].as_str().unwrap().to_owned();
    let owner = OwnerEpoch {
        owner: "owner".into(),
        epoch: 1,
    };
    ready(store, &task, &owner);
    (task, owner)
}

fn positive() -> Vec<CheckObservation> {
    definition()
        .checks
        .into_iter()
        .enumerate()
        .map(|(i, requirement)| CheckObservation {
            repository_id: requirement.repository_id,
            workflow_id: requirement.workflow_id,
            job: requirement.job,
            job_id: 15 + i as u64,
            reference: REF.into(),
            run_id: 31 + i as u64,
            attempt: 1,
            commit: COMMIT.into(),
            artifact: requirement.artifact.map(|name| Artifact {
                id: 85,
                name,
                actions_archive_sha256: "d".repeat(64),
            }),
        })
        .collect()
}

fn begin(
    store: &Store,
    task: &str,
    owner: &OwnerEpoch,
    request: &str,
) -> cortex_core::CoreResult<gate::Intent> {
    store.write(|db| {
        gate::begin_tx(
            db,
            task,
            owner,
            Source {
                commit: COMMIT.into(),
                workspace_digest: VERIFIED.into(),
            },
            request,
        )
    })
}

#[test]
fn registration_is_owner_only_immutable_and_pinned_to_project_and_policy_version() {
    let (_project, store) = setup();
    let first = definition();
    assert_eq!(
        store
            .write(|db| gate::register_tx(db, "p", "model", &first))
            .unwrap_err()
            .code(),
        "unauthorized"
    );
    let designation = register(&store, &first);
    assert_eq!(register(&store, &first), designation);
    assert_eq!(
        store
            .read(|db| gate::validate_designation(db, "other", &designation))
            .unwrap_err()
            .code(),
        "project_release_policy_unavailable"
    );
    let mut weakened = first;
    weakened.checks.pop();
    assert_eq!(
        store
            .write(|db| gate::register_tx(db, "p", "owner", &weakened))
            .unwrap_err()
            .code(),
        "project_release_policy_conflict"
    );
    let old_draft = draft(&store, "old-draft", Some(&designation)).unwrap();
    assert_eq!(
        store
            .read(|db| gate::draft_designation(db, "p", old_draft["target"].as_str().unwrap()))
            .unwrap(),
        Some(designation.clone())
    );

    let (task, owner) = started(&store, "old", Some(&designation));
    let intent = begin(&store, &task, &owner, "original").unwrap();
    store
        .write(|db| gate::record_tx(db, &task, &owner, intent, positive()))
        .unwrap();
    assert_eq!(
        store
            .read(|db| gate::status(db, &task, &evidence(&task)))
            .unwrap()
            .unwrap()["state"],
        "qualified"
    );
    weakened.source_version = "e".repeat(64);
    let replacement = register(&store, &weakened);
    assert_eq!(register(&store, &definition()), designation);
    assert_eq!(
        store
            .read(|db| gate::current_policy(db, "p", REF))
            .unwrap()
            .unwrap()
            .0,
        replacement
    );
    assert_eq!(
        start(&store, "stale-draft", &old_draft).unwrap_err().code(),
        "project_release_policy_stale"
    );
    assert_eq!(
        store
            .read(|db| gate::status(db, &task, &evidence(&task)))
            .unwrap()
            .unwrap()["reason"],
        "policy_stale"
    );
    assert_eq!(
        store
            .write(|db| complete_tx(db, &task, &evidence(&task)))
            .unwrap_err()
            .code(),
        "release_qualification_required"
    );
}

#[test]
fn exact_ci_receipts_are_required_for_completion_and_are_invalidated_on_reopen() {
    let (_project, store) = setup();
    let designation = register(&store, &definition());
    let (normal, _) = started(&store, "normal", None);
    store
        .write(|db| complete_tx(db, &normal, &evidence(&normal)))
        .unwrap();
    let (task, owner) = started(&store, "ci", Some(&designation));
    let e = evidence(&task);
    assert_eq!(
        store
            .write(|db| complete_tx(db, &task, &e))
            .unwrap_err()
            .code(),
        "release_qualification_required"
    );

    let intent = begin(&store, &task, &owner, "partial").unwrap();
    let mut subset = positive();
    subset.pop();
    store
        .write(|db| gate::record_tx(db, &task, &owner, intent.clone(), subset))
        .unwrap();
    assert_eq!(
        store
            .read(|db| gate::status(db, &task, &e))
            .unwrap()
            .unwrap()["reason"],
        "checks_required"
    );
    assert_eq!(
        store
            .write(|db| gate::record_tx(db, &task, &owner, intent, positive()))
            .unwrap_err()
            .code(),
        "project_release_binding_changed"
    );

    let stale = begin(&store, &task, &owner, "before-reopen").unwrap();
    store
        .write(|db| {
            lifecycle::event_tx(
                db,
                &task,
                "TASK_REOPENED",
                json!({"origin":"owner_rework","revision":1}),
            )?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        store
            .write(|db| gate::record_tx(db, &task, &owner, stale, positive()))
            .unwrap_err()
            .code(),
        "project_release_binding_changed"
    );
    assert_eq!(
        begin(&store, &task, &owner, "before-reopen")
            .unwrap_err()
            .code(),
        "project_release_observation_replayed"
    );

    // A separate release has an intact ordinary verification and synthesis context.
    let (fresh, fresh_owner) = started(&store, "fresh", Some(&designation));
    let fresh_evidence = evidence(&fresh);
    let intent = begin(&store, &fresh, &fresh_owner, "fresh").unwrap();
    for (field, wrong) in [
        ("reference", json!("refs/heads/other")),
        ("commit", json!("e".repeat(40))),
        ("runId", json!(0)),
        ("attempt", json!(0)),
        ("jobId", json!(0)),
        ("repositoryId", json!(11)),
        ("workflowId", json!(90)),
        ("artifact", json!(null)),
    ] {
        let mut forged = serde_json::to_value(positive()).unwrap();
        forged[1][field] = wrong;
        let checks: Vec<CheckObservation> = serde_json::from_value(forged).unwrap();
        assert_eq!(
            store
                .write(|db| gate::record_tx(db, &fresh, &fresh_owner, intent.clone(), checks))
                .unwrap_err()
                .code(),
            "invalid_project_release_observation",
            "{field}"
        );
    }
    store
        .write(|db| gate::record_tx(db, &fresh, &fresh_owner, intent, positive()))
        .unwrap();
    let mut dirty = evidence(&fresh);
    dirty.project_digest = Some("0".repeat(64));
    assert_eq!(
        store
            .write(|db| complete_tx(db, &fresh, &dirty))
            .unwrap_err()
            .code(),
        "release_qualification_required"
    );
    store
        .write(|db| complete_tx(db, &fresh, &fresh_evidence))
        .unwrap();
}

#[test]
fn fresh_confirmation_can_roll_back_without_reviving_expired_designations() {
    let (_project, store) = setup();
    let first = definition();
    let mut second = first.clone();
    second.source_version = "e".repeat(64);
    second.checks.pop();
    let confirm = |policy: &PolicyDefinition, expected: Option<&Designation>| {
        store.write(|db| gate::register_confirmed_tx(db, "p", "owner", policy, expected))
    };

    let a = confirm(&first, None).unwrap();
    assert_eq!(confirm(&first, Some(&a)).unwrap(), a);
    let old_draft = draft(&store, "before-rollback", Some(&a)).unwrap();
    let b = confirm(&second, Some(&a)).unwrap();
    assert_eq!(
        confirm(&second, Some(&a)).unwrap_err().code(),
        "project_release_policy_stale"
    );

    let restored = confirm(&first, Some(&b)).unwrap();
    assert_eq!(restored.policy_version, a.policy_version);
    assert_ne!(restored.policy_id, a.policy_id);
    assert_ne!(restored.policy_id, b.policy_id);
    assert_eq!(
        confirm(&first, Some(&b)).unwrap_err().code(),
        "project_release_policy_stale"
    );
    assert_eq!(confirm(&first, Some(&restored)).unwrap(), restored);
    assert_eq!(
        start(&store, "stale-after-rollback", &old_draft)
            .unwrap_err()
            .code(),
        "project_release_policy_stale"
    );
    assert_eq!(
        store
            .read(|db| gate::current_policy(db, "p", REF))
            .unwrap()
            .unwrap()
            .0,
        restored
    );
}
