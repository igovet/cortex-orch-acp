mod support;

use cortex_core::{
    lifecycle::{
        self,
        completion::{
            add_review_tx, complete_tx, execution_baseline_tx, record_verification_tx,
            retain_check_tx, EvidenceSnapshot,
        },
        release_qualification::{self as gate, Channel, GateOutcome, Observation, Policy, Profile},
    },
    ownership::OwnerEpoch,
    ports::CommandObservation,
    workspace, Store, TaskState,
};
use serde_json::{json, Value};
use support::Project;

const POLICY: Policy = Policy {
    profile: Profile::CortexDesktopDebV1,
    channel: Channel::Dev,
};
const GATES: [&str; 6] = [
    "package_stamp",
    "generated_contracts",
    "pinned_dependencies",
    "no_paid_suite",
    "archive_build",
    "installed_desktop",
];
const SOURCE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER_SOURCE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const ARCHIVE: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

fn started(store: &Store, key: &str, release: bool) -> (String, OwnerEpoch) {
    let mut payload = json!({"description":"Release qualification regression fixture","checkout":{"kind":"main"}});
    if release {
        payload["releaseQualification"] = serde_json::to_value(POLICY).unwrap();
    }
    let draft = workspace::create_draft(store, "p", "owner", &json!({
        "protocol":{"major":1,"minor":8},"requestId":format!("create-{key}"),"projectId":"p",
        "actorId":"owner","operation":"tasks.create","target":"p","expectedVersion":"0","ownerEpoch":null,
        "payload":payload
    })).unwrap().receipt;
    let start = workspace::start_native(
        store,
        "p",
        "owner",
        &json!({
            "protocol":{"major":1,"minor":8},"requestId":format!("start-{key}"),"projectId":"p",
            "actorId":"owner","operation":"tasks.start","target":draft["target"],
            "expectedVersion":draft["entityVersion"],"ownerEpoch":null,"payload":{}
        }),
    )
    .unwrap();
    let task = start["task"].as_str().unwrap().to_owned();
    let owner = OwnerEpoch {
        owner: "owner".into(),
        epoch: 1,
    };
    let report = format!("r_{task}");
    let evidence = evidence(&task, SOURCE, false);
    let argv = [
        "/usr/bin/cmp".to_owned(),
        "/dev/null".to_owned(),
        "/dev/null".to_owned(),
    ];
    store.write(|db| {
        // Ordinary verification is complete, but the plan deliberately omits the release suite.
        let plan = json!({"tasks":[],"verification":[argv]});
        db.execute("UPDATE runtime_tasks SET state='PLAN_READY',revision=1,plan_json=? WHERE task_id=?",
            (plan.to_string(), &task))?;
        lifecycle::event_tx(db, &task, "PLAN_ACCEPTED", json!({"revision":1,"plan":plan}))?;
        execution_baseline_tx(db, &task, &evidence)?;
        db.execute("INSERT INTO reports VALUES (?,?,'report','fixture.md','now')", (&report, &task))?;
        db.execute("INSERT INTO runtime_nodes VALUES (?,1,'work','worker-explorer','Work','[]','[]','execution','completed',NULL,?)",
            (&task, json!({"report_ref":report,"report_digest":REPORT_DIGEST,"checks":[]}).to_string()))?;
        add_review_tx(db, &task, &evidence)?;
        retain_check_tx(db, &task, &owner, "ordinary-check", &argv,
            &CommandObservation { complete:true, exit_code:Some(0), receipt_ref:"ordinary-check".into() }, &evidence)?;
        record_verification_tx(db, &task, &["ordinary-check".into()], &evidence)?;
        lifecycle::reconciliation::submit_synthesis_tx(db, &task, &json!({"outcomes":[{"id":"goal","status":"done","evidence":report}],"text":"Fixture result"}))?;
        Ok(())
    }).unwrap();
    (task, owner)
}

fn setup() -> (Project, Store) {
    let p = Project::new();
    let store = p.open();
    store
        .write(|db| {
            db.execute(
                "INSERT INTO workspace_projects VALUES ('p',?,'owner','now',1)",
                [p.0.to_str().unwrap()],
            )?;
            Ok(())
        })
        .unwrap();
    (p, store)
}

fn observation(source: &str, bound: bool, outcome: Option<GateOutcome>) -> Observation {
    let mut gates = GATES
        .into_iter()
        .map(|gate| (gate.to_owned(), GateOutcome::Passed))
        .collect::<std::collections::BTreeMap<_, _>>();
    if let Some(outcome) = outcome {
        gates.insert("no_paid_suite".into(), outcome);
    } else {
        gates.remove("no_paid_suite");
    }
    Observation {
        source_digest: source.into(),
        archive_sha256: Some(ARCHIVE.into()),
        source_archive_bound: bound,
        archive_path: Some(std::env::temp_dir().join("cortex-fixture.deb")),
        runner_sha256: "d".repeat(64),
        prior_sha256: "e".repeat(64),
        fake_peer_sha256: "f".repeat(64),
        installed_cases: [
            "x11-clean",
            "x11-upgrade",
            "wayland-clean",
            "wayland-upgrade",
        ]
        .map(String::from)
        .into(),
        gates,
        gate_diagnostics: Default::default(),
    }
}

fn record(
    store: &Store,
    task: &str,
    owner: &OwnerEpoch,
    request: &str,
    candidate: Observation,
) -> cortex_core::CoreResult<()> {
    store.write(|db| {
        let intent = gate::begin_tx(
            db,
            task,
            owner,
            POLICY,
            candidate.source_digest.clone(),
            request,
        )?;
        gate::record_tx(db, task, owner, intent, candidate)
    })
}

const REPORT_DIGEST: &str = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";

fn evidence(task: &str, source: &str, incomplete: bool) -> EvidenceSnapshot {
    EvidenceSnapshot {
        project_digest: Some(source.into()),
        ignored_digest: Some("1".repeat(64)),
        artifacts: [(format!("r_{task}"), REPORT_DIGEST.to_owned())].into(),
        incomplete,
        ..Default::default()
    }
}

fn complete(
    store: &Store,
    task: &str,
    source: &str,
    incomplete: bool,
) -> cortex_core::CoreResult<()> {
    store.write(|db| complete_tx(db, task, &evidence(task, source, incomplete)))
}

fn status(store: &Store, task: &str, source: &str) -> Value {
    store
        .read(|db| gate::status(db, task, Some(source)))
        .unwrap()
        .unwrap()
}

#[test]
fn normal_completion_and_release_completion_use_distinct_authority() {
    let (_project, store) = setup();
    let (normal, _) = started(&store, "normal", false);
    assert_eq!(
        store
            .read(|db| gate::status(db, &normal, Some(SOURCE)))
            .unwrap(),
        None
    );
    complete(&store, &normal, SOURCE, false).unwrap();

    let (release, owner) = started(&store, "release", true);
    assert_eq!(
        store.read(|db| gate::policy_for(db, &release)).unwrap(),
        Some(POLICY)
    );
    assert_eq!(status(&store, &release, SOURCE)["state"], "pending");
    assert_eq!(
        complete(&store, &release, SOURCE, false)
            .unwrap_err()
            .code(),
        "release_qualification_required"
    );
    for (index, (reason, candidate)) in [
        ("checks_required", observation(SOURCE, true, None)),
        (
            "checks_required",
            observation(SOURCE, true, Some(GateOutcome::Failed)),
        ),
        (
            "checks_required",
            observation(SOURCE, true, Some(GateOutcome::Incomplete)),
        ),
        (
            "checks_required",
            observation(SOURCE, true, Some(GateOutcome::NotRun)),
        ),
        (
            "source_changed",
            observation(OTHER_SOURCE, true, Some(GateOutcome::Passed)),
        ),
        (
            "source_archive_unbound",
            observation(SOURCE, false, Some(GateOutcome::Passed)),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        record(
            &store,
            &release,
            &owner,
            &format!("case-{index}"),
            candidate,
        )
        .unwrap();
        assert_eq!(status(&store, &release, SOURCE)["reason"], reason);
        assert_eq!(
            complete(&store, &release, SOURCE, false)
                .unwrap_err()
                .code(),
            "release_qualification_required"
        );
    }

    let mut partial_install = observation(SOURCE, true, Some(GateOutcome::Passed));
    partial_install.installed_cases.pop();
    assert_eq!(
        record(&store, &release, &owner, "partial-install", partial_install)
            .unwrap_err()
            .code(),
        "invalid_release_qualification_observation"
    );
    let mut duplicated_install = observation(SOURCE, true, Some(GateOutcome::Passed));
    duplicated_install.installed_cases[3] = duplicated_install.installed_cases[0].clone();
    assert_eq!(
        record(
            &store,
            &release,
            &owner,
            "duplicated-install",
            duplicated_install
        )
        .unwrap_err()
        .code(),
        "invalid_release_qualification_observation"
    );
    record(
        &store,
        &release,
        &owner,
        "exact",
        observation(SOURCE, true, Some(GateOutcome::Passed)),
    )
    .unwrap();
    assert_eq!(status(&store, &release, SOURCE)["archiveSha256"], ARCHIVE);
    assert_eq!(status(&store, &release, SOURCE)["state"], "qualified");
    assert_eq!(
        complete(&store, &release, SOURCE, true).unwrap_err().code(),
        "release_qualification_required"
    );
    complete(&store, &release, SOURCE, false).unwrap();
    assert_eq!(
        store
            .read(|db| lifecycle::domain::task_tx(db, &release))
            .unwrap()
            .0,
        TaskState::Completed
    );
}

#[test]
fn ordinary_evidence_and_an_old_revision_cannot_supply_the_current_release_receipt() {
    let (_project, store) = setup();
    let (original, owner) = started(&store, "first", true);
    let (another, _) = started(&store, "other", true);
    store
        .write(|db| {
            let forged =
                serde_json::to_value(observation(SOURCE, true, Some(GateOutcome::Passed)))?;
            lifecycle::event_tx(
                db,
                &another,
                "VERIFICATION_PASSED",
                json!({"revision":1,"revision_digest":SOURCE,"releaseQualification":forged}),
            )?;
            lifecycle::event_tx(
                db,
                &another,
                "WORKER_COMPLETED",
                json!({"result":{"releaseQualification":forged}}),
            )?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        complete(&store, &another, SOURCE, false)
            .unwrap_err()
            .code(),
        "release_qualification_required"
    );
    record(
        &store,
        &original,
        &owner,
        "valid",
        observation(SOURCE, true, Some(GateOutcome::Passed)),
    )
    .unwrap();
    assert_eq!(status(&store, &original, SOURCE)["state"], "qualified");
    let in_flight = store
        .write(|db| gate::begin_tx(db, &original, &owner, POLICY, SOURCE.into(), "in-flight"))
        .unwrap();
    assert_eq!(
        complete(&store, &original, SOURCE, false)
            .unwrap_err()
            .code(),
        "release_qualification_required"
    );
    assert_eq!(
        store
            .write(|db| {
                gate::begin_tx(db, &original, &owner, POLICY, SOURCE.into(), "in-flight")?;
                Ok(())
            })
            .unwrap_err()
            .code(),
        "release_qualification_request_replayed"
    );

    // An owner reopen retains the current numeric revision until a fresh plan.
    store
        .write(|db| {
            lifecycle::event_tx(
                db,
                &original,
                "TASK_REOPENED",
                json!({"origin":"owner_rework","revision":1}),
            )?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        status(&store, &original, SOURCE)["reason"],
        "binding_changed"
    );
    assert_eq!(
        store
            .write(|db| gate::record_tx(
                db,
                &original,
                &owner,
                in_flight,
                observation(SOURCE, true, Some(GateOutcome::Passed))
            ))
            .unwrap_err()
            .code(),
        "release_qualification_binding_changed"
    );
    assert_eq!(
        complete(&store, &original, SOURCE, false)
            .unwrap_err()
            .code(),
        "release_qualification_required"
    );

    let after_reopen = store
        .write(|db| gate::begin_tx(db, &original, &owner, POLICY, SOURCE.into(), "after-reopen"))
        .unwrap();
    assert_eq!(
        store
            .write(|db| gate::record_tx(
                db,
                &another,
                &owner,
                after_reopen.clone(),
                observation(SOURCE, true, Some(GateOutcome::Passed))
            ))
            .unwrap_err()
            .code(),
        "release_qualification_binding_changed"
    );
    assert_eq!(
        store
            .write(|db| gate::record_tx(
                db,
                &original,
                &owner,
                after_reopen.clone(),
                observation(OTHER_SOURCE, true, Some(GateOutcome::Passed))
            ))
            .unwrap_err()
            .code(),
        "invalid_release_qualification_observation"
    );
    let candidate = || observation(SOURCE, true, Some(GateOutcome::Passed));
    store
        .write(|db| gate::record_tx(db, &original, &owner, after_reopen.clone(), candidate()))
        .unwrap();
    assert_eq!(
        store
            .write(|db| gate::record_tx(db, &original, &owner, after_reopen, candidate()))
            .unwrap_err()
            .code(),
        "release_qualification_binding_changed"
    );

    store
        .write(|db| {
            db.execute(
                "UPDATE runtime_tasks SET revision=2 WHERE task_id=?",
                [&original],
            )?;
            lifecycle::event_tx(db, &original, "PLAN_ACCEPTED", json!({"revision":2}))?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        status(&store, &original, SOURCE)["reason"],
        "binding_changed"
    );
    assert_eq!(
        complete(&store, &original, SOURCE, false)
            .unwrap_err()
            .code(),
        "release_qualification_required"
    );
}
