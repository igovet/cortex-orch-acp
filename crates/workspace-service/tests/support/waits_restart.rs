//! Orchestration waits across a real service restart, read exactly as the Workspace window reads them.
//!
//! A disposable `Service` runs the real runtime pump with no-paid scripted peers (`fake-engine.rs`,
//! scenarios `handoff-restart-*`). While the producer branch A is parked (variant "handoff": the
//! coordinator's handoff turn is held open; variant "outage": a supported host is unreachable and the
//! runtime schedules a recheck), B waits for A and C runs independently. The probe reads the task
//! through the service's own native reads (`tasks.get`, `tasks.page` and `tasks.board`), stops the
//! service, binds a second `Service` on the same store files, reads again, and finally settles the
//! task. Every reply is kept verbatim: set `CORTEX_WAITS_RESTART_EVIDENCE` to a directory and the
//! journey writes `waits-restart-<variant>.json`, which `orchestration-owner-view.test.tsx` renders
//! through the real port and the real Workspace screens.
use super::handoff_pump::{events, node, wait, DIAGNOSTIC};
use super::*;

async fn read(service: &Service, project: &str, operation: &str, payload: Value) -> Result<Value, String> {
    let query = json!({"protocol":{"major":2,"mapping":2},"requestId":format!("waits-{}", operation.replace('.', "-")),
        "projectId":project,"operation":operation,"payload":payload});
    let mut last = String::new();
    for _ in 0..40 {
        match service.native_query(query.clone()).await {
            Ok(reply) => return Ok(reply),
            Err(error) => {
                last = error.to_string();
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        }
    }
    Err(last)
}

/// The waits of the task detail (`tasks.get`).
fn detail_waits(get: &Value) -> Vec<Value> {
    get["data"]["value"]["orchestrationWaits"].as_array().cloned().unwrap_or_default()
}

/// The waits of the same task as the board and the task page carry it (what the window loads first).
fn listed_waits(reply: &Value, card: &str) -> Vec<Value> {
    reply["data"]["value"]["items"]
        .as_array()
        .and_then(|items| items.iter().find(|item| item["taskId"] == card))
        .and_then(|item| item["orchestrationWaits"].as_array().cloned())
        .unwrap_or_default()
}

/// `(node, reason, nextActor, resumeWhen)` of each wait, sorted.
fn keys(waits: &[Value]) -> Vec<(String, String, String, String)> {
    let mut out: Vec<_> = waits
        .iter()
        .map(|w| {
            let text = |field: &str| w[field].as_str().unwrap_or_default().to_owned();
            (text("node"), text("reason"), text("nextActor"), text("resumeWhen"))
        })
        .collect();
    out.sort();
    out
}

async fn snapshot(service: &Service, project: &str, card: &str, phase: &str, log: &mut Vec<Value>) -> Value {
    let get = read(service, project, "tasks.get", json!({"id":card})).await.unwrap_or_else(|e| panic!("tasks.get ({phase}): {e}"));
    let page = read(service, project, "tasks.page", json!({"target":project,"cursor":null,"limit":50}))
        .await
        .unwrap_or_else(|e| panic!("tasks.page ({phase}): {e}"));
    let board = read(service, project, "tasks.board", json!({"id":project})).await.unwrap_or_else(|e| panic!("tasks.board ({phase}): {e}"));
    for (name, reply) in [("tasks.page", &page), ("tasks.board", &board)] {
        let listed = reply["data"]["value"]["items"].as_array().is_some_and(|items| items.iter().any(|item| item["taskId"] == card));
        assert!(listed, "{name} ({phase}) does not list the task {card}: {reply}");
    }
    // The window loads the board and the task pages and never asks for the task detail: the waits it
    // shows are the ones those replies carry, so they must equal the detail's.
    let expected = keys(&detail_waits(&get));
    assert_eq!(keys(&listed_waits(&page, card)), expected, "tasks.page ({phase}) carries other waits than tasks.get");
    assert_eq!(keys(&listed_waits(&board, card)), expected, "tasks.board ({phase}) carries other waits than tasks.get");
    println!(
        "waits-restart [{phase}] get={:?} page={} board={}",
        keys(&detail_waits(&get)),
        listed_waits(&page, card).len(),
        listed_waits(&board, card).len()
    );
    log.push(json!({"phase":phase,"get":get,"page":page,"board":board}));
    get
}

pub(super) async fn run(outage: bool) -> CoreResult<()> {
    let variant = if outage { "outage" } else { "handoff" };
    let fixture = Fixture::new();
    let root = fixture.0.join("project");
    let hold = if outage { "handoff-restart-outage-hold" } else { "handoff-restart-hold" };
    let go = if outage { "handoff-restart-outage-go" } else { "handoff-restart-go" };
    std::fs::write(root.join("scenario.txt"), hold)?;
    // A read-only node may only name scope that already exists.
    std::fs::write(root.join("a.txt"), "seed")?;
    let mut log = Vec::<Value>::new();
    let service = Service::bind_native(fixture.config(), Arc::new(Routes)).await.unwrap();
    let project = service.register(&root, "Waits restart").await.unwrap()["projectId"].as_str().unwrap().to_owned();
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
    let started = service
        .workspace(command(&project, "tasks.start", created["target"].clone(), "start", json!({})))
        .await
        .unwrap();
    let execution = started["target"].as_str().unwrap().to_owned();
    let store = fixture.store();
    let task = wait("runtime task", || {
        store
            .read(|db| {
                Ok(rusqlite::OptionalExtension::optional(db.query_row(
                    "SELECT e.runtime_task_id FROM workspace_tasks w JOIN workspace_executions e USING(execution_id)
                     WHERE w.project_id=? AND w.task_id=?",
                    (&project, &card),
                    |r| r.get::<_, String>(0),
                ))?)
            })
            .unwrap()
    })
    .await;
    *DIAGNOSTIC.lock().unwrap() = Some((root.clone(), task.clone()));

    // A is parked: by the coordinator's open handoff turn, or by a scheduled outage recheck.
    if outage {
        wait("external wait", || events(&store, &task, "EXTERNAL_WAIT_STARTED").pop()).await;
    } else {
        wait("handoff trigger", || events(&store, &task, "HANDOFF_COORDINATOR_REQUIRED").pop()).await;
        let held = root.join(".git/handoff-coordinator-held");
        wait("coordinator handoff turn held open", || held.exists().then_some(())).await;
    }
    let entered = root.join(".git/handoff-c-entered");
    wait("independent branch c running", || {
        if !entered.exists() {
            return None;
        }
        node(&store, &task, "c").and_then(|(status, assignment, _)| (status == "running").then_some(assignment).flatten())
    })
    .await;

    let before = snapshot(&service, &project, &card, "before-restart", &mut log).await;
    let before_waits = detail_waits(&before);
    let parked = if outage {
        ("a".to_owned(), "external_outage".to_owned(), "runtime".to_owned(), "external_recheck".to_owned())
    } else {
        ("a".to_owned(), "handoff".to_owned(), "runtime".to_owned(), "coordinator_handoff".to_owned())
    };
    let dependency = ("b".to_owned(), "dependency:a".to_owned(), "task".to_owned(), "dependency_completed".to_owned());
    assert_eq!(keys(&before_waits), [parked.clone(), dependency.clone()], "waits before the restart: {before_waits:?}");
    let scheduled = before_waits.iter().find(|w| w["node"] == "a").and_then(|w| w["recheckAt"].as_str()).map(str::to_owned);
    if outage {
        let at = scheduled.as_deref().expect("an outage wait carries its scheduled recheck time");
        assert!(at.starts_with("20") && at.contains('T') && at.len() >= 20, "recheckAt is not an RFC 3339 time: {at}");
    } else {
        assert!(scheduled.is_none(), "a handoff wait has no scheduled time: {before_waits:?}");
    }

    // A real service restart: the service stops, every connection ends, and a second service binds
    // the same store files.
    service.stop().await.unwrap();
    runner.await.unwrap().unwrap();
    drop(service);
    let service = Service::bind_native(fixture.config(), Arc::new(Routes)).await.unwrap();
    service.activate(&project).await.unwrap();
    let runner = tokio::spawn(service.clone().serve());

    let fallback_before = !events(&store, &task, "HANDOFF_COORDINATOR_FALLBACK").is_empty();
    let after = snapshot(&service, &project, &card, "after-restart", &mut log).await;
    let after_waits = detail_waits(&after);
    let fallback_after = !events(&store, &task, "HANDOFF_COORDINATOR_FALLBACK").is_empty();
    if outage {
        assert_eq!(after_waits, before_waits, "an outage wait (and its scheduled time) must survive the restart unchanged");
    } else {
        assert!(keys(&after_waits).contains(&dependency), "the dependency wait must survive the restart: {after_waits:?}");
        if !fallback_before && !fallback_after {
            assert_eq!(keys(&after_waits), [parked.clone(), dependency.clone()], "{after_waits:?}");
        }
        // A handoff that had started when the service went down is not replayed: the runtime
        // records its one allowed fallback, and only then does the handoff wait end.
        let fallback = wait("handoff fallback after the restart", || {
            events(&store, &task, "HANDOFF_COORDINATOR_FALLBACK").pop()
        })
        .await;
        assert_eq!(fallback.1["reason"], "handoff_recovered_started", "{}", fallback.1);
        let recovered = snapshot(&service, &project, &card, "after-fallback", &mut log).await;
        let recovered_waits = detail_waits(&recovered);
        assert!(!keys(&recovered_waits).iter().any(|k| k.1 == "handoff"), "the settled handoff is still listed: {recovered_waits:?}");
        assert!(keys(&recovered_waits).contains(&dependency), "{recovered_waits:?}");
    }

    // Release the held peers and let the runtime go on; then settle the task as the owner closes it.
    std::fs::write(root.join("scenario.txt"), go)?;
    wait("independent branch c settles", || {
        node(&store, &task, "c").is_some_and(|(status, _, _)| status != "running" && status != "pending").then_some(())
    })
    .await;
    snapshot(&service, &project, &card, "after-release", &mut log).await;
    // After the restart the runtime continues on its own (the scripted coordinator replans and the
    // fixture work finishes); wait until it parks, then read it again and close it as the owner.
    // The outage variant stays Executing with its recheck scheduled: it is closed with the wait open.
    if !outage {
        wait("runtime parks after the restart", || {
            let state: String = store
                .read(|db| Ok(db.query_row("SELECT state FROM runtime_tasks WHERE task_id=?", [&task], |r| r.get(0))?))
                .unwrap();
            ["WAITING_USER", "COMPLETED", "FAILED", "CANCELLED"].contains(&state.as_str()).then_some(())
        })
        .await;
    }
    let mut closed = Err(std::io::Error::other("not attempted"));
    for attempt in 0..5 {
        let current = snapshot(&service, &project, &card, if attempt == 0 { "after-continuation" } else { "after-continuation-retry" }, &mut log).await;
        let version = current["data"]["value"]["version"].as_str().expect("task version").to_owned();
        closed = service
            .control_execution(json!({"projectId":project,"executionId":execution,"requestId":format!("waits-restart-close-{attempt}"),
                "action":"close_task","confirmed":true,"expectedVersion":version}))
            .await;
        if closed.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    println!("waits-restart close_task -> {closed:?}");
    closed.expect("the owner's close of the task was refused");
    let settled = wait("task settled", || {
        let state: String = store
            .read(|db| Ok(db.query_row("SELECT state FROM runtime_tasks WHERE task_id=?", [&task], |r| r.get(0))?))
            .unwrap();
        ["COMPLETED", "FAILED", "CANCELLED"].contains(&state.as_str()).then_some(state)
    })
    .await;
    let end = snapshot(&service, &project, &card, "after-settlement", &mut log).await;
    assert!(detail_waits(&end).is_empty(), "a settled task still lists waits ({settled}): {:?}", detail_waits(&end));

    if let Ok(dir) = std::env::var("CORTEX_WAITS_RESTART_EVIDENCE") {
        let file = Path::new(&dir).join(format!("waits-restart-{variant}.json"));
        std::fs::write(&file, serde_json::to_vec_pretty(&json!({"variant":variant,"card":card,"project":project,"snapshots":log}))?)?;
        println!("waits-restart evidence: {}", file.display());
    }
    service.stop().await.unwrap();
    runner.await.unwrap().unwrap();
    Ok(())
}
