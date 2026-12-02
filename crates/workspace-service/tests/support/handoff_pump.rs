//! Local handoff through the real runtime pump (`Runtime::serve_handoff`) with disposable,
//! scripted no-paid ACP peers (`fake-engine.rs`, scenarios `handoff-*`). The sessions-level
//! journey in `native_sessions.rs` drives the same tool by hand; only this journey proves what
//! the pump itself does: that a coordinator handoff turn is issued while an independent branch
//! keeps running, and that an interrupted coordinator is recovered without a double assignment.
use super::*;
use rusqlite::OptionalExtension;
use std::collections::BTreeMap;

pub(super) fn events(store: &Store, task: &str, kind: &str) -> Vec<(i64, Value)> {
    store
        .read(|db| {
            let rows = db
                .prepare("SELECT id,payload_json FROM runtime_events WHERE task_id=? AND type=? ORDER BY id")?
                .query_map((task, kind), |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows.into_iter()
                .map(|(id, payload)| Ok((id, serde_json::from_str::<Value>(&payload)?)))
                .collect()
        })
        .unwrap()
}

/// `(status, assignment_ref, role)` of an execution node of the task's current plan revision.
pub(super) fn node(store: &Store, task: &str, node: &str) -> Option<(String, Option<String>, String)> {
    store
        .read(|db| {
            Ok(db
                .query_row(
                    "SELECT n.status,n.assignment_ref,n.role FROM runtime_nodes n JOIN runtime_tasks t USING(task_id)
                     WHERE n.task_id=? AND n.node_id=? AND n.stage='execution' AND n.revision=t.revision",
                    (task, node),
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?)
        })
        .unwrap()
}

fn state(store: &Store, task: &str) -> (String, i64) {
    store
        .read(|db| {
            Ok(db.query_row("SELECT state,revision FROM runtime_tasks WHERE task_id=?", [task], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })?)
        })
        .unwrap()
}

/// Every assignment ever created for A, B and C at one plan revision, in creation order.
fn assignments(store: &Store, task: &str, revision: i64) -> BTreeMap<String, Vec<String>> {
    let mut all = BTreeMap::<String, Vec<String>>::new();
    for (_, payload) in events(store, task, "ASSIGNMENT_CREATED") {
        let name = payload["node"].as_str().unwrap_or_default();
        if ["a", "b", "c"].contains(&name) && payload["revision"].as_i64() == Some(revision) {
            all.entry(name.to_owned())
                .or_default()
                .push(payload["assignment_ref"].as_str().unwrap().to_owned());
        }
    }
    all
}

/// The fixture's project root and the runtime task, for the stall diagnostic only.
pub(super) static DIAGNOSTIC: std::sync::Mutex<Option<(PathBuf, String)>> = std::sync::Mutex::new(None);

fn stalled(what: &str) -> ! {
    let mut tail = String::new();
    if let Some((root, task)) = DIAGNOSTIC.lock().unwrap().clone() {
        let channel = if workspace_protocol::channel::current().is_dev() {
            cortex_core::StoreChannel::Dev
        } else {
            cortex_core::StoreChannel::Release
        };
        if let Ok(store) = Store::open(cortex_core::ProjectKey::new(root, channel).unwrap(), OpenMode::RuntimeValidate) {
            let rows = store
                .read(|db| {
                    Ok(db
                        .prepare("SELECT id,type,substr(payload_json,1,220) FROM runtime_events WHERE task_id=? ORDER BY id DESC LIMIT 45")?
                        .query_map([&task], |r| Ok(format!("{} {} {}", r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?
                        .collect::<rusqlite::Result<Vec<_>>>()?)
                })
                .unwrap_or_default();
            tail = rows.join("\n");
        }
    }
    panic!("handoff pump journey stalled: {what}\nnewest events first:\n{tail}");
}

pub(super) async fn wait<T>(what: &str, mut observe: impl FnMut() -> Option<T>) -> T {
    match tokio::time::timeout(Duration::from_secs(45), async {
        loop {
            if let Some(value) = observe() {
                return value;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    {
        Ok(value) => value,
        Err(_) => stalled(what),
    }
}

/// `interrupt == false`: the coordinator's handoff turn calls `handoff_retry`; A moves from the
/// read-only explorer to the general role at the same plan revision while C keeps its running
/// assignment and B starts only after A's replacement completed.
/// `interrupt == true`: the coordinator's process exits inside the handoff turn. The pump
/// records the one allowed fallback, assigns nothing twice, and the ordinary coordinator
/// recovery takes over.
pub(super) async fn run(interrupt: bool) -> CoreResult<()> {
    let fixture = Fixture::new();
    let root = fixture.0.join("project");
    std::fs::write(
        root.join("scenario.txt"),
        if interrupt { "handoff-interrupt-hold" } else { "handoff-hold" },
    )?;
    // A read-only node may only name scope that already exists.
    std::fs::write(root.join("a.txt"), "seed")?;
    let service = Service::bind_native(fixture.config(), Arc::new(Routes)).await.unwrap();
    let project = service.register(&root, "Handoff").await.unwrap()["projectId"]
        .as_str()
        .unwrap()
        .to_owned();
    service.activate(&project).await.unwrap();
    let runner = tokio::spawn(service.clone().serve());
    let created = service
        .workspace(command(
            &project,
            "tasks.create",
            json!(project),
            "create",
            json!({"description":"Hand the producer to another role","checkout":{"kind":"main"}}),
        ))
        .await
        .unwrap();
    let card = created["target"].as_str().unwrap().to_owned();
    service
        .workspace(command(&project, "tasks.start", created["target"].clone(), "start", json!({})))
        .await
        .unwrap();
    let store = fixture.store();
    let task = wait("runtime task", || {
        store
            .read(|db| {
                Ok(db
                    .query_row(
                        "SELECT e.runtime_task_id FROM workspace_tasks w JOIN workspace_executions e USING(execution_id)
                         WHERE w.project_id=? AND w.task_id=?",
                        (&project, &card),
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?)
            })
            .unwrap()
    })
    .await;
    *DIAGNOSTIC.lock().unwrap() = Some((root.clone(), task.clone()));

    // A failed with `other_role_work`: the runtime asks the coordinator for a scoped handoff.
    let required = wait("handoff trigger", || events(&store, &task, "HANDOFF_COORDINATOR_REQUIRED").pop()).await;
    assert_eq!(required.1["node"], "a", "{}", required.1);
    let a0 = required.1["assignment_ref"].as_str().unwrap().to_owned();
    let revision = required.1["revision"].as_i64().unwrap();
    // The independent branch C is running under its original assignment while the handoff is open.
    let entered = root.join(".git/handoff-c-entered");
    let c0 = wait("independent branch c running", || {
        if !entered.exists() {
            return None;
        }
        node(&store, &task, "c").and_then(|(status, assignment, _)| (status == "running").then_some(assignment).flatten())
    })
    .await;

    if interrupt {
        let fallback = wait("handoff fallback after the interruption", || {
            events(&store, &task, "HANDOFF_COORDINATOR_FALLBACK").pop()
        })
        .await;
        assert_eq!(fallback.1["reason"], "handoff_turn_failed", "{}", fallback.1);
        assert_eq!(fallback.1["node"], "a");
        assert_eq!(fallback.1["assignment_ref"], a0.as_str());
        assert!(root.join(".git/handoff-coordinator-interrupted").exists(), "the coordinator was not interrupted");
        // The independent branch keeps its running assignment while the fallback is recorded.
        let (c_status, c_assignment, _) = node(&store, &task, "c").unwrap();
        assert_eq!((c_status.as_str(), c_assignment.as_deref()), ("running", Some(c0.as_str())));
        // Let C finish; the ordinary coordinator recovery then takes over from the failed producer.
        std::fs::write(root.join("scenario.txt"), "handoff-interrupt-go")?;
        wait("C completes", || {
            node(&store, &task, "c").is_some_and(|(status, _, _)| status == "completed").then_some(())
        })
        .await;
        wait("ordinary recovery after the fallback", || {
            events(&store, &task, "NATIVE_COORDINATOR_CONTINUED").pop()
        })
        .await;
        let handoffs: Vec<_> = events(&store, &task, "ASSIGNMENT_RETRIED")
            .into_iter()
            .filter(|(_, p)| p["handoff"] == true)
            .collect();
        assert!(handoffs.is_empty(), "an interrupted coordinator must not assign anything: {handoffs:?}");
        assert_eq!(events(&store, &task, "HANDOFF_COORDINATOR_FALLBACK").len(), 1);
        let ever = assignments(&store, &task, revision);
        assert_eq!(ever["a"], [a0], "A was assigned twice: {ever:?}");
        assert_eq!(ever["c"], [c0], "C was assigned twice: {ever:?}");
        assert!(!ever.contains_key("b"), "B started without A: {ever:?}");
        service.stop().await.unwrap();
        runner.await.unwrap().unwrap();
        return Ok(());
    }

    let retried = wait("handoff reassignment", || {
        events(&store, &task, "ASSIGNMENT_RETRIED").into_iter().find(|(_, p)| p["handoff"] == true)
    })
    .await;
    assert_eq!(retried.1["node"], "a");
    assert_eq!(retried.1["previous_assignment"], a0.as_str());
    assert_eq!(retried.1["revision"].as_i64(), Some(revision), "the handoff changed the plan revision");
    let (from, to) = (retried.1["from_role"].as_str().unwrap(), retried.1["role"].as_str().unwrap());
    assert!(from.contains("explorer") && to.contains("general") && from != to, "{from} -> {to}");
    assert!(
        events(&store, &task, "HANDOFF_COORDINATOR_FALLBACK").is_empty(),
        "a successful handoff must not record the fallback"
    );
    // The replacement of A completes; B was waiting for it and starts only afterwards.
    let a1 = wait("replacement of A completes", || {
        node(&store, &task, "a").and_then(|(status, assignment, role)| {
            assert!(role.contains("general"), "{role}");
            (status == "completed").then_some(assignment).flatten()
        })
    })
    .await;
    assert_ne!(a1, a0, "the replacement reuses the failed assignment");
    let b0 = wait("B starts after A", || node(&store, &task, "b").and_then(|(_, assignment, _)| assignment)).await;
    let id_of = |kind: &str, assignment: &str| {
        events(&store, &task, kind)
            .into_iter()
            .find(|(_, p)| p["assignment_ref"] == assignment)
            .unwrap_or_else(|| panic!("no {kind} for {assignment}"))
            .0
    };
    assert!(
        id_of("WORKER_COMPLETED", &a1) < id_of("ASSIGNMENT_CREATED", &b0),
        "B was assigned before A's replacement completed"
    );
    // C kept running on its original assignment through the whole handoff; nothing re-queued it.
    let (c_status, c_assignment, _) = node(&store, &task, "c").unwrap();
    assert_eq!((c_status.as_str(), c_assignment.as_deref()), ("running", Some(c0.as_str())));
    // Release C and let every branch settle.
    std::fs::write(root.join("scenario.txt"), "handoff-go")?;
    wait("A, B and C complete", || {
        ["a", "b", "c"]
            .iter()
            .all(|name| node(&store, &task, name).is_some_and(|(status, _, _)| status == "completed"))
            .then_some(())
    })
    .await;
    let ever = assignments(&store, &task, revision);
    assert_eq!(ever["a"], [a0, a1], "{ever:?}");
    assert_eq!(ever["b"], [b0], "{ever:?}");
    assert_eq!(ever["c"], [c0], "{ever:?}");
    let handoffs = events(&store, &task, "ASSIGNMENT_RETRIED").into_iter().filter(|(_, p)| p["handoff"] == true).count();
    assert_eq!(handoffs, 1);
    assert_eq!(state(&store, &task).1, revision, "the plan revision changed");
    service.stop().await.unwrap();
    runner.await.unwrap().unwrap();
    Ok(())
}
