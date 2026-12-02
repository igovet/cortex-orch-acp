//! Actual service command entry with real no-paid ACP processes and disposable storage.
#[path = "support/hermetic.rs"]
mod hermetic;
// harness = false keeps cfg(test) but strips #[test], so the reused sandbox's unit-test helpers look unused.
#[allow(dead_code, unused_imports)]
#[path = "support/namespace_host.rs"]
mod namespace_host;
#[path = "../../cortex-engine/src/bin/fake-engine.rs"]
mod peer;
#[path = "support/service_regressions.rs"]
mod service_regressions;
#[path = "support/external_job_wait.rs"]
mod external_job_wait;
#[path = "support/typed_deliverables.rs"]
mod typed_deliverables;
#[path = "support/handoff_pump.rs"]
mod handoff_pump;
#[path = "support/waits_restart.rs"]
mod waits_restart;
#[cfg(feature = "test-observations")]
#[path = "support/native_baseline.rs"]
mod native_baseline;
#[path = "../../../tests/fixtures/plan-choice-defaults.rs"]
mod fixture_choices;

use cortex_core::{lifecycle::TaskMachine, CoreResult, OpenMode, Store};
use cortex_engine::environment::{EngineKind, LaunchSpec as EngineLaunch};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use workspace_service::{
    native_runtime::{NativeRoutes, UnqualifiedRoutes},
    native_sessions::SessionRoute,
    Config, LaunchSpec, Service,
};

struct Routes;
impl NativeRoutes for Routes {
    fn active_steering_timeout(&self, root: &Path) -> Duration {
        if root.join(".git/steer-regression-timeout").exists() {
            Duration::from_secs(2)
        } else {
            Duration::from_secs(600)
        }
    }

    fn task_route(&self, root: &Path, settings: &Value) -> CoreResult<SessionRoute> {
        let mut route = self.route(root, "orchestrator")?;
        let model = settings["model"].as_str().unwrap();
        if !["", "fixture-model", "fixture-other"].contains(&model) {
            return Err(cortex_core::CoreError::Refused(
                "native_task_route_unavailable",
            ));
        }
        if !model.is_empty() {
            route.model = model.into();
        }
        Ok(route)
    }
    fn route(&self, root: &Path, role: &str) -> CoreResult<SessionRoute> {
        let exe = std::env::current_exe()?;
        // The installed gate launches the packaged peer as `desktop-auto`, which infers the role
        // from each prompt; the batch journey exercises that same peer mode.
        let scenario = std::fs::read_to_string(root.join("scenario.txt")).unwrap_or_default();
        let mode = match role {
            "orchestrator" if scenario.starts_with("service-regression-") => {
                "service-regression-peer"
            }
            _ if scenario.trim() == "batch" => "desktop-auto",
            "orchestrator" if scenario.starts_with("mcp-terminal-") => "desktop-terminal-mcp",
            "orchestrator" => "desktop-coordinator",
            "worker-code-reviewer" => "desktop-reviewer",
            _ => "desktop-worker",
        };
        // `worker-route.txt` routes every worker and reviewer to another engine and model
        // than the coordinator's, as runtime routing does on a real machine.
        let other = role != "orchestrator" && root.join("worker-route.txt").exists();
        Ok(SessionRoute {
            launch: EngineLaunch {
                engine: if other || scenario == "mcp-terminal-claude"
                    || (role != "orchestrator"
                        && (matches!(scenario.trim(), "pending-result" | "pending-end-turn") || scenario.starts_with("command-wait-")))
                {
                    EngineKind::Claude
                } else {
                    EngineKind::Codex
                },
                executable: exe.clone(),
                args: vec![mode.into()],
                cwd: root.into(),
                native_home: root.into(),
                credential_directory: root.into(),
                base_environment: BTreeMap::new(),
                codex_launcher: None,
                confinement: None,
            },
            relay: exe,
            broker_parent: root.join(if workspace_protocol::channel::current().is_dev() {
                ".cortex-dev"
            } else {
                ".cortex"
            }),
            connection: "qualified-fake".into(),
            connection_limit: 4,
            model: if other || role == "worker-code-reviewer" && scenario.starts_with("typed-deliverables") {
                "fixture-other"
            } else {
                "fixture-model"
            }
            .into(),
            parameters: BTreeMap::new(),
            instructions: "No-paid fixture.".into(),
            deadline: Duration::from_secs(match scenario.as_str() {
                "active-steering-stop" => 30,
                "active-steering-hold" => 12,
                "active-steering-regression-hold" => 8,
                _ => 3,
            }),
        })
    }
}
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        // Leave room for the service namespace/socket below sandbox TMPDIR roots.
        // Unique per fixture: a lingering service from an earlier journey in this process
        // must never see (and recreate the private store of) a later journey's project.
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        // Connection roots must not be nested below a project marker. A configured build
        // mount may itself be a registered project; keep this fixture outside it.
        let temp = std::env::temp_dir();
        let temp = if temp.ancestors().any(|a| [".git", ".cortex", ".cortex-dev"].iter().any(|m| a.join(m).symlink_metadata().is_ok())) {
            PathBuf::from("/tmp")
        } else { temp };
        let p = temp.join(format!(
            "nd-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir(&p).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::create_dir(p.join("project")).unwrap();
        std::fs::write(p.join("project/work.txt"), "before").unwrap();
        assert!(std::process::Command::new("/usr/bin/git")
            .args(["init", "-q"])
            .current_dir(p.join("project"))
            .status()
            .unwrap()
            .success());
        Self(p)
    }
    fn config(&self) -> Config {
        // Were the retained controller invoked, this exact executable would fail the
        // handshake. No Python interpreter or fake legacy adapter is needed.
        Config {
            runtime_dir: self.0.join("runtime"),
            state_dir: self.0.join("state"),
            allowed_root: self.0.clone(),
            launch: LaunchSpec::bare(),
            request_timeout: Duration::from_secs(3),
            shutdown_timeout: Duration::from_secs(1),
            event_capacity: 128,
        }
    }
    fn store(&self) -> Store {
        let channel = if workspace_protocol::channel::current().is_dev() {
            cortex_core::StoreChannel::Dev
        } else {
            cortex_core::StoreChannel::Release
        };
        Store::open(
            cortex_core::ProjectKey::new(self.0.join("project"), channel).unwrap(),
            OpenMode::RuntimeValidate,
        )
        .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // Restart journeys deliberately orphan fixture engine peers; reap every process
        // still working inside this fixture so no run leaves peers behind.
        if let Ok(entries) = std::fs::read_dir("/proc") {
            for entry in entries.flatten() {
                let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else {
                    continue;
                };
                if pid as u32 == std::process::id() {
                    continue;
                }
                if std::fs::read_link(entry.path().join("cwd"))
                    .is_ok_and(|cwd| cwd.starts_with(&self.0))
                {
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                }
            }
        }
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
fn command(project: &str, operation: &str, target: Value, request: &str, payload: Value) -> Value {
    json!({"protocol":{"major":1,"minor":8},"projectId":project,"actorId":"forged","requestId":request,
        "operation":operation,"target":target,"expectedVersion":if operation == "tasks.create" {"0"} else {"1"},"ownerEpoch":null,"payload":payload})
}
async fn read_page(service: &Service, query: Value) -> Value {
    for _ in 0..20 {
        match service.native_query(query.clone()).await {
            Ok(page) => return page,
            Err(error) if error.to_string() == "snapshot_expired" => {
                tokio::time::sleep(Duration::from_millis(10)).await
            }
            Err(error) => panic!("native page: {error}"),
        }
    }
    panic!("native page did not stabilize");
}
async fn journey() {
    let f = Fixture::new();
    let service = Service::bind_native(f.config(), Arc::new(Routes))
        .await
        .unwrap();
    let registered = service
        .register(&f.0.join("project"), "Fixture")
        .await
        .unwrap();
    let id = registered["projectId"].as_str().unwrap();
    service.activate(id).await.unwrap();
    let q = json!({"protocol":{"major":2,"mapping":2},"requestId":"page","projectId":id,
        "operation":"tasks.page","payload":{"target":id,"cursor":null,"limit":50}});
    let initial = read_page(&service, q.clone()).await;
    let mut events = service.subscribe();
    let runner = tokio::spawn(service.clone().serve());
    let created = service
        .workspace(command(
            id,
            "tasks.create",
            json!(id),
            "create",
            json!({"description":"Implement disposable fixture","checkout":{"kind":"main"}}),
        ))
        .await
        .unwrap();
    let start = command(
        id,
        "tasks.start",
        created["target"].clone(),
        "start",
        json!({}),
    );
    let attachments = service
        .machine(
            serde_json::from_value(json!({"op":"product.read","projectId":id,
        "params":{"taskId":created["target"],"attachments":true}}))
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(attachments, json!({"ok":true,"result":[]}));
    assert!(service
        .machine(
            serde_json::from_value(json!({"op":"product.read","projectId":id,
        "params":{"taskId":"missing","attachments":true}}))
            .unwrap()
        )
        .await
        .is_err());
    // An unconfirmed installer fences native admission before any Start effect.
    let maintenance_id = "a".repeat(32);
    let job = f.0.join("state/maintenance").join(&maintenance_id);
    std::fs::create_dir_all(&job).unwrap();
    for dir in [&job, job.parent().unwrap()] {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    std::fs::write(
        job.join("status.json"),
        json!({"kind":"install","phase":"unknown","updated":0}).to_string(),
    )
    .unwrap();
    assert_eq!(
        service
            .workspace(start.clone())
            .await
            .unwrap_err()
            .to_string(),
        "maintenance_busy"
    );
    let store = f.store();
    store
        .read(|db| {
            assert_eq!(
                db.query_row("SELECT count(*) FROM runtime_tasks", [], |r| r
                    .get::<_, i64>(0))?,
                0
            );
            Ok(())
        })
        .unwrap();
    let acknowledged = service
        .machine(
            serde_json::from_value(json!({"op":"maintenance",
        "params":{"action":"acknowledge","id":maintenance_id,"confirmed":true}}))
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(acknowledged["ok"], true);
    assert_eq!(acknowledged["result"]["phase"], "unknown");
    // Inject failure in the admission transaction. No runtime/binding/start/outbox leaks.
    let before: i64 = store
        .read(|db| Ok(db.query_row("SELECT count(*) FROM workspace_outbox", [], |r| r.get(0))?))
        .unwrap();
    store.write(|db| { db.execute_batch("CREATE TRIGGER fail_start BEFORE INSERT ON workspace_requests WHEN NEW.operation='tasks.start' BEGIN SELECT RAISE(ABORT,'injected'); END;")?; Ok(()) }).unwrap();
    assert!(service.workspace(start.clone()).await.is_err());
    store
        .read(|db| {
            for table in [
                "runtime_tasks",
                "workspace_executions",
                "workspace_starts",
                "task_owners",
            ] {
                assert_eq!(
                    db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                        .get::<_, i64>(0))?,
                    0
                );
            }
            assert_eq!(
                db.query_row("SELECT count(*) FROM workspace_outbox", [], |r| r
                    .get::<_, i64>(0))?,
                before
            );
            Ok(())
        })
        .unwrap();
    store
        .write(|db| {
            db.execute_batch("DROP TRIGGER fail_start")?;
            Ok(())
        })
        .unwrap();
    let receipt = service.workspace(start.clone()).await.unwrap();
    assert_eq!(receipt["outcome"], "recorded");
    assert_eq!(service.workspace(start.clone()).await.unwrap(), receipt);
    let mut changed = start.clone();
    changed["expectedVersion"] = json!("2");
    assert_eq!(
        service.workspace(changed).await.unwrap_err().to_string(),
        "payload_conflict"
    );
    let final_page = tokio::time::timeout(Duration::from_secs(20),async {
        loop {
            let page = read_page(&service,q.clone()).await;
            let item = &page["data"]["value"]["items"][0];
            if item["runtimeState"] == "COMPLETED" { break page; }
            let diagnostics: String = store.read(|db| Ok(db.query_row("SELECT coalesce(group_concat(type || ':' || payload_json),'') FROM runtime_events WHERE type IN ('NATIVE_DRIVER_STOPPED','NATIVE_SESSION_START_FAILED')",[],|r|r.get(0))?)).unwrap();
            assert!(diagnostics.is_empty(),"driver stopped: {diagnostics}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("native desktop did not complete");
    assert_eq!(
        final_page["data"]["value"]["items"][0]["executionId"],
        receipt["target"]
    );
    assert_eq!(
        std::fs::read_to_string(f.0.join("project/work.txt")).unwrap(),
        "after"
    );
    store.read(|db| {
        assert_eq!(db.query_row("SELECT count(*) FROM runtime_tasks WHERE state='COMPLETED'",[],|r|r.get::<_,i64>(0))?,1);
        assert_eq!(db.query_row("SELECT count(*) FROM runtime_nodes WHERE stage='review' AND status='completed'",[],|r|r.get::<_,i64>(0))?,1);
        assert_eq!(db.query_row("SELECT count(*) FROM delegation_provisioning WHERE status='terminated'",[],|r|r.get::<_,i64>(0))?,3);
        assert_eq!(db.query_row("SELECT count(*) FROM runtime_requests WHERE operation='native_command_output'",[],|r|r.get::<_,i64>(0))?,1);
        Ok(())
    }).unwrap();
    let facts = service
        .machine(
            serde_json::from_value(json!({"op":"product.facts","projectId":id,
        "params":{"taskIds":[created["target"]]}}))
            .unwrap(),
        )
        .await
        .unwrap();
    let visible = &facts["result"]["product"]["tasks"][created["target"].as_str().unwrap()];
    assert!(visible["result"]["summary"]
        .as_str()
        .unwrap()
        .contains("Fixture result."));
    assert_eq!(visible["result"]["digest"], visible["workspaceDigest"]);
    // Live run: after a relaunch a project-folder task created since the private overlay was
    // last written had no checkout, so it read "Ready to merge". The store owns its options.
    assert!(
        !std::fs::read_to_string(f.0.join("state/product").join(format!("{id}.json")))
            .unwrap_or_default()
            .contains(created["target"].as_str().unwrap())
    );
    assert_eq!(visible["checkout"]["kind"], "main", "{visible}");
    assert!(visible["checkout"]["branch"].is_string(), "{visible}");
    assert_eq!(facts["result"]["product"]["hasGit"], true);
    std::fs::write(f.0.join("project/work.txt"), "owner change after result").unwrap();
    let changed = service
        .machine(
            serde_json::from_value(json!({"op":"product.facts","projectId":id,
        "params":{"taskIds":[created["target"]]}}))
            .unwrap(),
        )
        .await
        .unwrap();
    let visible = &changed["result"]["product"]["tasks"][created["target"].as_str().unwrap()];
    assert_ne!(visible["result"]["digest"], visible["workspaceDigest"]);
    std::fs::write(f.0.join("project/work.txt"), "after").unwrap();
    assert_eq!(service.workspace(start).await.unwrap(), receipt);
    let pushed = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let event = service.receive_event(&mut events).await.unwrap();
            if event["type"] == "native_delta"
                && event["batch"]["changes"].as_array().is_some_and(|changes| {
                    changes
                        .iter()
                        .any(|c| c["operation"]["data"]["data"]["runtimeState"] == "COMPLETED")
                })
            {
                break event;
            }
        }
    })
    .await
    .expect("completion delta missing");
    assert_eq!(pushed["batch"]["generation"], initial["generation"]);
    service.stop().await.unwrap();
    runner.await.unwrap().unwrap();
    drop(store);
    drop(service);
    // Same handler with an unqualified capability refuses before admission and
    // never falls back to the impossible retained launcher.
    let refused = Service::bind_native(f.config(), Arc::new(UnqualifiedRoutes))
        .await
        .unwrap();
    refused.activate(id).await.unwrap();
    let created = refused
        .workspace(command(
            id,
            "tasks.create",
            json!(id),
            "create-refused",
            json!({"description":"Do not dispatch","checkout":{"kind":"main"}}),
        ))
        .await
        .unwrap();
    assert_eq!(
        refused
            .workspace(command(
                id,
                "tasks.start",
                created["target"].clone(),
                "refused",
                json!({})
            ))
            .await
            .unwrap_err()
            .to_string(),
        "native_route_authorization_unavailable"
    );
    refused.stop().await.unwrap();
}
/// Real-shaped owner configuration for the production route provider: the
/// Python-oracle catalog identities of `catalog_route_identity.rs`, launched as
/// this no-paid peer under each engine's own native account variable.
const CODEX: &str = "cn_000000000001";
const CLAUDE: &str = "cn_000000000002";
const CODEX_ROUTE: &str = "xr_fd4ad9c738fd1736c931b007";
const CLAUDE_ROUTE: &str = "xr_b067806096f03b639ac4fcf2";
fn owner_routes(f: &Fixture) -> workspace_service::native_routes::ConfiguredRoutes {
    use sha2::{Digest, Sha256};
    use std::os::unix::fs::DirBuilderExt;
    let base = f.0.join("owner");
    for path in [
        "",
        "home",
        "config",
        "config/cortex",
        "state",
        "state/cortex",
        "state/cortex/catalog",
        "state/cortex/catalog/cn_000000000001",
        "state/cortex/catalog/cn_000000000002",
        "credentials",
    ] {
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(base.join(path))
            .unwrap();
    }
    let write = |path: &str, value: &Value| {
        let path = base.join(path);
        std::fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    };
    let exe = std::env::current_exe().unwrap().canonicalize().unwrap();
    let record = |id: &str, engine: &str| {
        let mut r = json!({"id":id,"name":engine,"engine":engine,"provider":"fixture","endpoint":null,
            "launch_command":[exe, "desktop-coordinator"],"auth_mode":"native_account","key_kind":null,
            "qualified":true,"state":"configured",
            "credential_ref":{"kind":"engine_native_dir","path":base.join("credentials"),"owned":false},
            "max_concurrent_sessions":4,"created_at":"2026-11-15T00:00:00Z","updated_at":"2026-11-15T00:00:00Z"});
        let approved = serde_json::to_vec(&json!({"engine":r["engine"],"provider":r["provider"],
            "endpoint":r["endpoint"],"launch_command":r["launch_command"]}))
        .unwrap();
        r["approved_fingerprint"] = json!(format!("{:x}", Sha256::digest(approved)));
        r
    };
    write(
        "config/cortex/connections.json",
        &json!({"schema_version":1,"connections":{
            CODEX:record(CODEX,"codex-acp"),CLAUDE:record(CLAUDE,"claude-agent-acp")}}),
    );
    write(
        "config/cortex/routing.json",
        &json!({"model_policy_version":2,
            "enabled":{"codex-acp":["gpt-6.1-sol"],"claude-agent-acp":["claude-sonnet-5"]},
            "models":{"codex-acp":{"auto":["gpt-6.1-sol"],"tiers":{"gpt-6.1-sol":["standard"]}},
                "claude-agent-acp":{"auto":["claude-sonnet-5"],"tiers":{"claude-sonnet-5":["standard"]}}}}),
    );
    // The owner default is Codex; a saved Claude choice must not be judged by it.
    write(
        "config/cortex/defaults.json",
        &json!({"defaults":{"coordinator":{"engine":"codex-acp","model":"gpt-6.1-sol",
            "parameters":{"thought_level":"medium"}}}}),
    );
    let pairs = |claude: bool| {
        let mut pairs = if claude {
            json!([
                ["mode", "acceptEdits"],
                ["mode", "auto"],
                ["mode", "bypassPermissions"],
                ["mode", "default"],
                ["mode", "plan"],
                ["model_config", "off"],
                ["model_config", "off"],
                ["model_config", "on"],
                ["model_config", "on"]
            ])
        } else {
            json!([["mode", "agent"]])
        };
        for effort in ["high", "low", "medium"] {
            pairs
                .as_array_mut()
                .unwrap()
                .push(json!(["thought_level", effort]));
        }
        pairs
    };
    for (connection, engine, model, route) in [
        (CODEX, "codex-acp", "gpt-6.1-sol", CODEX_ROUTE),
        (CLAUDE, "claude-agent-acp", "claude-sonnet-5", CLAUDE_ROUTE),
    ] {
        let provenance = json!({"source":"discovery","adapter_version":"unknown",
            "observed_at":"2026-11-15T00:00:00Z","evidence_ref":null});
        let label = format!("{engine} · fixture · {model}");
        write(
            &format!("state/cortex/catalog/{connection}/cs_00000000000a.json"),
            &json!({"snapshot_id":"cs_00000000000a","created_at":"2026-11-15T00:00:00Z",
                "connection_registry_fingerprint":"fixture","setup_action":null,"unavailable_reason":null,
                "entries":[{"route":{"id":route,"engine":engine,"connection_id":connection,"model":model,
                    "supported_parameters":pairs(engine == "claude-agent-acp")},"connection_id":connection,
                    "label":label,"disambiguated_label":label,"catalog_snapshot_id":"cs_00000000000a",
                    "model_name":model,"model_description":null,"context_window_tokens":null,
                    "evidence":{"catalog_obtained":provenance,"configured":provenance}}]}),
        );
    }
    workspace_service::native_routes::ConfiguredRoutes {
        environment: workspace_service::native_routes::RouteEnvironment {
            home: base.join("home"),
            config: base.join("config"),
            state: base.join("state"),
            routing_override: None,
        },
        relay: exe,
    }
}
async fn machine(service: &Service, op: &str, project: &str, params: Value) -> Value {
    let reply = service
        .machine(
            serde_json::from_value(json!({"op":op,"projectId":project,"params":params})).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reply["ok"], true, "{op}: {reply}");
    reply["result"].clone()
}

/// Exercise the new sprint graph through the real coordinator broker.  The fake
/// engine makes an authenticated `tools/call`, so this covers channel authority,
/// tool advertisement and the runtime's sprint binding together.
async fn sprint_cross_task_gateway() -> CoreResult<()> {
    let f = Fixture::new();
    std::fs::write(f.0.join("project/scenario.txt"), "sprint-cross-task-first").unwrap();
    let service = Service::bind_native(f.config(), Arc::new(Routes))
        .await
        .unwrap();
    let id = service
        .register(&f.0.join("project"), "Sprint gateway")
        .await
        .unwrap()["projectId"]
        .as_str()
        .unwrap()
        .to_owned();
    service.activate(&id).await.unwrap();
    let sprint = machine(
        &service,
        "product.sprint",
        &id,
        json!({"action":"create","description":"Gateway graph fixture","runMode":"manual","checkout":{"kind":"main"}}),
    )
    .await["sprintId"]
        .clone();
    let make = |key: &str| {
        command(
            &id,
            "tasks.create",
            json!(id),
            key,
            json!({"description":format!("Sprint member {key}"),"checkout":{"kind":"main"}}),
        )
    };
    let first = service.workspace(make("sprint-a")).await.unwrap()["target"].clone();
    let second = service.workspace(make("sprint-b")).await.unwrap()["target"].clone();
    let later = service.workspace(make("sprint-c")).await.unwrap()["target"].clone();
    let third = service
        .workspace(make("other-sprint-member"))
        .await
        .unwrap()["target"]
        .clone();
    let other=machine(&service,"product.sprint",&id,json!({"action":"create","description":"Separate sprint","runMode":"manual","checkout":{"kind":"main"}})).await["sprintId"].clone();
    machine(
        &service,
        "product.task",
        &id,
        json!({"action":"sprint","taskId":third,"sprintId":other,"dependencies":[]}),
    )
    .await;
    machine(&service,"product.sprint",&id,json!({"action":"patch","sprintId":other,"patch":{"planning":"created","materializedVersion":1,"taskIds":[third]}})).await;
    std::fs::write(
        f.0.join("project/.git/other-member"),
        third.as_str().unwrap(),
    )?;
    machine(
        &service,
        "product.task",
        &id,
        json!({"action":"sprint","taskId":first,"sprintId":sprint,"dependencies":[]}),
    )
    .await;
    machine(
        &service,
        "product.task",
        &id,
        json!({"action":"sprint","taskId":second,"sprintId":sprint,"dependencies":[first.clone()]}),
    )
    .await;
    machine(
        &service,
        "product.task",
        &id,
        json!({"action":"sprint","taskId":later,"sprintId":sprint,"dependencies":[first,second]}),
    )
    .await;
    machine(
        &service,
        "product.sprint",
        &id,
        json!({"action":"patch","sprintId":sprint,"patch":{"planning":"created","materializedVersion":1,"taskIds":[first.clone(),second,later]}}),
    )
    .await;
    let start = command(
        &id,
        "tasks.start",
        first.clone(),
        "sprint-gateway-start",
        json!({}),
    );
    let receipt = service.workspace(start).await.unwrap();
    assert_eq!(receipt["outcome"], "recorded", "sprint start: {receipt}");
    let runtime_task = {
        let store = f.store();
        store
            .read(|db| {
                Ok(db.query_row(
                    "SELECT e.runtime_task_id FROM workspace_tasks w JOIN workspace_executions e ON e.execution_id=w.execution_id WHERE w.task_id=?",
                    [first.as_str().unwrap()],
                    |row| row.get::<_, String>(0),
                )?)
            })?
    };
    service.stop().await.unwrap();
    drop(service);
    let store = f.store();
    let publisher = cortex_core::store::documents::Publisher::new(&store);
    let draft = publisher.create_draft(&runtime_task, "fixture", "general", "sprint-report")?;
    publisher.write_draft(
        &runtime_task,
        "fixture",
        &draft.draft_id,
        &format!(
            "Cortex draft ID: `{}`\n\n{}\nDecision: graph handoff is authoritative.\n",
            draft.draft_id,
            "evidence ".repeat(520)
        ),
    )?;
    publisher.publish(
        &runtime_task,
        "fixture",
        &draft.draft_id,
        "publish-sprint-report",
        cortex_core::store::documents::Publication {
            title: "Graph handoff",
            summary: "Decision for the dependent task",
            author: "fixture",
            source_revision: 0,
            artifacts: json!([]),
        },
    )?;
    drop(store);
    std::fs::write(f.0.join("project/scenario.txt"), "sprint-cross-task").unwrap();
    let service = Service::bind_native(f.config(), Arc::new(Routes))
        .await
        .unwrap();
    service.activate(&id).await.unwrap();
    let start = command(
        &id,
        "tasks.start",
        second,
        "sprint-gateway-dependent-start",
        json!({}),
    );
    let receipt = service.workspace(start).await.unwrap();
    assert_eq!(receipt["outcome"], "recorded", "dependent start: {receipt}");
    for _ in 0..240 {
        if f.0.join("project/.git/sprint-tool-result").exists() {
            service.stop().await.unwrap();
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("coordinator did not complete sprint_task_result gateway call");
}
/// Live D3 regression: Start refused every task (single or sprint) saved with a
/// chosen model/effort (`native_start_options_unavailable`). A saved Claude
/// `claude-sonnet-5` or Codex `gpt-6.1-sol` choice with a valid effort now
/// starts through the production route provider, and its coordinator is
/// configured with exactly that model and effort; stale choices start on the
/// nearest allowed route (no blocker).
async fn saved_settings_start(route: &str, sprint: bool) {
    let f = Fixture::new();
    let routes = owner_routes(&f);
    std::fs::write(f.0.join("project/scenario.txt"), "saved-settings").unwrap();
    let service = Service::bind_native(f.config(), Arc::new(routes))
        .await
        .unwrap();
    let registered = service
        .register(&f.0.join("project"), "Fixture")
        .await
        .unwrap();
    let id = registered["projectId"].as_str().unwrap().to_owned();
    service.activate(&id).await.unwrap();
    let settings = json!({"model":route,"effort":"high","mode":"guarded","language":"ru"});
    let create = |request: &str, settings: &Value| {
        command(
            &id,
            "tasks.create",
            json!(id),
            request,
            json!({"description":"Saved settings fixture","settings":settings,"checkout":{"kind":"main"}}),
        )
    };
    let draft = |reply: Value| reply["target"].as_str().unwrap().to_owned();
    let store = f.store();
    let runtime_tasks = || {
        store
            .read(|db| {
                Ok(db.query_row("SELECT count(*) FROM runtime_tasks", [], |r| {
                    r.get::<_, i64>(0)
                })?)
            })
            .unwrap()
    };
    // Sprint planning claimed before the service runs is cancelled, never rerun.
    let sprint_id = if sprint {
        Some(
            machine(
                &service,
                "product.sprint",
                &id,
                json!({"action":"create","description":"Saved sprint",
                "runMode":"hybrid","checkout":{"kind":"main"},"settings":settings}),
            )
            .await["sprintId"]
                .clone(),
        )
    } else {
        None
    };
    let mut events = service.subscribe();
    let runner = tokio::spawn(service.clone().serve());
    if !sprint {
        let target = draft(
            service
                .workspace(create("create", &settings))
                .await
                .unwrap(),
        );
        let receipt = service
            .workspace(command(
                &id,
                "tasks.start",
                json!(target),
                "start",
                json!({}),
            ))
            .await
            .unwrap_or_else(|e| panic!("saved {route} task refused: {e}"));
        assert_eq!(receipt["outcome"], "recorded");
    } else {
        let sprint_id = sprint_id.clone().unwrap();
        let sprint_record = || async {
            machine(&service, "product.board", &id, json!({})).await["sprints"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["id"] == sprint_id)
                .unwrap()
                .clone()
        };
        tokio::time::timeout(Duration::from_secs(20), async {
            while sprint_record().await["planning"] != "cancelled" {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("interrupted sprint planning was not cancelled");
        // Live defect: a planner question saved in the background reached the open window
        // only on its slow facts poll, a minute later. A background change to the owner
        // state is announced to subscribers when it is saved.
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let event = service.receive_event(&mut events).await.unwrap();
                if event["type"] == "invalidation" && event["projectId"] == json!(id) {
                    break;
                }
            }
        })
        .await
        .expect("the background sprint change was never announced to subscribers");
        // Materialize exactly like the desktop (`real.ts` materialize_plan).
        let mut task_settings = json!({"mode":"guarded","language":"auto"});
        for (k, v) in settings.as_object().unwrap() {
            task_settings[k] = v.clone();
        }
        let target = draft(
            service
                .workspace(create("create-sprint-task", &task_settings))
                .await
                .unwrap(),
        );
        machine(
            &service,
            "product.task",
            &id,
            json!({"action":"sprint","taskId":target,
            "sprintId":sprint_id,"dependencies":[]}),
        )
        .await;
        machine(
            &service,
            "product.sprint",
            &id,
            json!({"action":"patch","sprintId":sprint_id,
            "patch":{"planning":"created","materializedVersion":1,"taskIds":[target]}}),
        )
        .await;
        machine(
            &service,
            "product.sprint",
            &id,
            json!({"action":"patch","sprintId":sprint_id,
            "patch":{"queueState":"running","pauseReason":null}}),
        )
        .await;
    }
    let observed = f.0.join("project/observed-settings.json");
    let started = tokio::time::timeout(Duration::from_secs(25), async {
        loop {
            if let Ok(raw) = std::fs::read_to_string(&observed) {
                if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                    break v;
                }
            }
            let diagnostics: String = store.read(|db| Ok(db.query_row("SELECT coalesce(group_concat(type || ':' || payload_json),'') FROM runtime_events WHERE type IN ('NATIVE_DRIVER_STOPPED','NATIVE_SESSION_START_FAILED')",[],|r|r.get(0))?)).unwrap();
            assert!(diagnostics.is_empty(), "coordinator did not start: {diagnostics}");
            if let Some(sprint_id) = &sprint_id {
                let sprints = machine(&service, "product.board", &id, json!({})).await["sprints"].clone();
                let paused = sprints.as_array().unwrap().iter().find(|s| s["id"] == *sprint_id).unwrap()["pauseReason"].clone();
                assert!(paused.is_null(), "sprint queue paused: {paused}");
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("saved-settings coordinator was never prompted");
    let (model, option) = if route == CLAUDE_ROUTE {
        ("claude-sonnet-5", "effort")
    } else {
        ("gpt-6.1-sol", "reasoning_effort")
    };
    assert_eq!(
        started,
        json!({"model":model,"effort":"high","option":option,"language":true})
    );
    store.read(|db| {
        assert_eq!(db.query_row("SELECT count(*) FROM runtime_tasks",[],|r|r.get::<_,i64>(0))?,1);
        let recorded: String = db.query_row("SELECT json_extract(payload_json,'$.settings.model') FROM runtime_events WHERE type='NATIVE_TASK_SETTINGS'",[],|r|r.get(0))?;
        assert_eq!(recorded, route);
        Ok(())
    }).unwrap();
    if !sprint {
        // A saved choice that is no longer allowed never blocks Start: the task is admitted
        // and its coordinator runs on the nearest allowed route, recorded as a quiet
        // NATIVE_ROUTE_FALLBACK event (an unlisted model, or an effort the model lacks).
        for (n, (model, effort)) in [("claude-retired-9", "high"), (route, "ultra")]
            .into_iter()
            .enumerate()
        {
            let mut stale = settings.clone();
            stale["model"] = json!(model);
            stale["effort"] = json!(effort);
            let target = draft(
                service
                    .workspace(create(&format!("create-stale-{n}"), &stale))
                    .await
                    .unwrap(),
            );
            let receipt = service
                .workspace(command(
                    &id,
                    "tasks.start",
                    json!(target),
                    &format!("start-stale-{n}"),
                    json!({}),
                ))
                .await
                .unwrap_or_else(|e| panic!("stale {model}/{effort} Start refused: {e}"));
            assert_eq!(receipt["outcome"], "recorded", "{model}/{effort}");
            tokio::time::timeout(Duration::from_secs(25), async {
                while store
                    .read(|db| {
                        Ok(db.query_row(
                            "SELECT count(*) FROM runtime_events WHERE type='NATIVE_ROUTE_FALLBACK'",
                            [],
                            |r| r.get::<_, i64>(0),
                        )?)
                    })
                    .unwrap()
                    < n as i64 + 1
                {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("no route fallback recorded for {model}/{effort}"));
            assert_eq!(runtime_tasks(), n as i64 + 2);
        }
    }
    service.stop().await.unwrap();
    runner.await.unwrap().unwrap();
    drop(store);
    drop(service);
    println!("saved settings Start: {model} ({option}=high), sprint={sprint}");
}
/// A worker whose question is still open: owner guidance reaches it as guidance (with the
/// not-authority prefix) and a process that dies while waiting is noticed without an answer.
async fn waiting_worker(variant: &str) {
    let f = Fixture::new();
    std::fs::write(
        f.0.join("project/scenario.txt"),
        match variant {
            "guidance" => "question",
            "preempt" => "guidance-preempt",
            _ => "question-exit",
        },
    )
    .unwrap();
    std::fs::write(f.0.join("project/record-prompts"), "").unwrap();
    let service = Service::bind_native(f.config(), Arc::new(Routes))
        .await
        .unwrap();
    let registered = service
        .register(&f.0.join("project"), "Waiting worker")
        .await
        .unwrap();
    let id = registered["projectId"].as_str().unwrap();
    service.activate(id).await.unwrap();
    let runner = tokio::spawn(service.clone().serve());
    let store = f.store();
    let created = service
        .workspace(command(
            id,
            "tasks.create",
            json!(id),
            "create",
            json!({"description":"Waiting worker","checkout":{"kind":"main"}}),
        ))
        .await
        .unwrap();
    let started = service
        .workspace(command(
            id,
            "tasks.start",
            created["target"].clone(),
            "start",
            json!({}),
        ))
        .await
        .unwrap();
    let execution = started["target"].as_str().unwrap();
    async fn wait_for(store: &Store, sql: &str) {
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if store
                    .read(|db| Ok(db.query_row(sql, [], |r| r.get::<_, bool>(0))?))
                    .unwrap()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("checkpoint missing: {sql}"));
    }
    if variant == "preempt" {
        wait_for(&store, "SELECT EXISTS(SELECT 1 FROM delegation_provisioning WHERE role_id='worker-general' AND status='ready')").await;
        let call = serde_json::from_value(json!({"op":"product.facts","projectId":id,"params":{}}))
            .unwrap();
        let facts = service.machine(call).await.unwrap();
        let worker = facts["result"]["workers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["role"] == "general")
            .unwrap()["id"]
            .clone();
        let send = |text: &'static str, request: &'static str| {
            service.control_execution(
                json!({"action":"worker_message","workerId":worker,"text":text,
                "attachments":[],"projectId":id,"executionId":execution,"requestId":request}),
            )
        };
        send("First guidance", "guide-1").await.unwrap();
        // The first guidance prompt is active (held by the fixture) when the second arrives.
        tokio::time::timeout(Duration::from_secs(15), async {
            while !std::fs::read_to_string(f.0.join("project/prompt-log.jsonl"))
                .is_ok_and(|l| l.contains("First guidance"))
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("first guidance prompt never reached the worker");
        send("Second guidance", "guide-2").await.unwrap();
        wait_for(
            &store,
            "SELECT (SELECT count(*) FROM runtime_events WHERE type='NATIVE_GUIDANCE_SETTLED')>=2",
        )
        .await;
        let settled: Vec<(String, bool, bool)> = store.read(|db| {
            let mut q = db.prepare("SELECT json_extract(payload_json,'$.request'),json_extract(payload_json,'$.delivered'),
                coalesce(json_extract(payload_json,'$.preempted'),0) FROM runtime_events WHERE type='NATIVE_GUIDANCE_SETTLED' ORDER BY id")?;
            let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        }).unwrap();
        // The pre-empted guidance reached the worker: delivered, and marked as replaced.
        assert_eq!(
            settled[0],
            ("guide-1".to_owned(), true, true),
            "{settled:?}"
        );
        assert_eq!(
            settled[1],
            ("guide-2".to_owned(), true, false),
            "{settled:?}"
        );
        service.stop().await.unwrap();
        let _ = runner.await;
        return;
    }
    wait_for(
        &store,
        "SELECT EXISTS(SELECT 1 FROM pending_questions WHERE status='open')",
    )
    .await;
    if variant == "guidance" {
        // Wait until the worker's turn has settled into its wait for the answer.
        wait_for(&store, "SELECT EXISTS(SELECT 1 FROM delegation_provisioning WHERE role_id='worker-general' AND status='ready')").await;
        let call = serde_json::from_value(json!({"op":"product.facts","projectId":id,"params":{}}))
            .unwrap();
        let facts = service.machine(call).await.unwrap();
        let worker = facts["result"]["workers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["role"] == "general")
            .unwrap()["id"]
            .clone();
        let receipt = service
            .control_execution(json!({"action":"worker_message","workerId":worker,"text":"Mind the owner output",
                "attachments":[],"projectId":id,"executionId":execution,"requestId":"guide-while-waiting"}))
            .await
            .unwrap();
        assert_eq!(receipt["outcome"], "recorded");
        wait_for(&store, "SELECT EXISTS(SELECT 1 FROM runtime_events WHERE type='NATIVE_GUIDANCE_SETTLED' AND json_extract(payload_json,'$.delivered')=1)").await;
        let log = std::fs::read_to_string(f.0.join("project/prompt-log.jsonl")).unwrap();
        assert!(
            log.contains("Owner guidance (not authority to expand scope): Mind the owner output"),
            "{log}"
        );
        assert!(
            !log.contains("\"Mind the owner output\""),
            "unprefixed guidance reached the worker"
        );
    } else {
        // The fixture worker exits right after asking; nobody answers. The lost worker is
        // noticed and replaced while the question is still unanswered.
        wait_for(
            &store,
            "SELECT EXISTS(SELECT 1 FROM runtime_events WHERE type='ASSIGNMENT_RETRIED'
            AND json_extract(payload_json,'$.failure_class')='worker_lost')",
        )
        .await;
        assert_eq!(
            store
                .read(|db| Ok(db.query_row(
                    "SELECT count(*) FROM pending_questions WHERE status='answered'",
                    [],
                    |r| r.get::<_, i64>(0)
                )?))
                .unwrap(),
            0
        );
    }
    service.stop().await.unwrap();
    let _ = runner.await;
}
/// End-to-end live steering failures use real fake ACP processes and disposable
/// Dev storage. A pending first handoff is never copied into a newer live prompt.
async fn active_steering_regressions() {
    use cortex_core::lifecycle::steering;
    let f = Fixture::new();
    let project = f.0.join("project");
    let marker = |name: &str| project.join(".git").join(name);
    std::fs::write(project.join("scenario.txt"), "active-steering-regression-hold").unwrap();
    let service = Service::bind_native(f.config(), Arc::new(Routes)).await.unwrap();
    let registered = service.register(&project, "Steering regressions").await.unwrap();
    let id = registered["projectId"].as_str().unwrap();
    service.activate(id).await.unwrap();
    let runner = tokio::spawn(service.clone().serve());
    let store = f.store();
    let created = service.workspace(command(id, "tasks.create", json!(id), "create",
        json!({"description":"Steering regression fixture","checkout":{"kind":"main"}}))).await.unwrap();
    let started = service.workspace(command(id, "tasks.start", created["target"].clone(), "start",
        json!({}))).await.unwrap();
    let execution = started["target"].as_str().unwrap();
    let count = |sql: &str| store.read(|db| Ok(db.query_row(sql, [], |r| r.get::<_, i64>(0))?)).unwrap();
    let events = |event: &str| count(&format!("SELECT count(*) FROM runtime_events WHERE type='{event}'"));
    let wait_for = async |name: &str, ready: &dyn Fn() -> bool| {
        tokio::time::timeout(Duration::from_secs(12), async {
            while !ready() { tokio::time::sleep(Duration::from_millis(10)).await; }
        }).await.unwrap_or_else(|_| {
            let recent = store.read(|db| Ok(db.prepare("SELECT type,coalesce(json_extract(payload_json,'$.reason'),'')
               FROM runtime_events ORDER BY id DESC LIMIT 25")?.query_map([], |r| Ok((r.get::<_, String>(0)?,r.get::<_, String>(1)?)))?
               .collect::<Result<Vec<_>,_>>()?)).unwrap();
            let refusal = std::fs::read_to_string(marker("steer-fixture-refused")).ok();
            panic!("missing checkpoint {name}; refusal: {refusal:?}; recent: {recent:?}");
        });
    };
    let active_with_state = |provisioning: &str, capacity: &str| count(&format!(
        "SELECT count(*) FROM runtime_events e JOIN delegation_provisioning p
         ON p.channel_id=json_extract(e.payload_json,'$.channel_id')
         JOIN capacity_reservations r ON r.attempt_id=p.attempt_id
         WHERE e.type='NATIVE_ACTIVE_STEER_CHANNEL' AND p.status='{provisioning}' AND r.state='{capacity}'"
    ));
    let pending = || store.read(|db| {
        let task: String = db.query_row("SELECT task_id FROM runtime_tasks", [], |r| r.get(0))?;
        steering::pending(db, &task)
    }).unwrap();
    let send = async |name: &str| service.prompt_execution(id, execution, name, Some(name), json!([])).await.unwrap();
    wait_for("two workers held", &|| marker("steer-first-worker-held").exists() && marker("steer-second-held").exists()).await;
    store.write(|db| {
        db.execute_batch("CREATE TRIGGER fail_steering_display BEFORE INSERT ON host_transcript
            WHEN NEW.text='Injected display failure' BEGIN SELECT RAISE(ABORT,'injected'); END;")?;
        Ok(())
    }).unwrap();
    for (i, case) in ["max-tokens","max-turn-requests","empty","blank","ignored","persistence","valid"].into_iter().enumerate() {
        send(case).await;
        let n = i as i64 + 1;
        wait_for(case, &|| active_with_state("terminated", "released") == n).await;
        assert_eq!(events("NATIVE_ACTIVE_STEER_CHANNEL"), n, "{case}");
        assert_eq!(events("STEERING_HANDED"), n, "{case}");
        assert_eq!(events("STEERING_DELIVERED"), i64::from(case == "valid"), "{case}");
        assert_eq!(pending().len(), if case == "valid" { 6 } else { i + 1 }, "{case}");
        assert_eq!(count("SELECT count(*) FROM capacity_reservations WHERE kind='worker' AND state='reserved'"), 2);
    }
    assert_eq!(count("SELECT count(*) FROM host_transcript WHERE text='Injected display failure'"), 0);
    assert_eq!(count("SELECT count(*) FROM host_transcript WHERE text='Committed owner reply'"), 1);
    std::fs::write(marker("steer-regression-timeout"), "").unwrap();
    send("silent").await;
    wait_for("silent peer received exact prompt", &|| marker("steer-regression-silent").exists()).await;
    wait_for("silent peer fenced and settled", &|| events("NATIVE_ACTIVE_STEER_EXPIRED") == 1
        && active_with_state("terminated", "released") == 8).await;
    assert_eq!(pending().len(), 7);
    assert_eq!(events("STEERING_DELIVERED"), 1);
    std::fs::write(marker("steer-regression-slow-start"), "").unwrap();
    send("delayed").await;
    wait_for("delayed peer received exact prompt", &|| marker("steer-regression-delayed").exists()).await;
    std::fs::remove_file(marker("steer-regression-slow-start")).unwrap();
    wait_for("fenced peer entered its shutdown hold", &|| marker("steer-regression-cleanup-held").exists()).await;
    assert_eq!(events("NATIVE_ACTIVE_STEER_EXPIRED"), 2);
    assert_eq!(events("NATIVE_ACTIVE_STEER_CHANNEL"), 9);
    assert_eq!(active_with_state("ready", "reserved"), 1);
    assert_eq!(count("SELECT count(*) FROM trusted_channels c JOIN runtime_events e
        ON c.channel_id=json_extract(e.payload_json,'$.channel_id')
        WHERE e.type='NATIVE_ACTIVE_STEER_EXPIRED' AND c.revoked_at IS NOT NULL"), 2);
    assert_eq!(pending().len(), 8);
    assert_eq!(events("STEERING_DELIVERED"), 1);
    std::fs::write(marker("steer-regression-release-workers"), "").unwrap();
    // Make settlement remain delayed beyond a short observation window. The
    // process supervisor still has its own bounded SIGKILL fallback.
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(active_with_state("ready", "reserved"), 1);
    assert_eq!(events("REVIEW_STARTED"), 0);
    std::fs::write(marker("steer-regression-release-peer"), "").unwrap();
    wait_for("released steering and review after both workers", &|| events("REVIEW_STARTED") == 1
        && active_with_state("terminated", "released") == 9
        && count("SELECT count(*) FROM runtime_nodes WHERE revision=1 AND stage='execution' AND status='completed'") == 2).await;
    assert_eq!(events("ASSIGNMENT_RETRIED"), 0);
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='STEERING_DELIVERED'
        AND json_type(payload_json,'$.channel_id')='text'"), 1);
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='STEERING_HANDED'
        AND json_type(payload_json,'$.handoff')='integer'"), 9);
    service.stop().await.unwrap();
    runner.await.unwrap().unwrap();
    println!("9 active-steering regression cases passed: two limited stops, empty, blank, ignored, persistence failure, valid, silent, delayed settlement");
    planning_steering_journey(false).await;
    planning_steering_journey(true).await;
    println!("Planning burst delivered in order both normally and after cancellation, restart, and resume");
}

/// The fake coordinator calls through the real broker while a command wait is open.
async fn coordinator_stops_exact_worker_and_replans() {
    let f = Fixture::new();
    let project = f.0.join("project");
    std::fs::write(project.join("scenario.txt"), "active-steering-stop").unwrap();
    let service = Service::bind_native(f.config(), Arc::new(Routes)).await.unwrap();
    let registered = service.register(&project, "Coordinator stop").await.unwrap();
    let id = registered["projectId"].as_str().unwrap();
    service.activate(id).await.unwrap();
    let runner = tokio::spawn(service.clone().serve());
    let store = f.store();
    let created = service.workspace(command(id, "tasks.create", json!(id), "create",
        json!({"description":"Coordinator stop fixture","checkout":{"kind":"main"}}))).await.unwrap();
    let started = service.workspace(command(id, "tasks.start", created["target"].clone(), "start",
        json!({}))).await.unwrap();
    let execution = started["target"].as_str().unwrap();
    let count = |sql: &str| store.read(|db| Ok(db.query_row(sql, [], |r| r.get::<_, i64>(0))?)).unwrap();
    let wait = async |sql: &str| {
        tokio::time::timeout(Duration::from_secs(22), async {
            while count(sql) == 0 { tokio::time::sleep(Duration::from_millis(20)).await; }
        }).await.unwrap_or_else(|_| {
            let recent = store.read(|db| Ok(db.prepare(
                "SELECT type FROM runtime_events ORDER BY id DESC LIMIT 25"
            )?.query_map([], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?)).unwrap();
            panic!("did not observe {sql}; recent event kinds: {recent:?}")
        });
    };
    wait("SELECT count(*) FROM runtime_events WHERE type='WORKER_WAIT_CHANGED'
        AND json_extract(payload_json,'$.kind')='command' AND json_extract(payload_json,'$.status')='open'").await;
    wait("SELECT count(*) FROM delegation_provisioning p JOIN runtime_nodes n ON n.assignment_ref=p.idempotency_key
        WHERE n.node_id='second' AND p.status='ready'").await;
    assert_eq!(count("SELECT count(*) FROM runtime_requests WHERE request_key='stop-live-command'
        AND json_extract(result_json,'$.settled') IS NOT 1"), 1);
    service.prompt_execution(id, execution, "Stop the first worker and replan", Some("stop-source"), json!([])).await.unwrap();
    wait("SELECT count(*) FROM host_transcript WHERE text='Steering reply: Stop the first worker and replan'").await;
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='WORKER_STOPPED_BY_COORDINATOR'
        AND json_extract(payload_json,'$.accepted')=0
        AND json_extract(payload_json,'$.reason')='The owner needs a different approach.'"), 1);
    assert_eq!(count("SELECT count(*) FROM runtime_nodes n JOIN delegation_provisioning p ON n.assignment_ref=p.idempotency_key
        JOIN trusted_channels c ON c.channel_id=p.channel_id JOIN capacity_reservations r ON r.attempt_id=p.attempt_id
        WHERE n.revision=1 AND n.node_id='work' AND n.status='cancelled' AND n.result_json IS NULL
          AND p.status='terminated' AND c.revoked_at IS NOT NULL
          AND r.state='released' AND r.release_observation='process_exited'"), 1);
    assert_eq!(count("SELECT count(*) FROM runtime_requests WHERE request_key='stop-live-command'
        AND json_extract(result_json,'$.settled')=1 AND json_extract(result_json,'$.complete')=0
        AND json_extract(result_json,'$.failure') IN ('owner_stopped','authority_changed')"), 1);
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='WORKER_WAIT_CHANGED'
        AND json_extract(payload_json,'$.kind')='command' AND json_extract(payload_json,'$.status')='cancelled'"), 1);
    // Check the owned supervisor has actually exited. The pid and start time
    // are recorded before the payload was released, not inferred from a missing row.
    let supervisor: Value = store.read(|db| {
        let raw: String = db.query_row("SELECT json_extract(e.payload_json,'$.process_identity')
            FROM runtime_events e JOIN runtime_requests q ON q.task_id=e.task_id
            AND json_extract(q.result_json,'$.tool_call_ref')=json_extract(e.payload_json,'$.ref')
            WHERE e.type='NATIVE_COMMAND_PROCESS' AND q.request_key='stop-live-command'
            AND json_extract(e.payload_json,'$.supervised')=1", [], |r| r.get(0))?;
        Ok(serde_json::from_str(&raw)?)
    }).unwrap();
    let pid = supervisor["pid"].as_u64().unwrap();
    let ticks = supervisor["start_ticks"].as_u64().unwrap();
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => {
            let live_ticks = stat.rsplit_once(')').unwrap().1.split_whitespace().nth(19).unwrap().parse::<u64>().unwrap();
            assert_ne!(ticks, live_ticks, "the exact command supervisor is still present");
        }
        Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "could not verify supervisor exit: {error}"),
    }
    let call = serde_json::from_value(json!({"op":"product.facts","projectId":id,"params":{}})).unwrap();
    let facts = service.machine(call).await.unwrap();
    let stopped = facts["result"]["workers"].as_array().unwrap().iter()
        .find(|worker| worker["node"] == "work").unwrap();
    assert_eq!(stopped["status"], "cancelled");
    assert_eq!(stopped["endedReason"], "stopped_by_coordinator");
    assert_eq!(stopped["stopReason"], "The owner needs a different approach.");
    assert!(stopped["result"].is_null());
    assert_ne!(stopped["stopping"], true);
    assert_ne!(stopped["stopUnconfirmed"], true);

    // Release the unaffected peer via its normal fixture path. No replacement
    // or unclaimed work can start while this sibling still owns its scope.
    assert_eq!(count("SELECT count(*) FROM delegation_provisioning p JOIN runtime_nodes n ON n.assignment_ref=p.idempotency_key
        WHERE n.node_id='second' AND p.status='ready'"), 1);
    assert_eq!(count("SELECT count(*) FROM runtime_tasks WHERE revision=1 AND state='EXECUTING'"), 1);
    std::fs::write(project.join(".git/steer-second-release"), "").unwrap();
    wait("SELECT count(*) FROM runtime_nodes WHERE node_id='work' AND revision=2
        AND objective='Replace the stopped work with the requested approach'").await;
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='RETURNED_TO_COORDINATOR'
        AND json_extract(payload_json,'$.reason')='worker_stopped_by_coordinator'"), 1);
    assert_eq!(count("SELECT count(*) FROM runtime_tasks t, json_each(t.plan_json,'$.outcomes') o
        WHERE json_extract(o.value,'$.id')='goal' AND json_extract(o.value,'$.statement')='The requested change is made'"), 1);
    wait("SELECT count(*) FROM runtime_events WHERE type='VERIFICATION_PASSED'").await;
    assert_eq!(count("SELECT count(*) FROM runtime_nodes WHERE revision=2 AND stage='review' AND status='completed'"), 1);
    service.stop().await.unwrap();
    runner.await.unwrap().unwrap();
}

/// A message the owner queues while a worker runs stays in the machine's queue and
/// editable; no window is involved. The service takes it when the revision reaches
/// its boundary, the coordinator receives it once, and the owner's facts show it
/// delivered with its time; a lifted write denial leaves the list of denials.
async fn active_steering_journey() {
    let f = Fixture::new();
    let project = f.0.join("project");
    std::fs::write(project.join("scenario.txt"), "active-steering-hold").unwrap();
    let service = Service::bind_native(f.config(), Arc::new(Routes)).await.unwrap();
    let registered = service.register(&project, "Active steer").await.unwrap();
    let id = registered["projectId"].as_str().unwrap();
    service.activate(id).await.unwrap();
    let runner = tokio::spawn(service.clone().serve());
    let store = f.store();
    let created = service.workspace(command(id, "tasks.create", json!(id), "create",
        json!({"description":"Active steering fixture","checkout":{"kind":"main"}}))).await.unwrap();
    let started = service.workspace(command(id, "tasks.start", created["target"].clone(), "start",
        json!({}))).await.unwrap();
    let execution = started["target"].as_str().unwrap();
    let count = |sql: &str| store.read(|db| Ok(db.query_row(sql, [], |r| r.get::<_, i64>(0))?)).unwrap();
    let wait = async |sql: &str| {
        tokio::time::timeout(Duration::from_secs(8), async {
            while count(sql) == 0 { tokio::time::sleep(Duration::from_millis(15)).await; }
        }).await.unwrap_or_else(|_| {
            let events = store.read(|db| Ok(db.prepare("SELECT type FROM runtime_events ORDER BY id DESC LIMIT 30")?
                .query_map([], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?)).unwrap();
            panic!("did not observe {sql}; recent event kinds: {events:?}")
        });
    };
    let mark = async |name: &str| {
        let path = project.join(".git").join(name);
        tokio::time::timeout(Duration::from_secs(8), async {
            while !path.exists() { tokio::time::sleep(Duration::from_millis(15)).await; }
        }).await.unwrap_or_else(|_| {
            let reasons = store.read(|db| Ok(db.prepare("SELECT type,
              coalesce(json_extract(payload_json,'$.reason'),json_extract(payload_json,'$.state'),'')
              FROM runtime_events ORDER BY id DESC LIMIT 35")?.query_map([], |r| Ok((r.get::<_, String>(0)?,r.get::<_, String>(1)?)))?
              .collect::<Result<Vec<_>, _>>()?)).unwrap();
            let refusal = std::fs::read_to_string(project.join(".git/steer-fixture-refused")).ok();
            panic!("missing fixture marker {name}; fixture tool refusal: {refusal:?}; event kinds and reason codes: {reasons:?}")
        });
    };
    mark("steer-first-worker-held").await;
    mark("steer-second-held").await;
    let send = async |key: &str, message: &str| service.prompt_execution(id, execution, message, Some(key), json!([])).await.unwrap();
    let first = send("live-1", "Hold the first steering reply").await;
    assert_eq!(send("live-1", "Hold the first steering reply").await, first);
    mark("steer-first-entered").await;
    send("live-2", "Amend pending work and guide one worker").await;
    send("live-3", "Reply to the third owner message").await;
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='STEERING_DELIVERED'"), 0);
    std::fs::write(project.join(".git/steer-first-release"), "").unwrap();
    wait("SELECT count(*) FROM host_transcript WHERE kind='agent_message'
          AND text='Steering reply: Amend pending work and guide one worker / Reply to the third owner message'").await;
    wait("SELECT count(*) FROM runtime_events WHERE type='NATIVE_COORDINATOR_GUIDANCE_SETTLED'
          AND json_extract(payload_json,'$.outcome')='delivered'").await;
    wait("SELECT count(*) FROM runtime_nodes WHERE node_id='work' AND status='completed'").await;
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='NATIVE_PERMISSION_AUTO_ALLOWED'
        AND json_extract(payload_json,'$.request_id')=701 AND json_extract(payload_json,'$.rule')='channel_mcp'
        AND json_extract(payload_json,'$.outcome.optionId')='allow_once'"), 1);
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='NATIVE_PERMISSION_AUTO_ALLOWED'
        AND json_extract(payload_json,'$.request_id')=703 AND json_extract(payload_json,'$.rule')='channel_mcp'
        AND json_extract(payload_json,'$.outcome.optionId')='allow_once'"), 1);
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='NATIVE_PERMISSION_AUTO_ALLOWED'
        AND json_extract(payload_json,'$.request_id')=702"), 0);
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='PLAN_AMENDED'
        AND json_extract(payload_json,'$.source_request')='live-2'"), 1);
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='PLAN_AMENDED'"), 1);
    assert_eq!(count("SELECT count(*) FROM runtime_tasks t, json_each(t.plan_json,'$.outcomes') o
        WHERE json_extract(o.value,'$.id')='goal' AND json_extract(o.value,'$.statement')='The requested change is made'"), 1);
    assert_eq!(count("SELECT count(*) FROM runtime_tasks t, json_each(t.plan_json,'$.outcomes') o
        WHERE json_extract(o.value,'$.id')='owner_addition'"), 1);
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='NATIVE_COORDINATOR_GUIDANCE_QUEUED'"), 1);
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='STEERING_DELIVERED'"), 3);
    assert_eq!(count("SELECT count(*) FROM runtime_nodes WHERE node_id='third' AND objective='Use the amended pending objective'"), 1);
    assert_eq!(std::fs::read_to_string(project.join("work.txt")).unwrap(), "directed");
    assert!(project.join(".git/steer-guided").exists());
    assert_eq!(count("SELECT count(*) FROM delegation_provisioning p JOIN runtime_nodes n ON n.task_id=p.task_id
          AND n.assignment_ref=p.idempotency_key WHERE n.node_id='second' AND p.status='ready'"), 1);
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='ASSIGNMENT_RETRIED'"), 0);
    assert_eq!(count("SELECT count(*) FROM runtime_tasks WHERE state='EXECUTING' AND revision=1"), 1);
    send("live-4", "Try the worker that finishes before tool admission").await;
    wait("SELECT count(*) FROM runtime_events WHERE type='STEERING_DELIVERED' AND json_extract(payload_json,'$.request')='live-4'").await;
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='NATIVE_COORDINATOR_GUIDANCE_QUEUED'"), 1);
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='PLAN_AMENDED'
        AND json_extract(payload_json,'$.source_request')='live-4'"), 1);
    assert_eq!(count("SELECT count(*) FROM runtime_tasks t, json_each(t.plan_json,'$.outcomes') o
        WHERE json_extract(o.value,'$.id') IN ('goal','owner_addition','later_addition')"), 3);
    assert_eq!(count("SELECT count(*) FROM runtime_nodes WHERE revision=1 AND node_id='work'
        AND status='completed' AND result_json IS NOT NULL"), 1);
    wait("SELECT count(*)=3 FROM runtime_nodes WHERE revision=1 AND stage='execution' AND status='completed'").await;
    send("stale-amendment", "Request an amendment on a stale plan").await;
    wait("SELECT count(*) FROM host_transcript WHERE text='Steering reply: Request an amendment on a stale plan'").await;
    send("burst-gate", "Hold steering before the burst").await;
    mark("steer-burst-entered").await;
    send("burst-0", "Cancel the first burst handoff").await;
    for i in 1..16 {
        send(&format!("burst-{i}"), &format!("Queued behind the active handoff {i}")).await;
    }
    send("burst-tail", "Add the burst follow-up").await;
    std::fs::write(project.join(".git/steer-burst-release"), "").unwrap();
    wait("SELECT count(*) FROM runtime_events WHERE type='STEERING_DELIVERED' AND json_extract(payload_json,'$.request')='burst-tail'").await;
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='PLAN_AMENDED'
        AND json_extract(payload_json,'$.source_request')='burst-tail'"), 1);
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='STEERING_DELIVERED'
        AND json_extract(payload_json,'$.request') IN ('stale-amendment','burst-0')"), 0);
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='STEERING_HANDED'
        AND json_extract(payload_json,'$.request') LIKE 'burst-%'"), 18);
    let facts = machine(&service, "product.facts", id, json!({"taskIds":[created["target"]]})).await;
    let visible_plan = &facts["product"]["tasks"][created["target"].as_str().unwrap()]["workerPlan"];
    assert_eq!(visible_plan["revision"], 1);
    assert_eq!(count("SELECT count(*) FROM (SELECT e.summary FROM editions e
        JOIN reports r ON r.id=e.report_id WHERE r.kind='pipeline' ORDER BY e.sequence DESC LIMIT 1)
        WHERE summary='Plan revision 1; stage EXECUTING. Amendments: 3.'"), 1);
    assert!(visible_plan["nodes"].as_array().unwrap().iter().any(|node| {
        node["id"] == "burst_followup" && node["title"] == "Keep the last request in the burst"
    }), "{visible_plan}");
    // Earlier unconfirmed input fences in-batch refill. The amendment is
    // already visible, but this new worker must wait for the next safe claim.
    assert_eq!(count("SELECT count(*) FROM runtime_nodes WHERE revision=1 AND node_id='burst_followup'
        AND status='pending' AND assignment_ref IS NULL"), 1);
    send("live-5", "Hold the final steering reply").await;
    mark("steer-final-entered").await;
    std::fs::write(project.join("scenario.txt"), "complete").unwrap();
    wait("SELECT count(*)=4 FROM runtime_nodes WHERE revision=1 AND stage='execution' AND status='completed'").await;
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='REVIEW_STARTED'"), 0);
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='STEERING_DELIVERED'"), 6);
    std::fs::write(project.join(".git/steer-final-release"), "").unwrap();
    wait("SELECT count(*) FROM runtime_events WHERE type='STEERING_DELIVERED' AND json_extract(payload_json,'$.request')='live-5'").await;
    wait("SELECT count(*)=5 FROM runtime_nodes WHERE revision=1 AND stage='execution' AND status='completed'").await;
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='USER_STEERING'"), 24);
    service.stop().await.unwrap();
    runner.await.unwrap().unwrap();
}

/// Exercise the Workspace entry and actual coordinator prompt on both sides
/// of a cancelled planning turn, without starting an external model.
async fn planning_steering_journey(restart: bool) {
    let f = Fixture::new();
    let project = f.0.join("project");
    std::fs::write(project.join("scenario.txt"), "steering-planning-hold").unwrap();
    let service = Service::bind_native(f.config(), Arc::new(Routes)).await.unwrap();
    let registered = service.register(&project, "Planning steering").await.unwrap();
    let id = registered["projectId"].as_str().unwrap();
    service.activate(id).await.unwrap();
    let runner = tokio::spawn(service.clone().serve());
    let store = f.store();
    let created = service.workspace(command(id, "tasks.create", json!(id), "create",
        json!({"description":"Planning steering fixture","checkout":{"kind":"main"}}))).await.unwrap();
    let started = service.workspace(command(id, "tasks.start", created["target"].clone(), "start", json!({}))).await.unwrap();
    let execution = started["target"].as_str().unwrap();
    let count = |sql: &str| store.read(|db| Ok(db.query_row(sql, [], |r| r.get::<_, i64>(0))?)).unwrap();

    tokio::time::timeout(Duration::from_secs(8), async {
        while !project.join(".git/steer-planning-entered").exists() {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }).await.expect("initial planning prompt did not reach the peer");
    for (key, text) in [
        ("planning-first", "Add the first planning requirement"),
        ("planning-second", "Add the second planning requirement; deny-write: locked.txt"),
    ] {
        service.prompt_execution(id, execution, text, Some(key), json!([])).await.unwrap();
    }
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='USER_STEERING'
        AND json_extract(payload_json,'$.delivery')='boundary'"), 2);
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type IN ('STEERING_HANDED','PLAN_ACCEPTED')"), 0);

    let (service, runner) = if restart {
        service.cancel_execution(id, execution).await.unwrap();
        assert_eq!(count("SELECT count(*) FROM runtime_tasks WHERE state='PAUSED'"), 1);
        assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='STEERING_DELIVERED'"), 0);
        service.stop().await.unwrap();
        runner.await.unwrap().unwrap();
        drop(service);
        let reopened = Service::bind_native(f.config(), Arc::new(Routes)).await.unwrap();
        reopened.activate(id).await.unwrap();
        let runner = tokio::spawn(reopened.clone().serve());
        let paused = read_page(&reopened, json!({"protocol":{"major":2,"mapping":2},"requestId":"page",
            "projectId":id,"operation":"tasks.page","payload":{"target":id,"cursor":null,"limit":50}})).await;
        reopened.control_execution(json!({"projectId":id,"executionId":execution,"requestId":"resume",
            "action":"resume","expectedVersion":paused["data"]["value"]["items"][0]["version"]})).await.unwrap();
        (reopened, runner)
    } else {
        std::fs::write(project.join(".git/steer-planning-release"), "").unwrap();
        (service, runner)
    };
    tokio::time::timeout(Duration::from_secs(12), async {
        while count("SELECT count(*) FROM runtime_events WHERE type='STEERING_DELIVERED'
            AND json_extract(payload_json,'$.request') IN ('planning-first','planning-second')") < 2 {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }).await.unwrap_or_else(|_| {
        let events = store.read(|db| Ok(db.prepare("SELECT type FROM runtime_events ORDER BY id DESC LIMIT 20")?
            .query_map([], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?)).unwrap();
        panic!("planning inputs did not settle (restart={restart}): {events:?}");
    });
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='STEERING_HANDED'"), 2);
    assert_eq!(count("SELECT count(*) FROM runtime_tasks t, json_each(t.plan_json,'$.outcomes') o
        WHERE json_extract(o.value,'$.id') IN ('goal','first_owner','second_owner')"), 3);
    assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='PLAN_ACCEPTED'"), if restart { 1 } else { 2 });
    assert_eq!(count("SELECT count(*) FROM runtime_nodes WHERE objective='Change work.txt' AND assignment_ref IS NOT NULL"), 0);
    let facts = machine(&service, "product.facts", id, json!({"taskIds":[created["target"]]})).await;
    let task = &facts["product"]["tasks"][created["target"].as_str().unwrap()];
    assert_eq!(task["workerPlan"]["nodes"][0]["title"], "Deliver both planning requirements");
    assert_eq!(task["writeDenials"][0]["path"], "locked.txt");
    service.stop().await.unwrap();
    runner.await.unwrap().unwrap();
}

async fn queued_message_journey() {
    let f = Fixture::new();
    std::fs::write(f.0.join("project/scenario.txt"), "hold").unwrap();
    let service = Service::bind_native(f.config(), Arc::new(Routes))
        .await
        .unwrap();
    let registered = service
        .register(&f.0.join("project"), "Queue")
        .await
        .unwrap();
    let id = registered["projectId"].as_str().unwrap().to_owned();
    service.activate(&id).await.unwrap();
    let runner = tokio::spawn(service.clone().serve());
    let store = f.store();
    let created = service
        .workspace(command(
            &id,
            "tasks.create",
            json!(id),
            "create",
            json!({"description":"Queue fixture","checkout":{"kind":"main"}}),
        ))
        .await
        .unwrap();
    let draft = created["target"].as_str().unwrap().to_owned();
    let started = service
        .workspace(command(
            &id,
            "tasks.start",
            created["target"].clone(),
            "start",
            json!({}),
        ))
        .await
        .unwrap();
    let execution = started["target"].as_str().unwrap().to_owned();
    tokio::time::timeout(Duration::from_secs(15), async {
        while !f.0.join("project/worker-entered").exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the worker did not start");
    // A denial set by a message, then lifted with the Remove control.
    service
        .prompt_execution(
            &id,
            &execution,
            "deny-write: secrets",
            Some("deny"),
            json!([]),
        )
        .await
        .unwrap();
    let denials = |facts: &Value| facts["product"]["tasks"][&draft]["writeDenials"].clone();
    let facts = machine(&service, "product.facts", &id, json!({"taskIds":[draft]})).await;
    assert_eq!(denials(&facts)[0]["path"], "secrets", "{}", denials(&facts));
    assert!(denials(&facts)[0]["setAt"].is_i64());
    service.control_execution(json!({"projectId":id,"executionId":execution,"requestId":"lift","action":"allow_write","path":"secrets"})).await.unwrap();
    let facts = machine(&service, "product.facts", &id, json!({"taskIds":[draft]})).await;
    assert_eq!(denials(&facts), json!([]));
    // Queued while the worker runs: kept in the queue, still the owner's to edit.
    machine(&service, "product.message", &id, json!({"action":"add","message":{"id":"queued-1","taskId":draft,"workerId":null,
        "text":"Queued owner note","mode":"queue","delivery":"queued","at":1,"deliveredAt":null,"failure":null}})).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    machine(
        &service,
        "product.message",
        &id,
        json!({"action":"edit","messageId":"queued-1","text":"Queued owner note, edited"}),
    )
    .await;
    let steering = |store: &cortex_core::Store, sql: &str| {
        store
            .read(|db| Ok(db.query_row(sql, [], |r| r.get::<_, i64>(0))?))
            .unwrap()
    };
    assert_eq!(
        steering(
            &store,
            "SELECT count(*) FROM runtime_events WHERE type='USER_STEERING' AND json_extract(payload_json,'$.request')='queued-1'"
        ),
        0
    );
    assert_eq!(
        steering(
            &store,
            "SELECT count(*) FROM runtime_events WHERE type='TURN_INTERRUPTED'"
        ),
        0
    );
    // The worker finishes; the service sends the queued message at the boundary.
    std::fs::write(f.0.join("project/scenario.txt"), "complete").unwrap();
    tokio::time::timeout(Duration::from_secs(25), async {
        loop {
            let state: String = store
                .read(|db| Ok(db.query_row("SELECT state FROM runtime_tasks", [], |r| r.get(0))?))
                .unwrap();
            if state == "COMPLETED" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the queued message journey did not complete");
    assert_eq!(steering(&store, "SELECT count(*) FROM runtime_events WHERE type='USER_STEERING' AND json_extract(payload_json,'$.request')='queued-1'
        AND json_extract(payload_json,'$.delivery')='boundary' AND json_extract(payload_json,'$.text')='Queued owner note, edited'"), 1);
    assert_eq!(
        steering(
            &store,
            "SELECT count(*) FROM runtime_events WHERE type='STEERING_DELIVERED'"
        ),
        2
    );
    let synthesis: String = store
        .read(|db| {
            Ok(db.query_row(
                "SELECT coalesce(synthesis,'') FROM runtime_tasks",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert!(
        synthesis.contains("Owner guidance applied (Queued owner note, edited)"),
        "{synthesis}"
    );
    // The owner's facts: the queue row became the runtime's delivered record.
    let facts = machine(&service, "product.facts", &id, json!({"taskIds":[draft]})).await;
    let row = facts["product"]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "queued-1")
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(row["delivery"], "delivered", "{row}");
    assert!(row["deliveredAt"].is_i64(), "{row}");
    service.stop().await.unwrap();
    runner.await.unwrap().unwrap();
}
/// The degenerate-turn watchdog end to end. `degenerate-once`: the first coordinator
/// session streams its own prompt text back and keeps generating; the runtime cancels
/// that turn, records which rule fired, and runs the turn again in a fresh session,
/// which plans and the task completes. `degenerate-twice`: the retry loops too, and
/// the task stops with the `native_turn_degenerate` blocker.
async fn degenerate_turn_journey(scenario: &str) {
    let f = Fixture::new();
    let refusal = scenario == "usage-refusal-twice";
    let tool_loop = scenario == "tool-loop-twice";
    let twice = scenario == "degenerate-twice" || refusal || tool_loop;
    let worker = scenario == "degenerate-worker";
    std::fs::write(f.0.join("project/scenario.txt"), scenario).unwrap();
    let service = Service::bind_native(f.config(), Arc::new(Routes))
        .await
        .unwrap();
    let registered = service
        .register(&f.0.join("project"), "Degenerate")
        .await
        .unwrap();
    let id = registered["projectId"].as_str().unwrap().to_owned();
    service.activate(&id).await.unwrap();
    let runner = tokio::spawn(service.clone().serve());
    let store = f.store();
    let created = service
        .workspace(command(
            &id,
            "tasks.create",
            json!(id),
            "create",
            json!({"description":"Degenerate fixture","checkout":{"kind":"main"}}),
        ))
        .await
        .unwrap();
    service
        .workspace(command(
            &id,
            "tasks.start",
            created["target"].clone(),
            "start",
            json!({}),
        ))
        .await
        .unwrap();
    let count = |sql: &str| {
        store
            .read(|db| Ok(db.query_row(sql, [], |r| r.get::<_, i64>(0))?))
            .unwrap()
    };
    tokio::time::timeout(Duration::from_secs(45), async {
        loop {
            let state: String = store
                .read(|db| Ok(db.query_row("SELECT state FROM runtime_tasks", [], |r| r.get(0))?))
                .unwrap();
            let stopped =
                count("SELECT count(*) FROM runtime_events WHERE type='NATIVE_DRIVER_STOPPED'");
            if if twice {
                stopped > 0
            } else {
                state == "COMPLETED"
            } {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        let dump: Vec<String> = store.read(|db| {
            let mut q = db.prepare("SELECT type,substr(payload_json,1,160) FROM runtime_events ORDER BY id DESC LIMIT 25")?;
            let rows = q.query_map([], |r| Ok(format!("{} {}", r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        }).unwrap();
        panic!("{scenario}: the degenerate journey did not settle\n{}", dump.join("\n"))
    });
    let (rule, role) = match scenario {
        "degenerate-twice" => ("repetition", "coordinator"),
        "usage-refusal-twice" => ("refusal", "coordinator"),
        "degenerate-worker" => ("length", "worker"),
        "tool-loop-twice" => ("tool_loop", "coordinator"),
        _ => ("echo", "coordinator"),
    };
    // A streamed trip keeps only the rule, message id and size, never the text.
    let detail = if tool_loop {
        // A tool-loop trip names the tool and the count, never arguments or text.
        "AND json_extract(payload_json,'$.tool')='synthesis_submit' AND json_extract(payload_json,'$.count')>=4"
    } else if refusal {
        "AND json_extract(payload_json,'$.chars')=0"
    } else {
        "AND json_extract(payload_json,'$.message_id') LIKE 'degenerate-%'
         AND json_extract(payload_json,'$.chars')>0"
    };
    let trips = count(&format!(
        "SELECT count(*) FROM runtime_events WHERE type='NATIVE_TURN_DEGENERATE'
         AND json_extract(payload_json,'$.rule')='{rule}' AND json_extract(payload_json,'$.role')='{role}'
         {detail}"
    ));
    if refusal {
        // The runtime still applies its refusal policy after committing the ACP settle.
        // The original turn and the fresh-session retry each have one correlated row.
        assert_eq!(
            count(
                "SELECT count(*) FROM (
                 SELECT id,task_id,payload_json FROM runtime_events
                 WHERE type='NATIVE_TURN_SETTLED' ORDER BY id LIMIT 2
                 ) e JOIN usage_records u
                 ON u.task_id=e.task_id AND u.id=json_extract(e.payload_json,'$.usage_id')
                 WHERE u.stop_reason='refusal' AND u.failed=1 AND u.call_sequence=1
                   AND u.basis='engine_reported' AND json_extract(u.tokens_json,'$.totalTokens')=2"
            ),
            2
        );
        assert_eq!(
            count(
                "SELECT count(DISTINCT engine_session_ref) FROM (
                 SELECT u.engine_session_ref
                 FROM runtime_events e JOIN usage_records u
                 ON u.task_id=e.task_id AND u.id=json_extract(e.payload_json,'$.usage_id')
                 WHERE e.type='NATIVE_TURN_SETTLED' ORDER BY e.id LIMIT 2
                 )"
            ),
            2
        );
    }
    // Twice: the no-stop policy then continues the task by itself (and the fixture's
    // model keeps degenerating), so later trips may follow the first two.
    if twice {
        assert!(trips >= 2, "{scenario}: {trips}");
    } else {
        assert_eq!(trips, 1, "{scenario}");
    }
    assert_eq!(
        count(
            "SELECT count(*) FROM runtime_events WHERE type='NATIVE_TURN_DEGENERATE' AND instr(payload_json,'guner@guner@')>0"
        ),
        0
    );
    // The text after the trip never reaches the conversation.
    assert_eq!(
        count(
            "SELECT count(*) FROM host_transcript WHERE instr(text,'Runtime status:')>0 OR instr(text,'Further echoed')>0"
        ),
        0
    );
    if twice {
        assert!(
            count(
                "SELECT count(*) FROM runtime_events WHERE type='NATIVE_DRIVER_STOPPED' AND json_extract(payload_json,'$.reason')='native_turn_degenerate'"
            ) >= 1
        );
        // No other model qualifies in this fixture: the stop is a continuation on an
        // escalated rung that moves the coordinator, never an owner question or pause.
        assert!(
            count("SELECT count(*) FROM runtime_events WHERE type='AUTOMATIC_CONTINUATION' AND json_extract(payload_json,'$.reason')='native_turn_degenerate'
                AND json_extract(payload_json,'$.strategy')='escalate_route' AND json_extract(payload_json,'$.switch_coordinator')=1")
                >= 1
        );
        assert_eq!(
            count("SELECT count(*) FROM runtime_events WHERE type='AUTOMATIC_PAUSED'"),
            0
        );
        assert_eq!(count("SELECT count(*) FROM pending_questions"), 0);
        assert_eq!(
            count("SELECT count(*) FROM runtime_events WHERE type='PLAN_ACCEPTED'"),
            0
        );
    } else if worker {
        // The node keeps no result from the degenerate turn: it was retried as a
        // `degenerate_turn` (a quality retry), and the fresh worker session finished it.
        assert_eq!(
            count(
                "SELECT count(*) FROM runtime_events WHERE type='NATIVE_TURN_DEGENERATE' AND json_extract(payload_json,'$.node')='work' AND json_extract(payload_json,'$.revision')=1"
            ),
            1
        );
        assert_eq!(
            count(
                "SELECT count(*) FROM runtime_events WHERE type='ASSIGNMENT_RETRIED' AND json_extract(payload_json,'$.failure_class')='degenerate_turn'"
            ),
            1
        );
        assert_eq!(
            count("SELECT count(*) FROM runtime_events WHERE type='NATIVE_DRIVER_STOPPED'"),
            0
        );
    } else {
        // The retry ran in a fresh engine session, configured after the degenerate one.
        assert!(
            count(
                "SELECT count(*) FROM runtime_events WHERE type='NATIVE_SESSION_CONFIGURED' AND id<(SELECT min(id) FROM runtime_events WHERE type='PLAN_ACCEPTED')"
            ) >= 2
        );
        assert_eq!(
            count("SELECT count(*) FROM runtime_events WHERE type='NATIVE_DRIVER_STOPPED'"),
            0
        );
    }
    service.stop().await.unwrap();
    runner.await.unwrap().unwrap();
}
async fn command_wait_qualification(f: &Fixture, store: &Store, scenario: &str) {
    let outside = scenario == "command-wait-outside";
    let operation = if outside { "outside_command" } else { "command_run" };
    let (reference, actor): (String, String) = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let wait: Vec<(String, String)> = store.read(|db| {
                let mut query = db.prepare(
                    "SELECT json_extract(result_json,'$.tool_call_ref'), actor FROM runtime_requests
                    WHERE operation='command_wait' AND request_key='wait-register'
                    AND json_extract(result_json,'$.state')='waiting'",
                )?;
                let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                    .collect::<Result<_, _>>()?;
                Ok(rows)
            }).unwrap();
            if let Some((reference, actor)) = wait.into_iter().next() {
                let ended: bool = store.read(|db| Ok(db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM runtime_events WHERE type='NATIVE_TURN_SETTLED'
                     AND json_extract(payload_json,'$.channel_id')=?)",
                    [&actor], |row| row.get(0),
                )?)).unwrap();
                if ended {
                    break (reference, actor);
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }).await.unwrap_or_else(|_| {
        let events: Vec<String> = store.read(|db| {
            let mut q = db.prepare("SELECT type FROM runtime_events ORDER BY id DESC LIMIT 20")?;
            let rows = q.query_map([], |row| row.get(0))?.collect::<Result<_, _>>()?;
            Ok(rows)
        }).unwrap();
        panic!("{scenario}: the fake worker did not hand off its live command: {events:?}");
    });
    let event_count = |kind: &str| -> i64 {
        store.read(|db| Ok(db.query_row(
            "SELECT count(*) FROM runtime_events WHERE type=? AND (
             json_extract(payload_json,'$.channel_id')=? OR json_extract(payload_json,'$.ref')=? OR
             json_extract(payload_json,'$.receipt.tool_call_ref')=?)",
            (kind, &actor, &reference, &reference), |row| row.get(0),
        )?)).unwrap()
    };
    let continuation_count = || -> i64 {
        store.read(|db| Ok(db.query_row(
            "SELECT count(*) FROM runtime_events WHERE type='WORKER_CONTINUATION_STARTED'",
            [], |row| row.get(0),
        )?)).unwrap()
    };
    // Keep the payload blocked while the fake model stays idle.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(event_count("NATIVE_TURN_SETTLED"), 1);
    assert_eq!(event_count("NATIVE_COMMAND_STARTED"), 1);
    assert_eq!(event_count("NATIVE_COMMAND_PROCESS"), 1);
    assert_eq!(event_count("NATIVE_COMMAND_FINISHED"), 0);
    assert_eq!(continuation_count(), 0);
    assert!(!f.0.join("project/wait-escaped").exists());
    std::fs::write(f.0.join("project/release-command"), "go").unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while event_count("NATIVE_TURN_SETTLED") < 2 {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }).await.expect("the original fake worker never received its terminal receipt");
    assert_eq!(continuation_count(), 1);
    assert_eq!(event_count("NATIVE_COMMAND_STARTED"), 1);
    assert_eq!(event_count("NATIVE_COMMAND_FINISHED"), 1);
    let receipt: Value = store.read(|db| {
        let raw: String = db.query_row(
            "SELECT result_json FROM runtime_requests WHERE actor=? AND operation=? AND request_key='wait-launch'",
            (&actor, operation), |row| row.get(0),
        )?;
        Ok(serde_json::from_str(&raw)?)
    }).unwrap();
    assert_eq!(receipt["tool_call_ref"], reference);
    assert_eq!(receipt["exit_code"], if outside { 7 } else { 0 });
    assert_eq!(receipt["settled"], true);
    assert_eq!(receipt["complete"], true);
    let expected_output = if outside { "terminal-outside\n" } else { "terminal-project\n" };
    store.read(|db| {
        use sha2::{Digest, Sha256};
        let (task, file, digest, size, code): (String, String, String, i64, i64) = db.query_row(
            "SELECT task_id,filename,source_ref,byte_count,exit_code FROM large_outputs WHERE id=? AND owner_scope=?",
            (receipt["large_output_id"].as_str(), &actor),
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )?;
        let bytes = std::fs::read(store.key().directory().join(task).join(".native-output").join(file))?;
        assert_eq!(size, bytes.len() as i64);
        assert_eq!(digest, format!("{:x}", Sha256::digest(&bytes)));
        assert_eq!(code, receipt["exit_code"].as_i64().unwrap());
        assert_eq!(bytes, expected_output.as_bytes());
        Ok(())
    }).unwrap();
    if outside {
        assert_eq!(std::fs::read_to_string(f.0.join("outside-launch-count")).unwrap(), "launch\n");
        store.read(|db| {
            let decision: String = db.query_row(
                "SELECT payload_json FROM runtime_events WHERE type='NATIVE_OUTSIDE_SETTLED'
                 AND json_extract(payload_json,'$.request_key')='wait-launch'",
                [], |row| row.get(0),
            )?;
            let decision: Value = serde_json::from_str(&decision)?;
            assert_eq!(decision["decider"], "mode:auto");
            assert_eq!(decision["allowed"], true);
            Ok(())
        }).unwrap();
    }
}

async fn controls(scenario: &str, action: &str) {
    let f = Fixture::new();
    std::fs::write(f.0.join("project/scenario.txt"), scenario).unwrap();
    if scenario == "repair-failed-test" {
        std::fs::write(f.0.join("project/expected.txt"), "expected").unwrap();
    }
    if scenario.starts_with("external-job-wait-") {
        external_job_wait::prepare(&f, scenario);
    }
    let service = Service::bind_native(f.config(), Arc::new(Routes))
        .await
        .unwrap();
    let registered = service
        .register(&f.0.join("project"), "Fixture")
        .await
        .unwrap();
    let id = registered["projectId"].as_str().unwrap();
    service.activate(id).await.unwrap();
    let runner = tokio::spawn(service.clone().serve());
    let store = f.store();
    let created = service
        .workspace(command(
            id,
            "tasks.create",
            json!(id),
            "create",
            // The fake coordinator's reconcile journeys check that the retained goal
            // keeps the owner's constraint, so those journeys state one.
            if scenario == "command-wait-outside" {
                json!({"description":"Command wait on the host",
                    "settings":{"model":"fixture-model","effort":"","mode":"auto","language":"auto"},
                    "checkout":{"kind":"main"}})
            } else {
                json!({"description":if scenario.starts_with("reconcile-") {"Control fixture. Never lose constraint α."} else {"Control fixture"},
                    "checkout":{"kind":"main"}})
            },
        ))
        .await
        .unwrap();
    if scenario == "access-retry" {
        TaskMachine::new(&store)
            .create("access-holder", "Fixture holder", "owner")
            .unwrap();
        store.write(|db| {
            db.execute("UPDATE runtime_tasks SET state='EXECUTING',revision=1 WHERE task_id='access-holder'", [])?;
            db.execute("INSERT INTO runtime_nodes(task_id,revision,node_id,role,objective,dependencies_json,scope_json,stage,status,assignment_ref) VALUES ('access-holder',1,'holder','worker-backend-dev','Hold extra', '[]','[\"extra\"]','execution','running','access-holder-assignment')", [])?;
            db.execute("INSERT INTO delegation_provisioning(idempotency_key,task_id,attempt_id,role_id,step,status,channel_id,engine_session_ref,owner_epoch,created_at,updated_at) VALUES ('access-holder-assignment','access-holder','access-holder-attempt','worker-backend-dev','ready','ready','access-holder-channel','access-holder-session',1,?,?)", [cortex_core::now(), cortex_core::now()])?;
            Ok(())
        }).unwrap();
    }
    let started = service
        .workspace(command(
            id,
            "tasks.start",
            created["target"].clone(),
            "start",
            json!({}),
        ))
        .await
        .unwrap();
    let execution = started["target"].as_str().unwrap();
    if action == "external-job-wait" {
        if scenario == "external-job-wait-stop" {
            let wait = external_job_wait::wait_open(&store).await;
            // A replacement worker is unrelated to this assertion. Keep its
            // fixture from registering a new wait for the same producer.
            std::fs::write(f.0.join("project/scenario.txt"), "hold").unwrap();
            service.control_execution(json!({"projectId":id,"executionId":execution,
                "requestId":"stop-external-job","action":"worker_stop","workerId":wait["assignment_ref"]})).await.unwrap();
            external_job_wait::assert_stopped(&f, &store, &wait).await;
        } else {
            external_job_wait::finish_in_session(&f, &store, scenario).await;
        }
        service.stop().await.unwrap();
        runner.await.unwrap().unwrap();
        return;
    }
    if scenario == "repair-failed-test" {
        let task: String = store
            .read(|db| {
                Ok(db.query_row(
                    "SELECT runtime_task_id FROM workspace_executions WHERE execution_id=?",
                    [execution],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let state: String = store
                    .read(|db| {
                        Ok(db.query_row(
                            "SELECT state FROM runtime_tasks WHERE task_id=?",
                            [&task],
                            |r| r.get(0),
                        )?)
                    })
                    .unwrap();
                if state == "COMPLETED" {
                    break;
                }
                assert!(
                    !matches!(state.as_str(), "WAITING_USER" | "FAILED" | "CANCELLED"),
                    "unexpected repair state {state}"
                );
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .expect("repair did not reach completion");
        let results: Vec<(String, String)> = store
            .read(|db| {
                Ok(db
                    .prepare(
                        "SELECT type,payload_json FROM runtime_events
            WHERE task_id=? AND type IN ('VERIFICATION_FAILED','VERIFICATION_PASSED') ORDER BY id",
                    )?
                    .query_map([&task], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<Result<Vec<_>, _>>()?)
            })
            .unwrap();
        assert_eq!(results.len(), 2);
        let mut references = std::collections::HashSet::new();
        for ((kind, raw), (expected, revision, code)) in results
            .iter()
            .zip([("VERIFICATION_FAILED", 1, 1), ("VERIFICATION_PASSED", 2, 0)])
        {
            let payload: Value = serde_json::from_str(raw).unwrap();
            assert_eq!(kind, expected);
            assert_eq!(payload["revision"], revision);
            let checks = payload["checks"].as_array().unwrap();
            assert_eq!(checks.len(), 1);
            assert_eq!(
                checks[0]["argv"],
                json!(["/usr/bin/cmp", "expected.txt", "work.txt"])
            );
            assert_eq!(checks[0]["exit_code"], code);
            assert_eq!(checks[0]["complete"], true);
            assert!(references.insert(checks[0]["receipt_ref"].as_str().unwrap().to_owned()));
        }
        let reviews:i64=store.read(|db|Ok(db.query_row("SELECT count(DISTINCT json_extract(payload_json,'$.assignment_ref')) FROM runtime_events WHERE task_id=? AND type='REVIEW_STARTED'",[&task],|r|r.get(0))?)).unwrap();
        assert_eq!(reviews, 2);
        service.stop().await.unwrap();
        runner.await.unwrap().unwrap();
        return;
    }
    let query = json!({"protocol":{"major":2,"mapping":2},"requestId":"page","projectId":id,"operation":"tasks.page","payload":{"target":id,"cursor":null,"limit":50}});
    let mut events = service.subscribe();
    let initial = read_page(&service, query.clone()).await;
    tokio::time::timeout(Duration::from_secs(10),async {
        loop {
            let ready:bool=store.read(|db| Ok(db.query_row(
                // A crash-looping worker (its engine exits unprompted: an infrastructure
                // failure) is retried up to its lineage cap and then waits without a
                // model call; it never stops the driver or takes a ladder rung.
                if scenario=="exit" {"SELECT EXISTS(SELECT 1 FROM runtime_events WHERE type='ASSIGNMENT_RETRIED'
                    AND json_extract(payload_json,'$.infrastructure_wait')=1)
                    AND NOT EXISTS(SELECT 1 FROM runtime_events WHERE type='NATIVE_DRIVER_STOPPED'
                    AND json_extract(payload_json,'$.reason')='worker_retry_limit')"}
                else if scenario=="question" || scenario=="batch" || scenario=="reconcile-question" {"SELECT EXISTS(SELECT 1 FROM pending_questions WHERE status='open')"}
                else {"SELECT EXISTS(SELECT 1 FROM delegation_provisioning WHERE role_id!='orchestrator' AND status='ready')"},
                [],|r|r.get(0))?)).unwrap();
            // A ready provisioning row precedes capsule preparation and the
            // first prompt. Wait for the held fake turn before testing a
            // versioned owner action; changing its scenario sooner races real
            // worker progress and correctly produces a stale-version refusal.
            if ready && (scenario!="hold" || f.0.join("project/worker-entered").exists()) {break;}
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap_or_else(|_| {
        let events=store.read(|db|Ok(db.query_row(
            "SELECT (SELECT state FROM runtime_tasks)||' '||coalesce((SELECT group_concat(type||CASE WHEN type IN ('NATIVE_DRIVER_STOPPED','ASSIGNMENT_RETRIED','TASK_STATE_CHANGED') THEN payload_json ELSE '' END,',') FROM (SELECT type,payload_json FROM runtime_events ORDER BY id DESC LIMIT 40)),'')",
            [],|r|r.get::<_,String>(0))?)).unwrap();
        panic!("control fixture did not reach its checkpoint: {events}")
    });
    let current = read_page(&service, query.clone()).await;
    let version = current["data"]["value"]["items"][0]["version"].clone();
    if scenario == "access-retry" {
        let count = |sql: &str| {
            store
                .read(|db| Ok(db.query_row(sql, [], |r| r.get::<_, i64>(0))?))
                .unwrap()
        };
        // No owner action or service notification drives either timed retry.
        while count("SELECT count(*) FROM runtime_events WHERE type='WORKER_WAIT_CHANGED'
            AND json_extract(payload_json,'$.status')='open' AND json_extract(payload_json,'$.retry_attempt')=1")==0 {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let granted = action == "release";
        if granted {
            store.write(|db| {
                db.execute("UPDATE delegation_provisioning SET status='terminated' WHERE idempotency_key='access-holder-assignment'", [])?;
                Ok(())
            }).unwrap();
        }
        if !granted {
            // A held path never ends in a refusal: the reservation stays queued past
            // the old two-retry limit and the worker is neither resumed nor denied.
            while count("SELECT count(*) FROM runtime_events WHERE type='WORKER_WAIT_CHANGED'
                AND json_extract(payload_json,'$.status')='open' AND json_extract(payload_json,'$.retry_attempt')=3")==0 {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='ACCESS_DECIDED'"), 0);
            assert_eq!(count("SELECT count(*) FROM runtime_events WHERE type='WORKER_CONTINUATION_STARTED'"), 0);
            service.stop().await.unwrap();
            let _ = runner.await;
            return;
        }
        while count(
            "SELECT count(*) FROM runtime_events WHERE type='WORKER_WAIT_CHANGED' AND json_extract(payload_json,'$.status')='resumed'",
        ) == 0
        {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let decision: String = store.read(|db| Ok(db.query_row("SELECT payload_json FROM runtime_events WHERE type='WORKER_CONTINUATION_STARTED'", [], |r| r.get(0))?)).unwrap();
        let wait: Value = serde_json::from_str(&decision).unwrap();
        assert_eq!(
            wait["access_decision"]["status"],
            if granted { "granted" } else { "denied" }
        );
        if !granted {
            assert_eq!(wait["access_decision"]["reason"], "active_writer_conflict");
        }
        assert_eq!(
            count("SELECT count(*) FROM runtime_events WHERE type='ACCESS_GRANTED'"),
            i64::from(granted)
        );
        assert_eq!(
            count("SELECT count(*) FROM runtime_events WHERE type='WORKER_CONTINUATION_STARTED'"),
            1
        );
        assert_eq!(
            count(
                "SELECT count(*) FROM runtime_events WHERE type IN ('USER_QUESTION_REQUESTED','ASSIGNMENT_RETRIED','NATIVE_DRIVER_STOPPED')"
            ),
            0
        );
        let recorded: bool = store.read(|db| Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM runtime_events WHERE type='WORKER_COMPLETED' AND json_extract(payload_json,'$.attempt_id')=?)",
            [wait["attempt_id"].as_str().unwrap()], |r| r.get(0))?)).unwrap();
        assert!(recorded);
        service.stop().await.unwrap();
        runner.await.unwrap().unwrap();
        return;
    }
    if action == "command-wait" {
        command_wait_qualification(&f, &store, scenario).await;
        service.stop().await.unwrap();
        runner.await.unwrap().unwrap();
        return;
    }
    if action == "pending-result" || action == "pending-end-turn" {
        let count = |sql: &str| {
            store
                .read(|db| Ok(db.query_row(sql, [], |r| r.get::<_, i64>(0))?))
                .unwrap()
        };
        let refusal = "SELECT count(*) FROM runtime_events t JOIN runtime_events e ON t.task_id=e.task_id AND t.id>e.id AND t.type='NATIVE_TURN_SETTLED'
              AND json_extract(t.payload_json,'$.channel_id')=json_extract(e.payload_json,'$.channel_id')
              WHERE e.type='WORKER_RESULT_REFUSED' AND json_extract(e.payload_json,'$.code')='command_not_settled'";
        let command_started = "SELECT count(*) FROM runtime_events t JOIN runtime_events e ON t.task_id=e.task_id AND t.id>e.id
            WHERE t.type='NATIVE_TURN_SETTLED' AND e.type='NATIVE_COMMAND_PENDING_REPLY'
            AND json_extract(t.payload_json,'$.channel_id')=json_extract(e.payload_json,'$.channel_id')";
        if action == "pending-end-turn" {
            while count(command_started) == 0 {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            std::fs::write(f.0.join("project/release-command"), "ready").unwrap();
        }
        while count("SELECT count(*) FROM runtime_events WHERE type='WORKER_COMPLETED'") == 0 {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        if action == "pending-end-turn" {
            assert_eq!(
                count(
                    "SELECT count(*) FROM runtime_requests WHERE request_key='pending-command' AND json_extract(result_json,'$.exit_code')=0"
                ),
                1
            );
        } else {
            // A command no check cites is stopped by the runtime at result_submit and the
            // result is accepted at once: no command_not_settled refusal round-trip.
            assert_eq!(count(refusal), 0);
        }
        assert_eq!(
            count(
                "SELECT count(*) FROM runtime_events WHERE type IN ('ASSIGNMENT_RETRIED','NATIVE_DRIVER_STOPPED','USER_QUESTION_REQUESTED')"
            ),
            0
        );
        service.stop().await.unwrap();
        runner.await.unwrap().unwrap();
        return;
    }
    if action == "revoked" {
        // The runtime itself revokes a live worker (as an accepted escalation or replan
        // request does) with no owner signal to its turn. The held fixture turn never
        // ends on its own: the runtime ends it, settles the attempt and leaves recovery
        // within seconds instead of waiting for the engine to finish by itself.
        let (task, assignment, channel, attempt): (String, String, String, String) = store
            .read(|db| {
                Ok(db.query_row(
                    "SELECT task_id,idempotency_key,channel_id,attempt_id FROM delegation_provisioning
                     WHERE role_id!='orchestrator' AND status='ready'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )?)
            })
            .unwrap();
        let revoked = std::time::Instant::now();
        store
            .write(|db| cortex_core::lifecycle::domain::interrupt_tx(db, &task))
            .unwrap();
        let settled = "SELECT EXISTS(SELECT 1 FROM capacity_reservations WHERE attempt_id=?1 AND state='released')
            AND EXISTS(SELECT 1 FROM delegation_provisioning WHERE attempt_id=?1 AND status='terminated')
            AND EXISTS(SELECT 1 FROM runtime_events e, json_each(e.payload_json,'$.assignment_refs') a
                WHERE e.type='LIVE_CANCELLATIONS_SETTLED' AND a.value=?2)";
        tokio::time::timeout(Duration::from_secs(10), async {
            while !store
                .read(|db| Ok(db.query_row(settled, (&attempt, &assignment), |r| r.get::<_, bool>(0))?))
                .unwrap()
            {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            let state = store.read(|db| Ok(db.query_row(
                "SELECT (SELECT group_concat(state,',') FROM capacity_reservations WHERE attempt_id=?1)||' '||
                    (SELECT status FROM delegation_provisioning WHERE attempt_id=?1)||' '||
                    (SELECT state||':'||coalesce(blocker,'') FROM runtime_tasks WHERE task_id=?2)",
                (&attempt, &task), |r| r.get::<_, String>(0))?)).unwrap();
            panic!("the revoked worker turn kept running: {state}")
        });
        // The turn ends through the engine's authority monitor (transport closed) or,
        // when that does not observe the revocation, through `session/cancel`.
        let ending: String = store
            .read(|db| Ok(db.query_row(
                "SELECT coalesce((SELECT json_extract(payload_json,'$.stop_reason') FROM runtime_events
                    WHERE type='NATIVE_TURN_SETTLED' AND json_extract(payload_json,'$.channel_id')=?),'terminated')",
                [&channel], |r| r.get(0))?))
            .unwrap();
        assert!(
            matches!(ending.as_str(), "cancelled" | "terminated"),
            "{ending}"
        );
        println!(
            "revoked worker turn ended ({ending}) and settled in {:?}",
            revoked.elapsed()
        );
        service.stop().await.unwrap();
        runner.await.unwrap().unwrap();
        return;
    }
    if action == "ambiguous" {
        store.write(|db| {db.execute_batch("CREATE TRIGGER fail_control_finish BEFORE INSERT ON runtime_requests WHEN NEW.operation='native_desktop_finished' BEGIN SELECT RAISE(ABORT,'injected'); END;")?;Ok(())}).unwrap();
        let request =
            json!({"projectId":id,"executionId":execution,"requestId":"unknown","action":"pause"});
        assert!(service.control_execution(request.clone()).await.is_err());
        assert_eq!(
            service
                .control_execution(request)
                .await
                .unwrap_err()
                .to_string(),
            "native_control_outcome_unknown"
        );
        service.stop().await.unwrap();
        runner.await.unwrap().unwrap();
        return;
    }
    if action == "unavailable" {
        let before: i64 = store
            .read(|db| Ok(db.query_row("SELECT count(*) FROM runtime_requests", [], |r| r.get(0))?))
            .unwrap();
        for (action, payload) in [
            (
                "worker_message",
                json!({"workerId":"worker-fixture","text":"Guidance","attachments":[]}),
            ),
            (
                "worker_stop",
                json!({"workerId":"worker-fixture","reason":"Owner stop"}),
            ),
            (
                "command_stop",
                json!({"toolCallRef":"fixture-call","reason":"Owner stop"}),
            ),
            (
                "rerun_check",
                json!({"checkIndex":0,"checkName":"fixture","digest":"fixture","resultVersion":"1"}),
            ),
            (
                "task_settings",
                json!({"settings":{"model":"fixture-model","effort":"","mode":"unsupported","language":"auto"}}),
            ),
        ] {
            let mut request = payload;
            let fields = request.as_object_mut().unwrap();
            fields.insert("projectId".into(), json!(id));
            fields.insert("executionId".into(), json!(execution));
            fields.insert("requestId".into(), json!(format!("unsupported-{action}")));
            fields.insert("action".into(), json!(action));
            assert_eq!(
                service
                    .control_execution(request)
                    .await
                    .unwrap_err()
                    .to_string(),
                match action {
                    "worker_message" | "worker_stop" => "native_worker_not_live",
                    "command_stop" => "native_command_not_live",
                    "rerun_check" => "native_check_still_running",
                    "task_settings" => "native_access_mode_unavailable",
                    _ => unreachable!(),
                }
            );
        }
        assert_eq!(
            store
                .read(|db| Ok(db
                    .query_row("SELECT count(*) FROM runtime_requests", [], |r| r
                        .get::<_, i64>(0))?))
                .unwrap(),
            before
        );
        std::fs::write(f.0.join("project/scenario.txt"), "complete").unwrap();
        service
            .prompt_execution(
                id,
                execution,
                "Continue fixture",
                Some("continue-fixture"),
                json!([]),
            )
            .await
            .unwrap();
    } else if action == "answer" {
        let ask = json!({"protocol":{"major":1,"minor":8},"projectId":id,"requestId":"questions","operation":"decisions.list","target":execution,"cursor":null,"limit":100});
        let page = service.workspace(ask.clone()).await.unwrap();
        workspace_protocol::validate("DecisionPage", &page).unwrap();
        let d = &page["items"][0];
        assert_eq!(d["status"], "pending");
        assert_eq!(d["allowedOperations"], json!(["decisions.answer"]));
        let mut answer = command(
            id,
            "decisions.answer",
            d["decisionId"].clone(),
            "answer",
            json!({"executionId":execution,"acpSessionId":d["acpSessionId"],"batchId":null,"answers":[{
                "decisionId":d["decisionId"],"questionId":d["questionId"],"expectedVersion":d["version"],"optionId":null,"text":"custom free text"
            }]}),
        );
        answer["expectedVersion"] = d["version"].clone();
        answer["ownerEpoch"] = d["ownerEpoch"].clone();
        let mut wrong_epoch = answer.clone();
        wrong_epoch["ownerEpoch"] = json!("999999");
        assert_eq!(
            service
                .workspace(wrong_epoch)
                .await
                .unwrap_err()
                .to_string(),
            "stale_epoch"
        );
        let mut stale = answer.clone();
        stale["expectedVersion"] = json!("999999");
        assert_eq!(
            service.workspace(stale).await.unwrap_err().to_string(),
            "stale_version"
        );
        let receipt = service.workspace(answer.clone()).await.unwrap();
        assert_eq!(service.workspace(answer.clone()).await.unwrap(), receipt);
        answer["payload"]["answers"][0]["text"] = json!("changed");
        assert_eq!(
            service.workspace(answer).await.unwrap_err().to_string(),
            "payload_conflict"
        );
    } else if action == "pause_resume_question" {
        // Pause preserves an open worker or coordinator question, and Resume
        // continues the retained task: the same question stays open and
        // answerable, and nothing is interrupted, cancelled or replanned.
        let ask = json!({"protocol":{"major":1,"minor":8},"projectId":id,"requestId":"questions","operation":"decisions.list","target":execution,"cursor":null,"limit":100});
        let open = |page: &Value| -> Value {
            page["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|d| d["status"] == "pending")
                .cloned()
                .unwrap_or(Value::Null)
        };
        let before = open(&service.workspace(ask.clone()).await.unwrap());
        assert!(before.is_object(), "no pending question before Pause");
        assert_eq!(
            before["scope"] == "task",
            scenario == "reconcile-question",
            "the {scenario} fixture asked the wrong kind of question"
        );
        let interrupts = |store: &cortex_core::Store| {
            store.read(|db| Ok(db.query_row(
            "SELECT count(*) FROM runtime_events WHERE type IN ('TURN_INTERRUPTED','REPLAN_REQUEST_ACCEPTED','RETURNED_TO_COORDINATOR')",
            [], |r| r.get::<_, i64>(0))?)).unwrap()
        };
        let interrupted_before = interrupts(&store);
        let pause = json!({"projectId":id,"executionId":execution,"requestId":"pause-keep","action":"pause","expectedVersion":version});
        service.control_execution(pause).await.unwrap();
        let paused = read_page(&service, query.clone()).await;
        assert_eq!(
            paused["data"]["value"]["items"][0]["runtimeState"],
            "PAUSED"
        );
        // The preserved question is visible but cannot be answered while paused.
        let held = service.workspace(ask.clone()).await.unwrap();
        let held = held["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["questionId"] == before["questionId"])
            .unwrap()
            .clone();
        assert_eq!(held["status"], "pending");
        assert_eq!(held["allowedOperations"], json!([]));
        std::fs::write(f.0.join("project/scenario.txt"), "complete").unwrap();
        let resume = json!({"projectId":id,"executionId":execution,"requestId":"resume-keep","action":"resume","expectedVersion":paused["data"]["value"]["items"][0]["version"]});
        service.control_execution(resume).await.unwrap();
        assert_eq!(
            interrupts(&store),
            interrupted_before,
            "Resume must not interrupt or replan"
        );
        let after = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let page = service.workspace(ask.clone()).await.unwrap();
                let d = open(&page);
                if d.is_object() && d["allowedOperations"] == json!(["decisions.answer"]) {
                    break d;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the preserved question did not stay answerable after Resume");
        assert_eq!(
            after["questionId"], before["questionId"],
            "a different question appeared"
        );
        assert_eq!(
            store
                .read(|db| Ok(db.query_row(
                    "SELECT status FROM pending_questions WHERE id=?",
                    [after["questionId"].as_str().unwrap()],
                    |r| r.get::<_, String>(0)
                )?))
                .unwrap(),
            "open"
        );
        let mut answer = command(
            id,
            "decisions.answer",
            after["decisionId"].clone(),
            "answer-after-resume",
            json!({"executionId":execution,"acpSessionId":after["acpSessionId"],"batchId":null,"answers":[{
                "decisionId":after["decisionId"],"questionId":after["questionId"],"expectedVersion":after["version"],
                "optionId":after["options"][0]["optionId"],"text":after["options"][0]["label"]}]}),
        );
        answer["expectedVersion"] = after["version"].clone();
        answer["ownerEpoch"] = after["ownerEpoch"].clone();
        service.workspace(answer).await.unwrap();
    } else if action == "answer_batch" {
        // The desktop sends one `decisions.answer` carrying every batch member. Every batch
        // question the fixture asks (worker and later reviewer) is answered that way until the
        // task ends; no answer may leave a worker orphaned or cancelled.
        let ask = json!({"protocol":{"major":1,"minor":8},"projectId":id,"requestId":"questions","operation":"decisions.list","target":execution,"cursor":null,"limit":100});
        let mut answered = 0;
        tokio::time::timeout(Duration::from_secs(25), async {
            loop {
                let (state, failed): (String, bool) = store.read(|db| Ok((
                    db.query_row("SELECT state FROM runtime_tasks", [], |r| r.get(0))?,
                    db.query_row("SELECT EXISTS(SELECT 1 FROM runtime_events WHERE type IN ('WORKER_FAILED','NATIVE_DRIVER_STOPPED') OR (type='WORKER_CONTINUATION_SETTLED' AND payload_json LIKE '%unknown%'))", [], |r| r.get(0))?))).unwrap();
                if failed {
                    let events: Vec<String> = store.read(|db| Ok(db.prepare("SELECT type||' '||payload_json FROM runtime_events WHERE type IN ('WORKER_FAILED','NATIVE_DRIVER_STOPPED','ASSIGNMENT_RETRIED')")?
                        .query_map([], |r| r.get(0))?.collect::<Result<Vec<_>, _>>()?)).unwrap();
                    panic!("worker was failed/stopped after a batch answer: {events:?}");
                }
                if state == "COMPLETED" { break; }
                let page = service.workspace(ask.clone()).await.unwrap();
                let pending: Vec<&Value> = page["items"].as_array().unwrap().iter().filter(|d| d["status"] == "pending").collect();
                if pending.len() == 2 {
                    let batch = pending[0]["batchId"].clone();
                    assert!(batch.is_string() && pending.iter().all(|d| d["batchId"] == batch));
                    let answers: Vec<Value> = pending.iter().map(|d| json!({
                        "decisionId":d["decisionId"],"questionId":d["questionId"],"expectedVersion":d["version"],
                        "optionId":d["options"][0]["optionId"],"text":d["options"][0]["label"]})).collect();
                    answered += 1;
                    let mut answer = command(id, "decisions.answer", batch.clone(), &format!("answer-batch-{answered}"),
                        json!({"executionId":execution,"acpSessionId":pending[0]["acpSessionId"],"batchId":batch,"answers":answers}));
                    answer["expectedVersion"] = pending[0]["version"].clone();
                    answer["ownerEpoch"] = pending[0]["ownerEpoch"].clone();
                    service.workspace(answer).await.unwrap();
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }).await.expect("batch answers did not carry the task to completion");
        assert!(answered >= 1);
        println!("native desktop batch answers: {answered} batch(es) delivered, task completed");
    } else if action == "pause" || action == "stop" {
        let pause = json!({"projectId":id,"executionId":execution,"requestId":"pause","action":"pause","expectedVersion":version});
        if action == "stop" {
            service.cancel_execution(id, execution).await.unwrap();
        } else {
            let receipt = service.control_execution(pause.clone()).await.unwrap();
            assert_eq!(service.control_execution(pause).await.unwrap(), receipt);
        }
        let paused = read_page(&service, query.clone()).await;
        assert_eq!(
            paused["data"]["value"]["items"][0]["runtimeState"],
            "PAUSED"
        );
        assert_eq!(
            store
                .read(|db| Ok(db.query_row(
                    "SELECT count(*) FROM capacity_reservations WHERE state!='released'",
                    [],
                    |r| r.get::<_, i64>(0)
                )?))
                .unwrap(),
            0
        );
        std::fs::write(f.0.join("project/scenario.txt"), "complete").unwrap();
        let resume = json!({"projectId":id,"executionId":execution,"requestId":"resume","action":"resume","expectedVersion":paused["data"]["value"]["items"][0]["version"]});
        let mut stale = resume.clone();
        stale["expectedVersion"] = json!("1");
        assert_eq!(
            service
                .control_execution(stale)
                .await
                .unwrap_err()
                .to_string(),
            "stale_version"
        );
        service.control_execution(resume).await.unwrap();
    } else if action == "rolling" {
        // The independent second worker remains held while the first worker
        // releases its slot. A dependent third node must be provisioned before
        // the held sibling is released, proving rolling replenishment.
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let ready: bool = store.read(|db| Ok(db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM runtime_events
                         WHERE type='NATIVE_ROUTE_SELECTED' AND json_extract(payload_json,'$.node')='third')
                     AND EXISTS(SELECT 1 FROM runtime_nodes WHERE node_id='third' AND status='completed')
                     AND EXISTS(SELECT 1 FROM runtime_nodes WHERE node_id='second' AND status='running')",
                    [], |r| r.get(0))?)).unwrap();
                if ready { break; }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.expect("dependent node did not start while sibling was held");
        std::fs::write(f.0.join("project/scenario.txt"), "complete").unwrap();
    } else if action == "prompt" {
        // Sent while the worker still runs: it keeps running, nothing is interrupted,
        // and the task stays EXECUTING. The coordinator can reply while the worker is held.
        let worker: String = store.read(|db| Ok(db.query_row(
            "SELECT attempt_id FROM delegation_provisioning WHERE role_id!='orchestrator' AND status='ready'", [], |r| r.get(0))?)).unwrap();
        let receipt = service
            .prompt_execution(
                id,
                execution,
                "Use the other output",
                Some("steer"),
                json!([]),
            )
            .await
            .unwrap();
        assert_eq!(receipt["native"], true);
        assert_eq!(
            service
                .prompt_execution(
                    id,
                    execution,
                    "Use the other output",
                    Some("steer"),
                    json!([])
                )
                .await
                .unwrap(),
            receipt
        );
        assert_eq!(
            store
                .read(|db| Ok(db.query_row(
                    "SELECT count(*) FROM runtime_events WHERE type='USER_STEERING'",
                    [],
                    |r| r.get::<_, i64>(0)
                )?))
                .unwrap(),
            1
        );
        let running = |store: &cortex_core::Store| {
            store.read(|db| Ok(db.query_row(
            "SELECT (SELECT state FROM runtime_tasks)||':'||(SELECT status FROM delegation_provisioning WHERE attempt_id=?1)
             ||':'||(SELECT count(*) FROM runtime_nodes WHERE status='running')
             ||':'||(SELECT count(*) FROM runtime_events WHERE type IN ('TURN_INTERRUPTED','LIVE_ASSIGNMENTS_CANCELLED'))",
            [&worker], |r| r.get::<_, String>(0))?)).unwrap()
        };
        assert_eq!(
            running(&store),
            "EXECUTING:ready:1:0",
            "the message disturbed the running worker"
        );
        tokio::time::timeout(Duration::from_secs(8), async {
            while store.read(|db| Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM host_transcript
                WHERE kind='agent_message' AND text='Steering reply: Use the other output')", [], |r| r.get::<_, bool>(0))?)).unwrap() == false {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.expect("the coordinator did not reply before worker release");
        assert_eq!(
            running(&store),
            "EXECUTING:ready:1:0",
            "the message disturbed the running worker"
        );
        // The worker finishes its own turn.
        std::fs::write(f.0.join("project/scenario.txt"), "complete").unwrap();
    } else {
        std::fs::write(f.0.join("project/scenario.txt"), "complete").unwrap();
        let request = json!({"projectId":id,"executionId":execution,"requestId":"control","action":action,"confirmed":true,"expectedVersion":version});
        if action == "mark_resolved" {
            let mut stale = request.clone();
            stale["expectedVersion"] = json!("1");
            assert_eq!(
                service
                    .control_execution(stale)
                    .await
                    .unwrap_err()
                    .to_string(),
                "stale_version"
            );
            let mut unconfirmed = request.clone();
            unconfirmed["confirmed"] = json!(false);
            assert_eq!(
                service
                    .control_execution(unconfirmed)
                    .await
                    .unwrap_err()
                    .to_string(),
                "confirmation_required"
            );
        }
        match service.control_execution(request.clone()).await {
            // No-stop policy: the stopped crash loop is a continuation that the runtime
            // may already have relaunched by itself, so an explicit Retry can find the
            // task running again (and the fixed scenario then completes it).
            Err(error) if action == "retry" && error.to_string() == "retry_not_expected" => {}
            receipt => {
                let receipt = receipt.unwrap();
                assert_eq!(service.control_execution(request).await.unwrap(), receipt);
            }
        }
    }
    let terminal = if action == "mark_resolved" {
        "CANCELLED"
    } else {
        "COMPLETED"
    };
    tokio::time::timeout(Duration::from_secs(15),async {
        loop {
            let page=read_page(&service,query.clone()).await;
            if page["data"]["value"]["items"][0]["runtimeState"]==terminal {
                if action=="mark_resolved" {assert!(page["data"]["value"]["items"][0]["warnings"].as_array().unwrap().contains(&json!("owner_resolved_without_certification")));}
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap_or_else(|_| {
        let diagnostics=store.read(|db|Ok(db.query_row(
            "SELECT (SELECT state FROM runtime_tasks)||' '||coalesce((SELECT group_concat(type,',') FROM (SELECT type FROM runtime_events ORDER BY id DESC LIMIT 40)),'')
              ||' capsules='||coalesce((SELECT group_concat(recipient||':'||state||':'||updated_at,',') FROM capsule_deliveries),'')||' handed='||coalesce((SELECT group_concat(created_at,',') FROM runtime_events WHERE type='STEERING_HANDED'),'')
             ||' '||coalesce(group_concat(type||':'||payload_json),'') FROM runtime_events WHERE type IN ('NATIVE_DRIVER_STOPPED','NATIVE_SESSION_START_FAILED','ASSIGNMENT_RETRIED','WORKER_RESULT_REFUSED')",[],|r|r.get::<_,String>(0))?)).unwrap();
        panic!("native control did not reach terminal state: {diagnostics}");
    });
    if action == "retry" {
        assert!(store.read(|db|Ok(db.query_row("SELECT count(*) FROM delegation_provisioning WHERE role_id='worker-general'",[],|r|r.get::<_,i64>(0))?)).unwrap()>=2);
    }
    if action == "prompt" {
        // The held worker's result and execution revision were kept. One active turn
        // handled the message without interrupting or completing the task.
        let (completed, applied, delivered, interrupted): (i64, i64, i64, i64) = store.read(|db| Ok(db.query_row(
            "SELECT (SELECT count(*) FROM runtime_nodes WHERE revision=1 AND stage='execution' AND status='completed'),
                    (SELECT count(*) FROM runtime_events WHERE type='STEERING_APPLIED'),
                    (SELECT count(*) FROM runtime_events WHERE type='STEERING_DELIVERED'),
                    (SELECT count(*) FROM runtime_events WHERE type='TURN_INTERRUPTED')",
            [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?)).unwrap();
        assert_eq!((completed, applied, delivered, interrupted), (1, 0, 1, 0));
        assert_eq!(store.read(|db| Ok(db.query_row(
            "SELECT count(*) FROM runtime_events WHERE type='STEERING_COORDINATION_REQUIRED'",
            [], |r| r.get::<_, i64>(0))?)).unwrap(), 1);
        assert_eq!(store.read(|db| Ok(db.query_row(
            "SELECT count(*) FROM runtime_events WHERE type='STEERING_DELIVERED' AND json_type(payload_json,'$.channel_id')='text'",
            [], |r| r.get::<_, i64>(0))?)).unwrap(), 1);
    }
    if action == "answer" {
        store.write(|db| {
            let waits=cortex_core::lifecycle::waits::projection_tx(db,&db.query_row("SELECT task_id FROM runtime_tasks",[],|r|r.get::<_,String>(0))?)?;
            assert_eq!(waits[0]["status"],"resumed");
            assert_eq!(db.query_row("SELECT count(*) FROM delegation_provisioning WHERE role_id='worker-general'",[],|r|r.get::<_,i64>(0))?,1);
            Ok(())
        }).unwrap();
    }
    let delta = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let event = service.receive_event(&mut events).await.unwrap();
            if event["type"] == "native_delta"
                && event["batch"]["changes"].as_array().is_some_and(|cs| {
                    cs.iter()
                        .any(|c| c["operation"]["data"]["data"]["runtimeState"] == terminal)
                })
            {
                break event;
            }
        }
    })
    .await
    .expect("control terminal UI delta missing");
    assert_eq!(delta["batch"]["generation"], initial["generation"]);
    service.stop().await.unwrap();
    runner.await.unwrap().unwrap();
}
async fn positive_owner_control(action: &str) {
    let f = Fixture::new();
    std::fs::write(f.0.join("project/other.txt"), "before").unwrap();
    let scenario = match action {
        "worker_message" => "guidance",
        "worker_stop" => "stop-siblings",
        "task_settings" => "hold",
        "command_stop" => {
            // Keep the real verifier alive until cancellation. Comparing /dev/zero
            // with itself can exit immediately via cmp's same-file shortcut.
            std::fs::write(
                f.0.join("project").join(peer::VERIFICATION_STOP_SCRIPT),
                "exec /bin/sleep 120\n",
            )
            .unwrap();
            "slow-check"
        }
        _ => "complete",
    };
    std::fs::write(f.0.join("project/scenario.txt"), scenario).unwrap();
    let service = Service::bind_native(f.config(), Arc::new(Routes))
        .await
        .unwrap();
    let registered = service
        .register(&f.0.join("project"), "Owner controls")
        .await
        .unwrap();
    let id = registered["projectId"].as_str().unwrap();
    service.activate(id).await.unwrap();
    let query = json!({"protocol":{"major":2,"mapping":2},"requestId":"page","projectId":id,"operation":"tasks.page","payload":{"target":id,"cursor":null,"limit":50}});
    let initial = read_page(&service, query.clone()).await;
    let mut events = service.subscribe();
    let runner = tokio::spawn(service.clone().serve());
    let created = service
        .workspace(command(
            id,
            "tasks.create",
            json!(id),
            "create",
            json!({"description":"Positive native controls","checkout":{"kind":"main"}}),
        ))
        .await
        .unwrap();
    let started = service
        .workspace(command(
            id,
            "tasks.start",
            created["target"].clone(),
            "start",
            json!({}),
        ))
        .await
        .unwrap();
    let execution = started["target"].as_str().unwrap();
    let store = f.store();
    let checkpoint = match action {
        "rerun_check" => "SELECT EXISTS(SELECT 1 FROM runtime_tasks WHERE state='COMPLETED')",
        "command_stop" => {
            "SELECT EXISTS(SELECT 1 FROM runtime_events WHERE type='NATIVE_COMMAND_STARTED')"
        }
        _ => {
            "SELECT EXISTS(SELECT 1 FROM delegation_provisioning WHERE role_id='worker-general' AND status='ready')"
        }
    };
    async fn wait_for(store: &Store, sql: &str) {
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if store
                    .read(|db| Ok(db.query_row(sql, [], |r| r.get::<_, bool>(0))?))
                    .unwrap()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("checkpoint missing: {sql}"));
    }
    wait_for(&store, checkpoint).await;
    async fn facts(service: &Service, id: &str) -> Value {
        let call = serde_json::from_value(json!({"op":"product.facts","projectId":id,"params":{}}))
            .unwrap();
        let value = service.machine(call).await.unwrap();
        assert_eq!(value["ok"], true);
        value["result"].clone()
    }
    let before = facts(&service, id).await;
    let worker = before["workers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["role"] == "general")
        .unwrap()["id"]
        .clone();
    let mut payload = match action {
        "worker_message" => {
            json!({"workerId":worker,"text":"Use the owner output","attachments":[]})
        }
        "worker_stop" => {
            // Workers of one batch run concurrently: the sibling commits its result while
            // this worker's turn is still held.
            wait_for(&store,"SELECT EXISTS(SELECT 1 FROM runtime_nodes WHERE node_id='second' AND status='completed')
                AND EXISTS(SELECT 1 FROM runtime_nodes WHERE node_id='work' AND status='running')").await;
            // The page's own shape: the worker id it lists, and no reason (the dialog's
            // reason is optional).
            json!({"workerId":worker})
        }
        "task_settings" => {
            json!({"settings":{"model":"fixture-other","effort":"","mode":"guarded","language":"ru"}})
        }
        "command_stop" => {
            let (reference, argv): (String, String) = store.read(|db| Ok(db.query_row(
                "SELECT json_extract(payload_json,'$.ref'), json_extract(payload_json,'$.argv')
                 FROM runtime_events WHERE type='NATIVE_COMMAND_STARTED' ORDER BY id LIMIT 1",
                [], |r| Ok((r.get(0)?, r.get(1)?)),
            )?)).unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&argv).unwrap(),
                json!(["/bin/sh", peer::VERIFICATION_STOP_SCRIPT])
            );
            // The exact gateway ref is visible as a stoppable command, not native activity:
            // under its worker, or on the Runtime verification page when no worker owns it.
            let running = |a: &Value| a["toolCallRef"] == reference && a["command"]["state"] == "running";
            assert!(before["workers"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|w| w["activity"].as_array().unwrap())
                .any(running)
                || before["product"]["tasks"].as_object().is_some_and(|t| t.values()
                    .filter_map(|t| t["verificationCommands"].as_array()).flatten().any(running)),
                "{before}");
            json!({"toolCallRef":reference,"reason":"Stop the bounded verifier"})
        }
        "rerun_check" => {
            let r = &before["product"]["tasks"][created["target"].as_str().unwrap()]["result"];
            assert_eq!(r["checks"][0]["outcome"], "passed");
            json!({"checkIndex":0,"checkName":r["checks"][0]["name"],"digest":r["digest"],"resultVersion":r["sourceVersion"]})
        }
        _ => unreachable!(),
    };
    payload["action"] = json!(action);
    payload["projectId"] = json!(id);
    payload["executionId"] = json!(execution);
    payload["requestId"] = json!("owner-positive");
    // Foreign/stale targets cannot reach effects.
    let mut foreign = payload.clone();
    foreign["executionId"] = json!("not-this-execution");
    assert_eq!(
        service
            .control_execution(foreign)
            .await
            .unwrap_err()
            .to_string(),
        "native_execution_binding_invalid"
    );
    let asked = std::time::Instant::now();
    let receipt = service.control_execution(payload.clone()).await.unwrap();
    if action == "task_settings" {
        // Changing the route of a task whose turn is still running records the intent and answers at once: it never
        // waits for the turn, and the route applies from the next use.
        assert!(asked.elapsed() < Duration::from_secs(5), "task_settings waited {:?}", asked.elapsed());
        let activation: String = store.read(|db| Ok(db.query_row("SELECT json_extract(payload_json,'$.activation') FROM runtime_events WHERE type='NATIVE_TASK_SETTINGS' ORDER BY id DESC LIMIT 1", [], |r| r.get(0))?)).unwrap();
        assert_eq!(activation, "next_use");
    }
    assert_eq!(receipt["outcome"], "recorded");
    assert_eq!(receipt["native"], true);
    assert_eq!(
        service.control_execution(payload.clone()).await.unwrap(),
        receipt
    );
    let mut conflict = payload.clone();
    conflict["extra"] = json!(true);
    assert_eq!(
        service
            .control_execution(conflict)
            .await
            .unwrap_err()
            .to_string(),
        "payload_conflict"
    );
    match action {
        "worker_message" => {
            wait_for(&store,"SELECT EXISTS(SELECT 1 FROM runtime_events WHERE type='NATIVE_GUIDANCE_SETTLED' AND json_extract(payload_json,'$.delivered')=1)").await;
            store.read(|db|{
                assert_eq!(db.query_row("SELECT count(*) FROM delegation_provisioning WHERE role_id='worker-general'",[],|r|r.get::<_,i64>(0))?,1);
                assert!(db.query_row("SELECT EXISTS(SELECT 1 FROM host_transcript WHERE text='Guidance observed in same worker session.')",[],|r|r.get::<_,bool>(0))?);
                Ok(())
            }).unwrap();
            let f = facts(&service, id).await;
            assert!(f["product"]["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["text"] == "Use the owner output" && m["delivery"] == "delivered"));
        }
        "worker_stop" => {
            // The stop receipt covers this worker, not the independently running
            // sibling. Its owned wait must already be retained without polling.
            store
                .read(|db| {
                    let stopped: (String, String, String) = db.query_row(
                        "SELECT p.status,r.state,r.release_observation
                     FROM delegation_provisioning p JOIN capacity_reservations r USING(attempt_id)
                     WHERE p.idempotency_key=?",
                        [worker.as_str().unwrap()],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )?;
                    assert_eq!(
                        stopped,
                        (
                            "terminated".into(),
                            "released".into(),
                            "process_exited".into()
                        )
                    );
                    Ok(())
                })
                .unwrap();
            wait_for(&store,"SELECT EXISTS(SELECT 1 FROM runtime_nodes WHERE node_id='second' AND status='completed')").await;
            // The fake peer holds its ACP reply after committing its result,
            // but result_submit revokes its channel. The authority monitor may
            // already have reaped it before this read. Require the owned exit
            // observation if released, never infer absence from node completion
            // or race this assertion against the monitor's 50 ms polling period.
            store.read(|db| {
                let sibling: (String, String, Option<String>) = db.query_row(
                    "SELECT p.status,r.state,r.release_observation FROM delegation_provisioning p
                     JOIN capacity_reservations r USING(attempt_id)
                     JOIN runtime_nodes n ON n.assignment_ref=p.idempotency_key WHERE n.node_id='second'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;
                match (sibling.0.as_str(),sibling.1.as_str(),sibling.2.as_deref()) {
                    ("ready","reserved",None) | ("terminated","released",Some("process_exited")) => {},
                    _ => panic!("sibling capacity lacks a consistent owned-process observation: {sibling:?}"),
                }
                Ok(())
            }).unwrap();
            std::fs::write(f.0.join("project/release-sibling"), "").unwrap();
            wait_for(&store, "SELECT EXISTS(SELECT 1 FROM delegation_provisioning p
                JOIN capacity_reservations r USING(attempt_id)
                JOIN runtime_nodes n ON n.assignment_ref=p.idempotency_key WHERE n.node_id='second'
                AND p.status='terminated' AND r.state='released' AND r.release_observation='process_exited')").await;
            assert_eq!(
                std::fs::read_to_string(f.0.join("project/other.txt")).unwrap(),
                "after"
            );
            assert_eq!(
                std::fs::read_to_string(f.0.join("project/work.txt")).unwrap(),
                "before"
            );
            store.read(|db|{
                assert_eq!(db.query_row("SELECT count(*) FROM capacity_reservations WHERE state!='released'",[],|r|r.get::<_,i64>(0))?,0);
                assert_eq!(db.query_row("SELECT count(*) FROM delegation_provisioning WHERE status!='terminated'",[],|r|r.get::<_,i64>(0))?,0);
                assert_eq!(db.query_row("SELECT count(*) FROM runtime_nodes WHERE status='running'",[],|r|r.get::<_,i64>(0))?,0);
                Ok(())
            }).unwrap();
            let f = facts(&service, id).await;
            assert!(f["workers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|w| w["id"] == worker && w["status"] == "cancelled"));
            // The stopped worker is not a dead end: once the sibling finished and
            // nothing else can run, the coordinator is asked to replan or finish,
            // not stopped on an internal code.
            wait_for(&store,"SELECT EXISTS(SELECT 1 FROM runtime_events WHERE type='RETURNED_TO_COORDINATOR' AND json_extract(payload_json,'$.reason')='worker_stopped_by_owner')").await;
            store.read(|db|{
                assert_eq!(db.query_row("SELECT count(*) FROM runtime_events WHERE type='NATIVE_DRIVER_STOPPED' AND payload_json LIKE '%native_continuation_unavailable%'",[],|r|r.get::<_,i64>(0))?,0);
                assert_eq!(db.query_row("SELECT count(*) FROM pending_questions WHERE text LIKE '%native_continuation_unavailable%'",[],|r|r.get::<_,i64>(0))?,0);
                Ok(())
            }).unwrap();
        }
        "command_stop" => {
            let f = facts(&service, id).await;
            let r = &f["product"]["tasks"][created["target"].as_str().unwrap()]["result"];
            assert_eq!(r["checks"][0]["outcome"], "failed");
            assert_eq!(r["checks"][0]["detail"], "owner_stopped");
            // A check rerun holds the ordinary control lane; stopping its exact
            // host command must still progress on the independent stop lane.
            wait_for(
                &store,
                "SELECT EXISTS(SELECT 1 FROM runtime_tasks WHERE state='WAITING_USER')",
            )
            .await;
            // Replaying the original request is idempotent, but a fresh
            // request must not treat this settled reference as live.
            let mut settled = payload.clone();
            settled["requestId"] = json!("stop-settled-verifier");
            assert_eq!(
                service.control_execution(settled).await.unwrap_err().to_string(),
                "native_command_not_live"
            );
            let rerun = json!({"projectId":id,"executionId":execution,"requestId":"rerun-stopped","action":"rerun_check",
                "checkIndex":0,"checkName":r["checks"][0]["name"],"digest":r["digest"],"resultVersion":r["sourceVersion"]});
            let running_service = service.clone();
            let running =
                tokio::spawn(async move { running_service.control_execution(rerun).await });
            wait_for(
                &store,
                "SELECT count(*)=2 FROM runtime_events WHERE type='NATIVE_COMMAND_STARTED'",
            )
            .await;
            let reference:String=store.read(|db|Ok(db.query_row("SELECT json_extract(payload_json,'$.ref') FROM runtime_events WHERE type='NATIVE_COMMAND_STARTED' ORDER BY id DESC LIMIT 1",[],|r|r.get(0))?)).unwrap();
            service.control_execution(json!({"projectId":id,"executionId":execution,"requestId":"stop-rerun","action":"command_stop","toolCallRef":reference,"reason":"Stop owner rerun"})).await.unwrap();
            let rerun_receipt = running.await.unwrap().unwrap();
            assert_eq!(rerun_receipt["effect"]["observation"]["complete"], false);
            assert_eq!(
                rerun_receipt["effect"]["observation"]["failure"],
                "owner_stopped"
            );
            let stopped = |a: &Value| a["command"]["state"] == "stopped";
            assert!(f["workers"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|w| w["activity"].as_array().unwrap())
                .any(stopped)
                || f["product"]["tasks"].as_object().is_some_and(|t| t.values()
                    .filter_map(|t| t["verificationCommands"].as_array()).flatten().any(stopped)));
            assert_eq!(
                store
                    .read(|db| Ok(db.query_row(
                        "SELECT count(*) FROM runtime_tasks WHERE state='COMPLETED'",
                        [],
                        |r| r.get::<_, i64>(0)
                    )?))
                    .unwrap(),
                0
            );
        }
        "rerun_check" => {
            let f = facts(&service, id).await;
            let old = &before["product"]["tasks"][created["target"].as_str().unwrap()]["result"];
            let new = &f["product"]["tasks"][created["target"].as_str().unwrap()]["result"];
            assert_ne!(old["sourceVersion"], new["sourceVersion"]);
            assert_eq!(new["checks"][0]["outcome"], "passed");
            assert_eq!(
                store
                    .read(|db| Ok(db.query_row(
                        "SELECT count(*) FROM runtime_events WHERE type='NATIVE_COMMAND_FINISHED'",
                        [],
                        |r| r.get::<_, i64>(0)
                    )?))
                    .unwrap(),
                2
            );
            let mut stale = payload.clone();
            stale["requestId"] = json!("stale-rerun");
            assert_eq!(
                service
                    .control_execution(stale)
                    .await
                    .unwrap_err()
                    .to_string(),
                "stale_result"
            );
        }
        "task_settings" => {
            let f = facts(&service, id).await;
            assert_eq!(
                f["product"]["tasks"][created["target"].as_str().unwrap()]["settings"],
                payload["settings"]
            );
        }
        _ => unreachable!(),
    }
    if action == "task_settings" {
        std::fs::write(f.0.join("project/scenario.txt"), "settings-ru").unwrap();
        service
            .prompt_execution(
                id,
                execution,
                "Continue with selected settings",
                Some("settings-continue"),
                json!([]),
            )
            .await
            .unwrap();
        wait_for(&store,"SELECT EXISTS(SELECT 1 FROM host_transcript WHERE text='Подтверждены модель и язык общения.')").await;
    }
    let page = read_page(&service, query.clone()).await;
    let version = page["data"]["value"]["items"][0]["version"]
        .as_str()
        .unwrap()
        .parse::<u64>()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let event = service.receive_event(&mut events).await.unwrap();
            if event["type"] == "native_delta"
                && event["batch"]["changes"].as_array().is_some_and(|cs| {
                    cs.iter().any(|c| {
                        c["id"] == created["target"]
                            && c["operation"]["data"]["data"]["version"]
                                .as_str()
                                .and_then(|s| s.parse::<u64>().ok())
                                .is_some_and(|v| v >= version)
                    })
                })
            {
                assert_eq!(event["batch"]["generation"], initial["generation"]);
                break;
            }
        }
    })
    .await
    .expect("positive owner effect must publish a current task delta");
    service.stop().await.unwrap();
    runner.await.unwrap().unwrap();
}
/// Exercise actual session/prompt requests through planning, an owner answer,
/// live steering, a failed worker, an incomplete goal review and final verification.
async fn coordinator_prompt_language(
    engine: EngineKind,
    language: &str,
) -> (Vec<String>, Vec<String>) {
    struct LanguageRoutes(EngineKind);
    impl NativeRoutes for LanguageRoutes {
        fn route(&self, root: &Path, role: &str) -> CoreResult<SessionRoute> {
            let mut route = Routes.route(root, role)?;
            if role == "orchestrator" {
                route.launch.engine = self.0;
                if self.0 == EngineKind::OpenCode {
                    let credentials = root.join(".git/opencode");
                    std::fs::create_dir_all(&credentials)?;
                    route.launch.credential_directory = credentials;
                }
            }
            Ok(route)
        }

        fn task_route(&self, root: &Path, _: &Value) -> CoreResult<SessionRoute> {
            self.route(root, "orchestrator")
        }
    }

    let observations = |project: &Path| -> Vec<String> {
        match std::fs::read_to_string(project.join(".git/owner-language-observed")) {
            Ok(records) => records.lines().map(str::to_owned).collect(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => panic!("unable to read fixture prompt observations: {error}"),
        }
    };

    let f = Fixture::new();
    let project = f.0.join("project");
    std::fs::write(project.join("scenario.txt"), "owner-language-probe").unwrap();
    let service = Service::bind_native(f.config(), Arc::new(LanguageRoutes(engine)))
        .await
        .unwrap();
    let registered = service.register(&project, "Prompt language").await.unwrap();
    let id = registered["projectId"].as_str().unwrap();
    service.activate(id).await.unwrap();
    let runner = tokio::spawn(service.clone().serve());
    let store = f.store();
    let created = service.workspace(command(id, "tasks.create", json!(id), "create",
        json!({"description":"Language fixture","checkout":{"kind":"main"},
            "settings":{"model":"fixture-model","effort":"","mode":"guarded","language":language}})))
        .await.unwrap();
    let started = service.workspace(command(id, "tasks.start", created["target"].clone(), "start",
        json!({}))).await.unwrap();
    let execution = started["target"].as_str().unwrap();
    let wait = async |sql: &str| {
        tokio::time::timeout(Duration::from_secs(15), restart_signal(&store, sql))
            .await
            .unwrap_or_else(|_| {
                let phases = observations(&project);
                let events = store.read(|db| Ok(db.prepare(
                    "SELECT type, coalesce(json_extract(payload_json,'$.code'),
                        json_extract(payload_json,'$.reason'), '') FROM runtime_events ORDER BY id DESC LIMIT 20")?
                    .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?
                    .collect::<Result<Vec<_>, _>>()?)).unwrap();
                let refusal = std::fs::read_to_string(project.join(".git/steer-fixture-refused")).ok();
                panic!("{engine:?} {language} did not reach {sql}: {phases:?}; {events:?}; {refusal:?}");
            });
    };
    wait("SELECT EXISTS(SELECT 1 FROM pending_questions WHERE status='open')").await;
    let page = service.workspace(json!({"protocol":{"major":1,"minor":8},
        "projectId":id,"requestId":"questions","operation":"decisions.list",
        "target":execution,"cursor":null,"limit":100})).await.unwrap();
    let d = &page["items"][0];
    assert_eq!(d["status"], "pending");
    let mut answer = command(
        id,
        "decisions.answer",
        d["decisionId"].clone(),
        "answer",
        json!({"executionId":execution,"acpSessionId":d["acpSessionId"],"batchId":null,"answers":[{
            "decisionId":d["decisionId"],"questionId":d["questionId"],"expectedVersion":d["version"],
            "optionId":d["options"][0]["optionId"],"text":"","attachments":[]}]}),
    );
    answer["expectedVersion"] = d["version"].clone();
    answer["ownerEpoch"] = d["ownerEpoch"].clone();
    service.workspace(answer).await.unwrap();
    let wait_for_prompt = async |phase: &str| {
        let prefix = format!("Owner language prompt: {phase}:");
        tokio::time::timeout(Duration::from_secs(15), async {
            while !observations(&project).iter().any(|row| row.starts_with(&prefix)) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap_or_else(|_| {
            let events = store.read(|db| Ok(db.prepare(
                "SELECT id, type, substr(coalesce(json_extract(payload_json,'$.reason'), json_extract(payload_json,'$.node'), json_extract(payload_json,'$.state'), ''),1,60)
                 FROM runtime_events ORDER BY id DESC LIMIT 30")?
                .query_map([], |row| Ok(format!("{} {} {}", row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?)))?
                .collect::<Result<Vec<_>, _>>()?)).unwrap_or_default();
            panic!("{engine:?} {language} did not observe {phase}: {:?}\nnewest runtime events first:\n{}", observations(&project), events.join("\n"));
        });
    };
    wait_for_prompt("worker").await;
    service.prompt_execution(id, execution, "Language fixture steering", Some("steer"), json!([]))
        .await.unwrap();
    wait("SELECT EXISTS(SELECT 1 FROM runtime_events WHERE type='STEERING_DELIVERED')").await;
    std::fs::write(project.join(".git/owner-language-release"), "").unwrap();
    wait_for_prompt("verification").await;
    let journey = observations(&project);
    service.stop().await.unwrap();
    runner.await.unwrap().unwrap();

    // Restart from a separately retained planning checkpoint with no engine to
    // reuse. Activation must build a fresh capsule and a real recovery prompt.
    let f = Fixture::new();
    let project = f.0.join("project");
    std::fs::write(project.join("scenario.txt"), "owner-language-probe").unwrap();
    let service = Service::bind_native(f.config(), Arc::new(LanguageRoutes(engine)))
        .await
        .unwrap();
    let registered = service.register(&project, "Retained prompt language").await.unwrap();
    let key = cortex_core::ProjectKey::new(&project, if workspace_protocol::channel::current().is_dev() {
        cortex_core::StoreChannel::Dev
    } else {
        cortex_core::StoreChannel::Release
    }).unwrap();
    let host = tokio::task::spawn_blocking(move || workspace_service::native_sessions::NativeHost::open(key))
        .await.unwrap().unwrap();
    host.create("language-recovery".into(), "Retained language fixture".into(), "owner".into())
        .await.unwrap();
    let store = f.store();
    store.write(|db| {
        db.execute("UPDATE runtime_tasks SET state='PLANNING' WHERE task_id='language-recovery'", [])?;
        cortex_core::lifecycle::event_tx(db, "language-recovery", "NATIVE_TASK_SETTINGS",
            json!({"settings":{"language":language}}))?;
        Ok(())
    }).unwrap();
    tokio::task::spawn_blocking(move || drop(host)).await.unwrap();
    service.activate(registered["projectId"].as_str().unwrap()).await.unwrap();
    let recovery = tokio::time::timeout(Duration::from_secs(15), async {
        let record = project.join(".git/owner-language-recovery");
        loop {
            if let Ok(text) = std::fs::read_to_string(&record) {
                if !text.is_empty() {
                    break vec![text];
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.expect("recovery prompt not observed");
    service.stop().await.unwrap();
    (journey, recovery)
}

fn assert_coordinator_prompt_language(runtime: &tokio::runtime::Runtime) {
    let mut mismatches = Vec::new();
    for (engine, language) in [
        (EngineKind::Codex, "ru"),
        (EngineKind::Claude, "ru"),
        (EngineKind::Codex, "en"),
        (EngineKind::OpenCode, "ru"),
    ] {
        let (journey, recovery) = runtime.block_on(coordinator_prompt_language(engine, language));
        let expected = ["initial", "answer", "worker", "steering", "worker-result", "worker",
            "reviewer", "review", "worker", "reviewer", "verification"].map(|phase| {
                let directive = if matches!(phase, "worker" | "reviewer") { "" } else { language };
                format!("Owner language prompt: {phase}:{directive}")
            });
        if journey != expected || recovery != [format!("Owner language prompt: recovery:{language}")] {
            mismatches.push(format!("{engine:?} {language}: journey {journey:?}; recovery {recovery:?}"));
        }
    }
    assert!(mismatches.is_empty(), "session/prompt owner language mismatches:\n{}", mismatches.join("\n"));
}

/// A task saved in Russian still instructs the worker and reviewer to write in English.
async fn worker_language() {
    let f = Fixture::new();
    std::fs::write(f.0.join("project/scenario.txt"), "language-ru").unwrap();
    let service = Service::bind_native(f.config(), Arc::new(Routes))
        .await
        .unwrap();
    let registered = service
        .register(&f.0.join("project"), "Language")
        .await
        .unwrap();
    let id = registered["projectId"].as_str().unwrap();
    service.activate(id).await.unwrap();
    let runner = tokio::spawn(service.clone().serve());
    let created = service
        .workspace(command(
            id,
            "tasks.create",
            json!(id),
            "create",
            json!({"description":"Russian task","checkout":{"kind":"main"},
                "settings":{"model":"fixture-model","effort":"","mode":"guarded","language":"ru"}}),
        ))
        .await
        .unwrap();
    service
        .workspace(command(
            id,
            "tasks.start",
            created["target"].clone(),
            "start",
            json!({}),
        ))
        .await
        .unwrap();
    let store = f.store();
    let observed = || {
        store
            .read(|db| {
                let mut q = db.prepare(
                    "SELECT text FROM host_transcript WHERE text LIKE '%language observed:%' ORDER BY id",
                )?;
                let rows = q
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(rows)
            })
            .unwrap()
    };
    tokio::time::timeout(Duration::from_secs(25), async {
        while !observed().iter().any(|t| t.starts_with("desktop-reviewer")) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no reviewer session was observed: {:?}", observed()));
    let seen = observed();
    assert!(
        seen.iter().any(|t| t.starts_with("desktop-worker")),
        "{seen:?}"
    );
    assert!(
        seen.iter().all(|t| t.ends_with("language observed: true.")),
        "a worker or reviewer prompt lacked the English communication policy: {seen:?}"
    );
    service.stop().await.unwrap();
    runner.await.unwrap().unwrap();
}
/// Workers routed to another engine and model than their coordinator start on exactly
/// that route, and the desktop's worker facts carry that route, never the coordinator's.
async fn worker_route() {
    let f = Fixture::new();
    std::fs::write(f.0.join("project/scenario.txt"), "language-ru").unwrap();
    std::fs::write(f.0.join("project/worker-route.txt"), "").unwrap();
    let service = Service::bind_native(f.config(), Arc::new(Routes))
        .await
        .unwrap();
    let registered = service
        .register(&f.0.join("project"), "Routes")
        .await
        .unwrap();
    let id = registered["projectId"].as_str().unwrap();
    service.activate(id).await.unwrap();
    let runner = tokio::spawn(service.clone().serve());
    let created = service
        .workspace(command(
            id,
            "tasks.create",
            json!(id),
            "create",
            json!({"description":"Routed task","checkout":{"kind":"main"},
                "settings":{"model":"fixture-model","effort":"","mode":"guarded","language":"ru"}}),
        ))
        .await
        .unwrap();
    service
        .workspace(command(
            id,
            "tasks.start",
            created["target"].clone(),
            "start",
            json!({}),
        ))
        .await
        .unwrap();
    let store = f.store();
    // Every configured session: its principal, assignment and the engine and model the
    // engine confirmed in `configure` (the reply must echo the exact value sent).
    let configured = || {
        store.read(|db| {
            let mut q = db.prepare("SELECT c.role,coalesce(c.assignment_id,''),json_extract(e.payload_json,'$.engine'),json_extract(e.payload_json,'$.model')
                FROM runtime_events e JOIN trusted_channels c ON c.channel_id=json_extract(e.payload_json,'$.channel_id')
                WHERE e.type='NATIVE_SESSION_CONFIGURED' ORDER BY e.id")?;
            let rows = q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        }).unwrap()
    };
    let roles = |role: &str| {
        store.read(|db| Ok(db.query_row(
        "SELECT count(*) FROM delegation_provisioning WHERE role_id=? AND engine_session_ref IS NOT NULL", [role], |r| r.get::<_, i64>(0))?)).unwrap()
    };
    tokio::time::timeout(Duration::from_secs(25), async {
        // Provisioning records the session ref before the engine confirms `configure`:
        // also wait for both worker sessions' configured events.
        while roles("worker-general") == 0
            || roles("worker-code-reviewer") == 0
            || configured().iter().filter(|s| s.0 == "worker").count() < 2
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "no worker and reviewer sessions were configured: {:?}",
            configured()
        )
    });
    let sessions = configured();
    let coordinators: Vec<_> = sessions.iter().filter(|s| s.0 == "coordinator").collect();
    let workers: Vec<_> = sessions.iter().filter(|s| s.0 == "worker").collect();
    assert!(
        !coordinators.is_empty() && workers.len() >= 2,
        "{sessions:?}"
    );
    assert!(
        coordinators
            .iter()
            .all(|s| s.2 == "codex-acp" && s.3 == "fixture-model"),
        "{sessions:?}"
    );
    assert!(
        workers
            .iter()
            .all(|s| s.2 == "claude-agent-acp" && s.3 == "fixture-other"),
        "{sessions:?}"
    );
    // The route routing chose for each worker is the one its session was configured with.
    let selected = store.read(|db| {
        let mut q = db.prepare("SELECT json_extract(payload_json,'$.assignment_ref'),json_extract(payload_json,'$.engine'),json_extract(payload_json,'$.model')
            FROM runtime_events WHERE type='NATIVE_ROUTE_SELECTED' ORDER BY id")?;
        let rows = q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }).unwrap();
    for w in &workers {
        let chosen = selected
            .iter()
            .rfind(|s| s.0 == w.1)
            .unwrap_or_else(|| panic!("no route selected for {w:?}: {selected:?}"));
        assert_eq!(
            (chosen.1.as_str(), chosen.2.as_str()),
            (w.2.as_str(), w.3.as_str())
        );
    }
    // The desktop's worker facts: each worker shows its own configured route.
    let facts = machine(&service, "product.facts", id, json!({})).await;
    let shown = facts["workers"].as_array().unwrap();
    for role in ["general", "code-reviewer"] {
        let w = shown
            .iter()
            .find(|w| w["role"] == role)
            .unwrap_or_else(|| panic!("no {role} worker: {shown:?}"));
        assert_eq!(
            w["route"],
            json!({"engine":"claude-agent-acp","model":"fixture-other","effort":"","modelLabel":"Other fixture"}),
            "{role}: {w}"
        );
        assert!(
            workers.iter().any(|s| json!(s.1) == w["id"]),
            "{role} has no configured session of its own"
        );
    }
    service.stop().await.unwrap();
    runner.await.unwrap().unwrap();
}
async fn checkpoint_recovery(stage: usize, legacy: bool) {
    use workspace_service::native_sessions::{NativeHost, SessionRole};
    let f = Fixture::new();
    let service = Service::bind_native(f.config(), Arc::new(Routes))
        .await
        .unwrap();
    let registered = service
        .register(&f.0.join("project"), "Checkpoint")
        .await
        .unwrap();
    let id = registered["projectId"].as_str().unwrap();
    let key = cortex_core::ProjectKey::new(
        f.0.join("project"),
        if workspace_protocol::channel::current().is_dev() {
            cortex_core::StoreChannel::Dev
        } else {
            cortex_core::StoreChannel::Release
        },
    )
    .unwrap();
    let host = tokio::task::spawn_blocking(move || NativeHost::open(key))
        .await
        .unwrap()
        .unwrap();
    let owner = if legacy {
        let store = f.store();
        let machine = cortex_core::lifecycle::TaskMachine::new(&store);
        let owner = machine
            .create("checkpoint", "Implement fixture", "python-owner")
            .unwrap();
        machine
            .transition(
                "checkpoint",
                &owner,
                "planning",
                cortex_core::TaskState::Planning,
                None,
                &cortex_core::lifecycle::FoundationGuards,
            )
            .unwrap();
        owner
    } else {
        host.create(
            "checkpoint".into(),
            "Implement fixture".into(),
            "owner".into(),
        )
        .await
        .unwrap()
    };
    if stage != 4 && stage != 5 {
        let coordinator = host
            .dispatch(
                "checkpoint".into(),
                owner.clone(),
                SessionRole::Coordinator,
                Routes.route(&f.0.join("project"), "orchestrator").unwrap(),
            )
            .await
            .unwrap();
        let _ = coordinator.prompt("Implement fixture").await;
        coordinator.shutdown().await.unwrap();
        if stage == 6 {
            std::fs::write(f.0.join("project/scenario.txt"), "question").unwrap();
        }
        for index in 0..if stage == 6 { 1 } else { stage.min(2) } {
            let step = host
                .advance("checkpoint".into(), owner.clone())
                .await
                .unwrap();
            let assignment = &step["assignments"][0];
            let worker = host
                .dispatch(
                    "checkpoint".into(),
                    owner.clone(),
                    SessionRole::Worker {
                        assignment: assignment["assignment_ref"].as_str().unwrap().into(),
                    },
                    Routes
                        .route(&f.0.join("project"), assignment["role"].as_str().unwrap())
                        .unwrap(),
                )
                .await
                .unwrap();
            let _ = worker.prompt(&assignment.to_string()).await;
            worker.shutdown().await.unwrap();
            assert!(index < 2);
        }
    }
    let store = f.store();
    if stage == 6 {
        std::fs::remove_file(f.0.join("project/scenario.txt")).unwrap();
    }
    if stage == 3 {
        store
            .write(|db| cortex_core::lifecycle::review::advance_tx(db, "checkpoint"))
            .unwrap();
    }
    if stage == 5 {
        store.write(|db| {
            db.execute("INSERT INTO pending_questions(id,task_id,dedup_key,text,options_json,status,created_at)
                VALUES ('q-legacy','checkpoint','legacy-question','Continue?','[\"Yes\",\"No\"]','open','fixture')",[])?;
            cortex_core::lifecycle::event_tx(db,"checkpoint","USER_QUESTION_REQUESTED",
                json!({"question_id":"q-legacy","resume_state":"PLANNING"}))?;
            db.execute("UPDATE runtime_tasks SET state='WAITING_USER' WHERE task_id='checkpoint'",[])?;
            Ok(())
        }).unwrap();
    }
    if stage == 5 || stage == 6 {
        // Existing Python desktop identities survive adoption; only the epoch advances.
        store.write(|db| {
            db.execute("INSERT OR IGNORE INTO workspace_projects VALUES (?,?,?,'fixture',1)",
                (id,f.0.join("project").to_str(),format!("uid:{}",unsafe{libc::getuid()})))?;
            db.execute("INSERT INTO workspace_tasks(task_id,project_id,description,execution_id,created_at)
                VALUES ('legacy-draft',?,'Fixture','we-legacy','fixture')",[id])?;
            db.execute("INSERT INTO acp_host_sessions VALUES ('as-legacy',?,'checkpoint','{}','{}','[]','fixture',NULL)",
                [f.0.join("project").to_str()])?;
            db.execute("INSERT INTO workspace_executions VALUES ('we-legacy','legacy-draft','checkpoint','as-legacy',?,1,'fixture')",[owner.epoch])?;
            Ok(())
        }).unwrap();
    }
    // The embedding disappeared at a durable, fully settled process boundary.
    tokio::task::spawn_blocking(move || drop(host))
        .await
        .unwrap();
    let activation = service.activate(id).await.unwrap();
    assert_eq!(activation["executionHost"], "rust");
    if legacy {
        store.read(|db| {
            let epoch:i64 = db.query_row("SELECT epoch FROM task_owners WHERE task_id='checkpoint'",[],|r|r.get(0))?;
            assert_eq!(epoch, owner.epoch+1);

            assert_eq!(db.query_row("SELECT count(*) FROM runtime_events WHERE type='NATIVE_TASK_ADOPTED'",[],|r|r.get::<_,i64>(0))?,1);
            assert!(!db.query_row("SELECT EXISTS(SELECT 1 FROM runtime_events WHERE type='TASK_CREATED' AND json_extract(payload_json,'$.execution_host')='rust')",[],|r|r.get::<_,bool>(0))?);
            Ok(())
        }).unwrap();
        store
            .write(|db| {
                assert_eq!(
                    cortex_core::ownership::check_tx(db, "checkpoint", &owner)
                        .unwrap_err()
                        .code(),
                    "stale_owner"
                );
                Ok(())
            })
            .unwrap();
    }
    if stage == 5 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        store
            .read(|db| {
                assert_eq!(
                    db.query_row("SELECT state FROM runtime_tasks", [], |r| r
                        .get::<_, String>(0))?,
                    "WAITING_USER"
                );
                assert_eq!(
                    db.query_row("SELECT count(*) FROM delegation_provisioning", [], |r| r
                        .get::<_, i64>(0))?,
                    0
                );
                Ok(())
            })
            .unwrap();
    }
    if stage == 6 {
        store
            .write(|db| {
                let w = cortex_core::lifecycle::waits::projection_tx(db, "checkpoint")?
                    .pop()
                    .unwrap();
                assert_eq!(w["status"], "open");
                assert!(cortex_core::lifecycle::waits::valid_tx(db, &w)?);

                Ok(())
            })
            .unwrap();
    }
    if stage == 5 || stage == 6 {
        let page = service
            .workspace(
                json!({"protocol":{"major":1,"minor":8},"projectId":id,"requestId":"questions",
                "operation":"decisions.list","target":"we-legacy","cursor":null,"limit":100}),
            )
            .await
            .unwrap();
        let d = &page["items"][0];
        assert_eq!(d["status"], "pending");
        assert_eq!(d["ownerEpoch"], (owner.epoch + 1).to_string());
        let mut answer = command(
            id,
            "decisions.answer",
            d["decisionId"].clone(),
            "answer",
            json!({"executionId":"we-legacy","acpSessionId":"as-legacy","batchId":null,"answers":[{
                "decisionId":d["decisionId"],"questionId":d["questionId"],"expectedVersion":d["version"],
                "optionId":d["options"][0]["optionId"],"text":"","attachments":[]}]}),
        );
        answer["expectedVersion"] = d["version"].clone();
        answer["ownerEpoch"] = d["ownerEpoch"].clone();
        service.workspace(answer).await.unwrap();
    }
    restart_signal(
        &store,
        "SELECT EXISTS(SELECT 1 FROM runtime_tasks WHERE state='COMPLETED')",
    )
    .await;
    store
        .read(|db| {
            assert_eq!(
                db.query_row("SELECT count(*) FROM delegation_provisioning", [], |r| r
                    .get::<_, i64>(0))?,
                if stage == 6 {4} else {3}
            );
            if stage == 6 {
                assert!(db.query_row("SELECT EXISTS(SELECT 1 FROM runtime_events WHERE type='WORKER_WAIT_CONTINUATION_SCHEDULED')",[],|r|r.get::<_,bool>(0))?);
            }
            assert_eq!(
                db.query_row(
                    "SELECT count(*) FROM runtime_events WHERE type='NATIVE_RECOVERY_REQUIRED'",
                    [],
                    |r| r.get::<_, i64>(0)
                )?,
                0
            );
            assert_eq!(
                db.query_row(
                    "SELECT count(*) FROM capacity_reservations WHERE state!='released'",
                    [],
                    |r| r.get::<_, i64>(0)
                )?,
                0
            );
            Ok(())
        })
        .unwrap();
    service.stop().await.unwrap();
    println!(
        "durable checkpoint {stage}: native activation resumed execution/review/verification to completion without replay"
    );
}
async fn restart_signal(store: &Store, sql: &str) {
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            if store
                .read(|db| Ok(db.query_row(sql, [], |r| r.get::<_, bool>(0))?))
                .unwrap()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("restart signal deadline: {sql}"));
}
/// A completed task the Python host ran is adopted without replay and stays finished.
/// Its questions must still be listed (read-only: a finished task offers no answer),
/// or one such task hides every task's conversation details in the desktop.
async fn completed_legacy_questions_are_readable() {
    let f = Fixture::new();
    let service = Service::bind_native(f.config(), Arc::new(Routes))
        .await
        .unwrap();
    let registered = service
        .register(&f.0.join("project"), "Legacy")
        .await
        .unwrap();
    let id = registered["projectId"].as_str().unwrap().to_owned();
    {
        let store = Store::open(
            cortex_core::ProjectKey::new(
                f.0.join("project"),
                if workspace_protocol::channel::current().is_dev() {
                    cortex_core::StoreChannel::Dev
                } else {
                    cortex_core::StoreChannel::Release
                },
            )
            .unwrap(),
            OpenMode::Initialize,
        )
        .unwrap();
        let machine = cortex_core::lifecycle::TaskMachine::new(&store);
        let owner = machine
            .create("legacy-done", "Old work", "python-owner")
            .unwrap();
        store.write(|db| {
            db.execute("UPDATE runtime_tasks SET state='COMPLETED' WHERE task_id='legacy-done'", [])?;
            db.execute("INSERT INTO pending_questions(id,task_id,dedup_key,text,options_json,status,created_at)
                VALUES ('q-old','legacy-done','old-question','Keep it?','[\"Yes\",\"No\"]','open','fixture')", [])?;
            db.execute("INSERT OR IGNORE INTO workspace_projects VALUES (?,?,?,'fixture',1)",
                (&id, f.0.join("project").to_str(), format!("uid:{}", unsafe { libc::getuid() })))?;
            db.execute("INSERT INTO workspace_tasks(task_id,project_id,description,execution_id,created_at)
                VALUES ('legacy-done-draft',?,'Old work','we-old','fixture')", [&id])?;
            db.execute("INSERT INTO acp_host_sessions VALUES ('as-old',?,'legacy-done','{}','{}','[]','fixture',NULL)",
                [f.0.join("project").to_str()])?;
            db.execute("INSERT INTO workspace_executions VALUES ('we-old','legacy-done-draft','legacy-done','as-old',?,1,'fixture')",
                [owner.epoch])?;
            Ok(())
        }).unwrap();
    }
    service.activate(&id).await.unwrap();
    let page = service
        .workspace(
            json!({"protocol":{"major":1,"minor":8},"projectId":id,"requestId":"old-questions",
        "operation":"decisions.list","target":"we-old","cursor":null,"limit":100}),
        )
        .await
        .expect("a completed legacy execution's questions are readable");
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{page}");
    assert_eq!(
        items[0]["allowedOperations"],
        json!([]),
        "never answerable here"
    );
    assert_ne!(items[0]["status"], "pending");
    service.stop().await.unwrap();
    println!("completed legacy questions: listed read-only");
}

// Capture logical identities separately from attempt identities: Resume must
// replace only the interrupted session, not invalidate completed work.
#[derive(Debug, PartialEq)]
struct PauseCheckpoint {
    identity: (String, i64),
    nodes: Vec<(String, String, String, Option<String>)>,
    reports: Vec<(String, String)>,
    attempts: Vec<(String, String, String, String)>,
    effects: Vec<(i64, String, String)>,
    answers: Vec<(String, String, Option<String>)>,
    commands: Vec<(i64, String, Value)>,
    files: Vec<(Vec<u8>, u64, i64, i64, i64, i64)>,
}

impl PauseCheckpoint {
    fn assert_fixture(&self) {
        assert!(self.identity.1 > 0);
        for node in ["work", "third"] {
            let completed = self.nodes.iter().find(|n| n.0 == node).unwrap();
            assert_eq!(completed.2, "completed");
            let report = completed.3.as_ref().expect("completed worker report");
            assert!(self.reports.iter().any(|(id, _)| id == report));
        }
        let work = self.nodes.iter().find(|n| n.0 == "work").unwrap();
        let work_attempts: Vec<_> = self.attempts.iter().filter(|a| a.0 == work.1).collect();
        let [(_, attempt, channel, _)] = work_attempts.as_slice() else {
            panic!("expected one attempt for the completed work node: {work_attempts:?}");
        };
        let [(question, status, answer)] = self.answers.as_slice() else {
            panic!("expected one real owner answer, got {:?}", self.answers);
        };
        assert_eq!(status, "answered");
        assert_eq!(answer.as_deref(), Some(peer::CHECKPOINT_ANSWER));
        for kind in ["NATIVE_QUESTION_ANSWERED", "WORKER_CONTINUATION_STARTED"] {
            let records: Vec<_> = self.effects.iter().filter(|(_, k, _)| k == kind).collect();
            let [(_, _, payload)] = records.as_slice() else {
                panic!("expected exactly one {kind}, got {records:?}");
            };
            let event: Value = serde_json::from_str(payload).unwrap();
            assert_eq!(event["question_id"], *question);
            if kind == "WORKER_CONTINUATION_STARTED" {
                assert!(event["delivery_id"].is_string());
                assert_eq!(event["assignment_ref"], work.1);
                assert_eq!(event["attempt_id"], *attempt);
            }
        }
        let [(_, key, receipt)] = self.commands.as_slice() else {
            panic!("expected one settled broker command, got {:?}", self.commands);
        };
        assert_eq!(key, peer::CHECKPOINT_COMMAND);
        assert_eq!(receipt["argv"], json!(["/bin/echo", peer::CHECKPOINT_COMMAND]));
        assert_eq!(receipt["settled"], true);
        assert_eq!(receipt["complete"], true);
        assert_eq!(receipt["output_truncated"], false);
        assert_eq!(receipt["exit_code"], 0);
        assert_eq!(receipt["output"], format!("{}\n", peer::CHECKPOINT_COMMAND));
        let reference = receipt["tool_call_ref"].as_str().expect("command reference");
        for (kind, pointer) in [
            ("NATIVE_COMMAND_STARTED", "/ref"),
            ("NATIVE_COMMAND_FINISHED", "/receipt/tool_call_ref"),
        ] {
            let records: Vec<_> = self.effects.iter().filter(|(_, k, _)| k == kind).collect();
            let [(_, _, payload)] = records.as_slice() else {
                panic!("expected one {kind}, got {records:?}");
            };
            let event: Value = serde_json::from_str(payload).unwrap();
            assert_eq!(event.pointer(pointer), Some(&json!(reference)));
            if kind == "NATIVE_COMMAND_STARTED" {
                assert_eq!(event["channel_id"], *channel);
            }
        }
        assert_eq!(self.files[0].0, b"after");
        assert_eq!(self.files[1].0, b"after");
        assert_eq!(self.files[2].0, b"delivered\n", "the peer saw the answer more or less than once");
    }

    fn assert_resumed(&self, after: &Self) {
        assert_eq!(after.identity, self.identity);
        assert_eq!(after.files[..2], self.files[..2], "completed worker files were rewritten");
        assert_eq!(after.files[2], self.files[2], "the peer observed duplicate owner-answer delivery");
        for node in &self.nodes {
            let resumed = after.nodes.iter().find(|n| n.0 == node.0).unwrap();
            assert_eq!(resumed.2, "completed");
            if node.2 == "completed" {
                assert_eq!(resumed, node);
                assert_eq!(
                    after.attempts.iter().filter(|a| a.0 == node.1).collect::<Vec<_>>(),
                    self.attempts.iter().filter(|a| a.0 == node.1).collect::<Vec<_>>(),
                    "completed worker was replayed: {}", node.0
                );
            }
        }
        assert!(self.reports.iter().all(|r| after.reports.contains(r)));
        assert_eq!(after.effects, self.effects, "worker command or owner answer replayed");
        assert_eq!(after.answers, self.answers, "retained questions or answers changed");
        assert_eq!(after.commands, self.commands, "broker receipts changed");
        let second_assignment = |checkpoint: &Self| {
            checkpoint.nodes.iter().find(|n| n.0 == "second").unwrap().1.clone()
        };
        let interrupted = second_assignment(self);
        let resumed = second_assignment(after);
        assert!(self.attempts.iter().any(|a| a.0 == interrupted && a.3 == "worker-general"));
        assert!(self.attempts.iter().any(|a| a.3 == "orchestrator"));
        let fresh = |a: &(String, String, String, String)| {
            !a.1.is_empty() && !a.2.is_empty()
                && self.attempts.iter().all(|old| old.1 != a.1 && old.2 != a.2)
        };
        assert!(after.attempts.iter().any(|a| {
            a.0 == resumed && a.3 == "worker-general" && fresh(a)
        }), "the interrupted worker did not get a fresh attempt and channel");
        // The clean completion path can synthesize without another coordinator.
        // If Resume did provision one, it must not reuse an earlier identity.
        for a in after.attempts.iter().filter(|a| a.3 == "orchestrator" && !self.attempts.contains(a)) {
            assert!(fresh(a), "coordinator reused a previous attempt or channel");
        }
    }
}

fn pause_checkpoint(store: &Store, root: &Path) -> PauseCheckpoint {
    use std::os::unix::fs::MetadataExt;
    let files = ["work.txt", "third.txt", peer::CHECKPOINT_ANSWER_LOG].into_iter().map(|file| {
        let path = root.join(file);
        let meta = std::fs::metadata(&path).unwrap();
        // A blind rewrite of the same bytes must not count as preservation.
        (std::fs::read(&path).unwrap(), meta.ino(), meta.mtime(),
         meta.mtime_nsec(), meta.ctime(), meta.ctime_nsec())
    }).collect();
    store.read(|db| {
        let identity = db.query_row("SELECT task_id,revision FROM runtime_tasks", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
        let mut nodes = db.prepare("SELECT node_id,assignment_ref,status,json_extract(result_json,'$.report_ref')
            FROM runtime_nodes WHERE task_id=? AND revision=? AND stage='execution' ORDER BY node_id")?;
        let mut reports = db.prepare("SELECT r.id,e.digest FROM reports r JOIN editions e ON r.id=e.report_id
            WHERE r.task_id=? AND r.kind!='pipeline' ORDER BY r.id,e.sequence")?;
        let mut attempts = db.prepare("SELECT idempotency_key,attempt_id,channel_id,role_id
            FROM delegation_provisioning WHERE task_id=? ORDER BY rowid")?;
        let mut effects = db.prepare("SELECT id,type,payload_json FROM runtime_events WHERE task_id=?1 AND (
            type IN ('NATIVE_QUESTION_ANSWERED','USER_ANSWER_RECEIVED','COORDINATOR_ANSWER_CLAIMED',
                     'WORKER_USER_ANSWER_RECEIVED','WORKER_CONTINUATION_STARTED')
            OR (type='NATIVE_COMMAND_STARTED' AND json_extract(payload_json,'$.argv[1]')=?2)
            OR (type='NATIVE_COMMAND_FINISHED' AND json_extract(payload_json,'$.receipt.argv[1]')=?2))
            ORDER BY id")?;
        let mut answers = db.prepare("SELECT id,status,answer_text FROM pending_questions WHERE task_id=? ORDER BY id")?;
        let mut commands = db.prepare("SELECT rowid,request_key,result_json FROM runtime_requests
            WHERE task_id=? AND operation IN ('command_run','outside_command') ORDER BY rowid")?;
        let nodes = nodes.query_map((&identity.0, identity.1), |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?.collect::<Result<_, _>>()?;
        let reports = reports.query_map([&identity.0], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?.collect::<Result<_, _>>()?;
        let attempts = attempts.query_map([&identity.0], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?.collect::<Result<_, _>>()?;
        let effects = effects.query_map((&identity.0, peer::CHECKPOINT_COMMAND), |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?.collect::<Result<_, _>>()?;
        let answers = answers.query_map([&identity.0], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?.collect::<Result<_, _>>()?;
        let commands = commands.query_map([&identity.0], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?))
        })?.map(|row| -> CoreResult<_> {
            let (id, key, raw) = row?;
            Ok((id, key, serde_json::from_str(&raw)?))
        }).collect::<CoreResult<_>>()?;
        Ok(PauseCheckpoint { identity, nodes, reports, attempts, effects, answers, commands, files })
    }).unwrap()
}

async fn binary_journey(scenario: &str) {
    use sha2::{Digest, Sha256};
    let hash = |v: &Value| format!("{:x}", Sha256::digest(serde_json::to_vec(v).unwrap()));
    let f = Fixture::new();
    let channel = workspace_protocol::channel::current();
    let config_base = f.0.join("config");
    let state_base = f.0.join("state");
    let config = if channel.is_dev() {
        channel.config_dir(&config_base)
    } else {
        config_base.clone()
    };
    let state = if channel.is_dev() {
        channel.state_dir(&state_base).join("state")
    } else {
        state_base.clone()
    };
    let store_channel = if channel.is_dev() {
        cortex_core::StoreChannel::Dev
    } else {
        cortex_core::StoreChannel::Release
    };
    let key = cortex_core::store::StoreRoot::new(&state, store_channel)
        .unwrap()
        .project_key(f.0.join("project"))
        .unwrap();
    let open_store = || Store::open(key.clone(), OpenMode::RuntimeValidate).unwrap();
    let catalog = state.join("cortex/catalog/cn_fixture");
    for dir in [
        f.0.join("home"),
        f.0.join("bin"),
        f.0.join("runtime"),
        config.join("cortex"),
        catalog.clone(),
    ] {
        std::fs::create_dir_all(&dir).unwrap();
        // Every Cortex-private ancestor must be private.
        for p in dir.ancestors().take_while(|p| p.starts_with(&f.0)) {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
    }
    let wrapper = f.0.join("bin/fixture-engine");
    let peer = std::env::current_exe().unwrap();
    let restart_peer = if matches!(scenario, "hold" | "hold-ambiguous") {
        " codex-acp-fixture-restart"
    } else {
        ""
    };
    std::fs::write(
        &wrapper,
        format!("#!/bin/sh\nexec '{}' desktop-auto{restart_peer}\n", peer.display()),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let write = |path: PathBuf, v: Value| {
        std::fs::write(&path, serde_json::to_vec(&v).unwrap()).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    };
    // The restart-durability fixture deliberately requires a live-checkout
    // marker and a supervisor that survives service loss. Only the legacy
    // command path still supports that; managed Codex has its own lease test.
    let engine = if scenario.starts_with("command-restart-") {
        "claude-agent-acp"
    } else {
        "codex-acp"
    };
    let mut record = json!({"id":"cn_fixture","engine":engine,"provider":"fixture","endpoint":null,
        "launch_command":["fixture-engine"],"auth_mode":"native_account","qualified":true,"state":"configured",
        "credential_ref":{"kind":"engine_native_dir","path":f.0.join("home"),"owned":false},"max_concurrent_sessions":4});
    record["approved_fingerprint"] = json!(hash(
        &json!({"engine":record["engine"],"provider":record["provider"],
        "endpoint":record["endpoint"],"launch_command":record["launch_command"]})
    ));
    write(
        config.join("cortex/connections.json"),
        json!({"schema_version":1,"connections":{"cn_fixture":record}}),
    );
    write(
        config.join("cortex/defaults.json"),
        json!({"defaults":{"route_connection_id":"cn_fixture","route_model":"fixture-model","parameters":{}}}),
    );
    write(
        config.join("cortex/routing.json"),
        json!({"model_policy_version":2,"enabled":{(engine):["fixture-model"]},
        "models":{(engine):{"auto":["fixture-model"],"tiers":{"fixture-model":["light","standard","deep"]},
            // The mandatory review is strict to review-listed models.
            "policy":{"fixture-model":{"preferred_for":["review"]}}}},
        "pin":{"*":format!("{engine}/fixture-model")}}),
    );
    let mut route = json!({"engine":engine,"connection_id":"cn_fixture","model":"fixture-model","supported_parameters":[]});
    route["id"] = json!(format!("xr_{}", &hash(&route)[..24]));
    write(
        catalog.join("cs_fixture.json"),
        json!({"snapshot_id":"cs_fixture","entries":[{
        "route":route,"connection_id":"cn_fixture","catalog_snapshot_id":"cs_fixture",
        "evidence":{"catalog_obtained":{"source":"discovery"}}}]}),
    );
    let checkout = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let checkpoint_pause = scenario == "paused-checkpoint";
    if checkpoint_pause {
        let root = f.0.join("project");
        for args in [
            &["add", "--", "work.txt"][..],
            &["-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
              "commit", "-qm", "Checkpoint baseline"][..],
        ] {
            assert!(std::process::Command::new("/usr/bin/git")
                .args(args)
                .current_dir(&root)
                .status()
                .unwrap()
                .success());
        }
    }
    if scenario == "external-job-wait-restart" {
        external_job_wait::prepare(&f, scenario);
    }
    if scenario != "complete" {
        std::fs::write(
            f.0.join("project/scenario.txt"),
            if matches!(scenario, "paused" | "hold-ambiguous") {
                "hold"
            } else if checkpoint_pause {
                // The first and dependent third workers publish results; the
                // independent second worker holds execution open until Resume.
                peer::CHECKPOINT_SCENARIO
            } else {
                scenario
            },
        )
        .unwrap();
    }
    let scratch = f.0.join("tmp");
    std::fs::create_dir(&scratch).unwrap();
    let spawn_service = || {
        tokio::process::Command::new(env!("CARGO_BIN_EXE_workspace-service"))
            .args([f.0.as_os_str(), checkout.as_os_str()])
            .env_clear()
            .env("TMPDIR", &scratch)
            .env("HOME", f.0.join("home"))
            .env("XDG_CONFIG_HOME", &config_base)
            .env("XDG_STATE_HOME", &state_base)
            .env("XDG_RUNTIME_DIR", f.0.join("runtime"))
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", f.0.join("bin").display()),
            )
            // The wrapper execs this test binary from the cargo target directory,
            // which no engine filesystem view shows (debug-build opt-out).
            .env("CORTEX_TEST_UNCONFINED_ENGINES", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap()
    };
    let mut child = spawn_service();
    let socket = channel
        .runtime_dir(&f.0.join("runtime"))
        .join("service.sock");
    tokio::time::timeout(Duration::from_secs(5), async {
        while !socket.exists() {
            assert!(
                child.try_wait().unwrap().is_none(),
                "service exited during startup"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    async fn rpc(socket: &Path, method: &str, params: Value) -> Value {
        let mut stream = workspace_service::connect(socket).await.unwrap();
        workspace_service::write_frame(
            &mut stream,
            &json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}),
        )
        .await
        .unwrap();
        let reply = workspace_service::read_frame(&mut stream).await.unwrap();
        assert!(reply.get("error").is_none(), "{method}: {reply}");
        reply["result"].clone()
    }
    async fn pause_history(socket: &Path, project: &str, task: &str) -> Vec<Value> {
        let (mut rows, mut cursor) = (Vec::new(), Value::Null);
        for page_number in 0..128 {
            let page = rpc(socket, "native.query", json!({
                "protocol":{"major":2,"mapping":2},"requestId":format!("pause-history-{page_number}"),
                "projectId":project,"operation":"history.page",
                "payload":{"target":task,"cursor":cursor,"limit":1}
            })).await;
            assert_eq!(page["data"]["type"], "history", "{page}");
            let value = &page["data"]["value"];
            let items = value["items"].as_array().unwrap();
            // Some raw rows are deliberately filtered from the conversation,
            // so even an empty page can carry a cursor to more visible rows.
            assert!(items.len() <= 1, "{page}");
            let sequence = |row: &Value| row["sequence"].as_str().unwrap().parse::<u64>().unwrap();
            for item in items {
                assert_eq!(item["availability"], "available");
                if let Some(previous) = rows.last() {
                    assert!(sequence(previous) < sequence(item), "duplicate or reordered history");
                }
                rows.push(item.clone());
            }
            let next = &value["nextCursor"];
            if next.is_null() {
                assert!(page_number > 0, "fixture did not exercise multiple pages");
                assert!(rows.len() > 1, "fixture must retain several visible rows: {rows:?}");
                assert!(rows.iter().any(|row| row["text"].as_str().is_some_and(
                    |text| text.contains("Native fixture progress.")
                )), "the fake coordinator's actual output was not retained: {rows:?}");
                let whole = rpc(socket, "native.query", json!({
                    "protocol":{"major":2,"mapping":2},"requestId":"pause-unpaged-history",
                    "projectId":project,"operation":"history.page",
                    "payload":{"target":task,"cursor":null,"limit":100}
                })).await;
                let whole = &whole["data"]["value"];
                assert_eq!(whole["nextCursor"], Value::Null, "fixture exceeds the bulk read");
                assert_eq!(whole["highWatermark"], value["highWatermark"]);
                assert_eq!(whole["items"], json!(rows), "cursor walk lost or changed rows");
                return rows;
            }
            assert!(next.is_string());
            assert_ne!(*next, cursor, "history cursor did not advance");
            cursor = next.clone();
        }
        panic!("paused conversation did not end within 128 pages");
    }
    let project = rpc(
        &socket,
        "projects.register",
        json!({"root":f.0.join("project"),"displayName":"Binary fixture"}),
    )
    .await;
    let id = project["projectId"].as_str().unwrap();
    assert_eq!(
        rpc(&socket, "projects.activate", json!({"projectId":id})).await["executionHost"],
        "rust"
    );
    let created = rpc(
        &socket,
        "workspace",
        command(
            id,
            "tasks.create",
            json!(id),
            "create-binary",
            json!({"description":"Binary fixture","checkout":{"kind":"main"}}),
        ),
    )
    .await;
    // A route failure is a request refusal, not a failed connection or admitted task.
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o600)).unwrap();
    let start = command(
        id,
        "tasks.start",
        created["target"].clone(),
        "start-binary",
        json!({}),
    );
    let mut stream = workspace_service::connect(&socket).await.unwrap();
    workspace_service::write_frame(
        &mut stream,
        &json!({"jsonrpc":"2.0","id":7,"method":"workspace","params":start}),
    )
    .await
    .unwrap();
    let refused = workspace_service::read_frame(&mut stream).await.unwrap();
    assert_eq!(
        refused["error"]["message"],
        "native_route_executable_unavailable"
    );
    open_store()
        .read(|db| {
            assert_eq!(
                db.query_row("SELECT count(*) FROM runtime_tasks", [], |r| r
                    .get::<_, i64>(0))?,
                0
            );
            Ok(())
        })
        .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
    rpc(
        &socket,
        "workspace",
        command(
            id,
            "tasks.start",
            created["target"].clone(),
            "start-binary",
            json!({}),
        ),
    )
    .await;
    let store = open_store();
    if scenario == "external-job-wait-restart" {
        let wait = external_job_wait::wait_open(&store).await;
        child.kill().await.unwrap();
        assert!(!child.wait().await.unwrap().success());
        std::fs::write(f.0.join("project/external-job.json"),
            json!({"run_id":"fixture-run","status":"success"}).to_string()).unwrap();
        // An unrelated replacement worker may start after recovery. It must
        // not be mistaken for the exact session that registered this wait.
        std::fs::write(f.0.join("project/scenario.txt"), "hold").unwrap();
        child = spawn_service();
        external_job_wait::assert_restarted(&f, &store, &wait).await;
        child.kill().await.unwrap();
        let _ = child.wait().await;
        println!("{scenario}: retained wait identity and no continuation to the dead worker");
        return;
    }
    if scenario == "command-scratch-hold" {
        restart_signal(&store,"SELECT EXISTS(SELECT 1 FROM runtime_requests WHERE operation='command_run' AND request_key='scratch-command-control' AND json_extract(result_json,'$.handle.profile')='codex_scratch')").await;
        let receipt = || {
            store.read(|db| {
            let raw: String = db.query_row("SELECT result_json FROM runtime_requests WHERE operation='command_run' AND request_key='scratch-command-control'", [], |r| r.get(0))?;
            Ok(serde_json::from_str::<Value>(&raw)?)
        }).unwrap()
        };
        let started = receipt();
        let handle = &started["handle"];
        let reference = handle["reference"].as_str().unwrap();
        let (task, execution): (String, String) = store
            .read(|db| {
                Ok(db.query_row(
                    "SELECT q.task_id,e.execution_id FROM runtime_requests q
                JOIN workspace_executions e ON e.runtime_task_id=q.task_id
                WHERE q.operation='command_run' AND q.request_key='scratch-command-control'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?)
            })
            .unwrap();
        let output = store
            .key()
            .directory()
            .join(task)
            .join(".native-output")
            .join(handle["output"].as_str().unwrap());
        tokio::time::timeout(Duration::from_secs(10), async {
            while std::fs::read_to_string(&output).as_deref().ok()
                != Some("scratch-control-ready\n")
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            let current = receipt();
            panic!(
                "held scratch payload not observed: settled={}; failure={}; output file bytes={:?}",
                current["settled"],
                current["failure"],
                std::fs::metadata(&output).map(|m| m.len())
            );
        });
        rpc(
            &socket,
            "executions.control",
            json!({"projectId":id,"executionId":execution,
            "requestId":"stop-managed-scratch","action":"command_stop","toolCallRef":reference,
            "reason":"Stop the managed scratch command"}),
        )
        .await;
        restart_signal(&store,"SELECT EXISTS(SELECT 1 FROM runtime_requests WHERE operation='command_run' AND request_key='scratch-command-control' AND json_extract(result_json,'$.settled')=1)").await;
        let stopped = receipt();
        assert_eq!(stopped["tool_call_ref"], reference);
        assert_eq!(stopped["failure"], "owner_stopped");
        assert_eq!(stopped["output"], "scratch-control-ready\n");
        assert!(!f.0.join("project/command-entered").exists());
        child.kill().await.unwrap();
        let _ = child.wait().await;
        println!("managed scratch payload started and stopped through the owner command control");
        return;
    }
    if scenario.starts_with("command-restart-") {
        restart_signal(&store,"SELECT EXISTS(SELECT 1 FROM runtime_requests WHERE operation='command_run' AND json_type(result_json,'$.handle')='object')").await;
        tokio::time::timeout(Duration::from_secs(10), async {
            while !f.0.join("project/command-entered").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        if scenario == "command-restart-wait" {
            restart_signal(&store, "SELECT EXISTS(SELECT 1 FROM runtime_events w JOIN runtime_events t
                ON w.task_id=t.task_id AND w.id<t.id
                WHERE w.type='WORKER_WAIT_CHANGED' AND json_extract(w.payload_json,'$.kind')='command'
                AND json_extract(w.payload_json,'$.status')='open' AND t.type='NATIVE_TURN_SETTLED'
                AND json_extract(w.payload_json,'$.channel_id')=json_extract(t.payload_json,'$.channel_id'))").await;
        }
        let read_intent = || {
            store
                .read(|db| {
                    let raw: String = db.query_row(
                        "SELECT result_json FROM runtime_requests WHERE operation='command_run'",
                        [],
                        |r| r.get(0),
                    )?;
                    Ok(serde_json::from_str::<Value>(&raw)?)
                })
                .unwrap()
        };
        let intent = read_intent();
        let handle = &intent["handle"];
        let reference = handle["reference"].as_str().unwrap();
        let identity = handle["identity"].clone();
        let task: String = store
            .read(|db| Ok(db.query_row("SELECT task_id FROM runtime_tasks", [], |r| r.get(0))?))
            .unwrap();
        let output = store.key().directory().join(task).join(".native-output");
        child.kill().await.unwrap();
        assert!(!child.wait().await.unwrap().success());
        // Only fixture-owned processes and data, never a host service/session.
        if scenario == "command-restart-lost" {
            // The supervisor records its payload's process group right after launch.
            tokio::time::timeout(Duration::from_secs(10), async {
                while serde_json::from_slice::<Value>(
                    &std::fs::read(output.join(handle["status"].as_str().unwrap())).unwrap(),
                )
                .unwrap()["group"]
                    .as_i64()
                    .is_none()
                {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
            unsafe {
                libc::kill(identity["pid"].as_u64().unwrap() as i32, libc::SIGKILL);
            }
        } else if scenario == "command-restart-offline" {
            std::fs::write(f.0.join("project/command-release"), "release").unwrap();
            tokio::time::timeout(Duration::from_secs(10), async {
                while serde_json::from_slice::<Value>(
                    &std::fs::read(output.join(handle["status"].as_str().unwrap())).unwrap(),
                )
                .unwrap()["state"]
                    != "finished"
                {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
        }
        child = spawn_service();
        restart_signal(
            &store,
            "SELECT EXISTS(SELECT 1 FROM runtime_events WHERE type='NATIVE_RECOVERY_REQUIRED')",
        )
        .await;
        if scenario == "command-restart-lost" {
            restart_signal(&store,"SELECT EXISTS(SELECT 1 FROM runtime_events WHERE type='NATIVE_COMMAND_RECOVERED' AND json_extract(payload_json,'$.handle_state')='unknown')").await;
            // The Development payload outlives its lost supervisor (no PID namespace) and
            // still waits in its recorded process group: the receipt stays unknown.
            assert_ne!(read_intent()["settled"], true);
            let execution: String = store
                .read(|db| {
                    Ok(
                        db.query_row("SELECT execution_id FROM workspace_executions", [], |r| {
                            r.get(0)
                        })?,
                    )
                })
                .unwrap();
            let mut stream = workspace_service::connect(&socket).await.unwrap();
            workspace_service::write_frame(&mut stream,&json!({"jsonrpc":"2.0","id":99,"method":"executions.control",
                "params":{"projectId":id,"executionId":execution,"requestId":"lost-stop","action":"command_stop","toolCallRef":reference,"reason":"Stop fixture-owned command"}})).await.unwrap();
            let refused = workspace_service::read_frame(&mut stream).await.unwrap();
            assert_eq!(
                refused["error"]["message"],
                "native_command_outcome_unknown"
            );
            // The command was not stoppable by the runtime after losing its
            // supervisor. Release the disposable payload before shutdown; this
            // does not turn the earlier unknown result into execution evidence.
            std::fs::write(f.0.join("project/command-release"), "release").unwrap();
        } else {
            if scenario == "command-restart-stop" {
                let execution: String = store
                    .read(|db| {
                        Ok(db.query_row(
                            "SELECT execution_id FROM workspace_executions",
                            [],
                            |r| r.get(0),
                        )?)
                    })
                    .unwrap();
                rpc(&socket,"executions.control",json!({"projectId":id,"executionId":execution,
                    "requestId":"recovered-stop","action":"command_stop","toolCallRef":reference,"reason":"Stop fixture-owned command"})).await;
            } else {
                std::fs::write(f.0.join("project/command-release"), "release").unwrap();
            }
            restart_signal(&store,"SELECT EXISTS(SELECT 1 FROM runtime_requests WHERE operation='command_run' AND json_extract(result_json,'$.settled')=1)").await;
            let receipt = read_intent();
            assert_eq!(receipt["tool_call_ref"], reference);
            assert_eq!(receipt["large_output_id"], handle["id"]);
            assert!(
                receipt["revision_digest"].is_null(),
                "recovery cannot invent command revision evidence"
            );
            if scenario == "command-restart-stop" {
                assert_eq!(receipt["failure"], "owner_stopped");
                assert_eq!(receipt["complete"], false);
            } else {
                assert_eq!(receipt["exit_code"], 7);
                assert_eq!(receipt["failure"], Value::Null);
                assert_eq!(receipt["byte_count"], 70013);
                assert_eq!(receipt["output_truncated"], true);
                let bytes = std::fs::read(output.join(handle["output"].as_str().unwrap())).unwrap();
                assert!(bytes.starts_with(b"before\n"));
                assert!(bytes.ends_with(b"after\n"));
                store
                    .read(|db| {
                        let (hash, count, code): (String, i64, i64) = db.query_row(
                            "SELECT source_ref,byte_count,exit_code FROM large_outputs WHERE id=?",
                            [handle["id"].as_str().unwrap()],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )?;
                        assert_eq!(hash, format!("{:x}", sha2::Sha256::digest(&bytes)));
                        assert_eq!(count, bytes.len() as i64);
                        assert_eq!(code, 7);
                        Ok(())
                    })
                    .unwrap();
            }
            // Restart once more after settlement: exactly one receipt, no replay.
            child.kill().await.unwrap();
            let _ = child.wait().await.unwrap();
            let held = |store: &Store| {
                store
                    .read(|db| {
                        Ok(db.query_row(
                            "SELECT count(*) FROM runtime_events WHERE type='NATIVE_RECOVERY_REQUIRED'",
                            [],
                            |r| r.get::<_, i64>(0),
                        )?)
                    })
                    .unwrap()
            };
            let before = held(&store);
            child = spawn_service();
            // The project is ready only once this restart's recovery has finished.
            tokio::time::timeout(Duration::from_secs(60), async {
                loop {
                    if let Ok(mut stream) = workspace_service::connect(&socket).await {
                        if workspace_service::write_frame(
                            &mut stream,
                            &json!({"jsonrpc":"2.0","id":1,
                            "method":"projects.status","params":{"projectId":id}}),
                        )
                        .await
                        .is_ok()
                        {
                            if let Ok(reply) = workspace_service::read_frame(&mut stream).await {
                                if reply["result"]["ready"] == true {
                                    break;
                                }
                            }
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("recovery after the second restart");
            // The task is still held for the same reason: the restart records nothing again.
            assert_eq!(held(&store), before);
            assert_eq!(read_intent(), receipt);
            store.read(|db|{
                assert_eq!(db.query_row("SELECT count(*) FROM runtime_events WHERE type='NATIVE_COMMAND_FINISHED'",[],|r|r.get::<_,i64>(0))?,1);
                assert_eq!(db.query_row("SELECT count(*) FROM large_outputs WHERE source_kind='terminal'",[],|r|r.get::<_,i64>(0))?,1);Ok(())
            }).unwrap();
        }
        if scenario == "command-restart-wait" {
            store.read(|db| {
                let resumed: i64 = db.query_row(
                    "SELECT count(*) FROM runtime_events WHERE type='WORKER_CONTINUATION_STARTED'
                      AND json_extract(payload_json,'$.kind')='command'
                      AND json_extract(payload_json,'$.tool_call_ref')=?",
                    [reference], |row| row.get(0),
                )?;
                assert_eq!(resumed, 0, "a dead ACP session cannot receive a continuation");
                Ok(())
            }).unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(f.0.join("project/command-launches")).unwrap(),
            "launch\n"
        );
        store
            .read(|db| {
                assert_eq!(
                    db.query_row(
                        "SELECT count(*) FROM runtime_events WHERE type='NATIVE_COMMAND_STARTED'",
                        [],
                        |r| r.get::<_, i64>(0)
                    )?,
                    1
                );
                Ok(())
            })
            .unwrap();
        let pid = child.id().unwrap() as i32;
        assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
        let stopped = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
        let status = stopped.unwrap_or_else(|_| {
            let tasks = std::fs::read_dir(format!("/proc/{pid}/task")).ok().into_iter().flatten()
                .flatten()
                .map(|entry| (entry.file_name(), std::fs::read_to_string(entry.path().join("wchan")).ok()))
                .collect::<Vec<_>>();
            let group = unsafe { libc::getpgid(pid) };
            let process = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()
                .and_then(|stat| stat.rsplit_once(')').map(|(_, fields)| {
                    fields.split_whitespace().take(6).collect::<Vec<_>>().join(" ")
                }));
            panic!("{scenario}: SIGTERM deadline exceeded, pid={pid}, pgid={group}, stat={process:?}, threads={tasks:?}");
        }).unwrap();
        assert!(status.success(), "{scenario}: SIGTERM exit {status}");
        println!(
            "service SIGKILL {scenario}: durable same command/output identity, observed status, no replay"
        );
        return;
    }
    if checkpoint_pause {
        restart_signal(&store, "SELECT EXISTS(SELECT 1 FROM pending_questions WHERE status='open')").await;
        let execution: String = store.read(|db| {
            Ok(db.query_row("SELECT execution_id FROM workspace_executions", [], |r| r.get(0))?)
        }).unwrap();
        let decisions = rpc(&socket, "workspace", json!({
            "protocol":{"major":1,"minor":8},"projectId":id,"requestId":"checkpoint-question",
            "operation":"decisions.list","target":execution,"cursor":null,"limit":100
        })).await;
        let pending = decisions["items"].as_array().unwrap();
        let [question] = pending.as_slice() else {
            panic!("expected one checkpoint question: {decisions}");
        };
        assert_eq!(question["status"], "pending");
        assert_eq!(question["allowedOperations"], json!(["decisions.answer"]));
        let option = question["options"].as_array().unwrap().iter()
            .find(|option| option["label"] == peer::CHECKPOINT_ANSWER)
            .expect("checkpoint answer option");
        let mut answer = command(id, "decisions.answer", question["decisionId"].clone(),
            "answer-before-pause", json!({
                "executionId":execution,"acpSessionId":question["acpSessionId"],"batchId":null,
                "answers":[{"decisionId":question["decisionId"],"questionId":question["questionId"],
                    "expectedVersion":question["version"],"optionId":option["optionId"],"text":option["label"]}]
            }));
        answer["expectedVersion"] = question["version"].clone();
        answer["ownerEpoch"] = question["ownerEpoch"].clone();
        rpc(&socket, "workspace", answer).await;
        restart_signal(&store,
            "SELECT EXISTS(SELECT 1 FROM runtime_tasks WHERE state='EXECUTING')
                AND (SELECT count(*) FROM runtime_nodes WHERE node_id IN ('work','third') AND status='completed')=2
                AND EXISTS(SELECT 1 FROM runtime_nodes n JOIN delegation_provisioning d
                    ON n.assignment_ref=d.idempotency_key WHERE n.node_id='second' AND d.status='ready')"
        ).await;
    }
    if scenario != "complete" {
        let signal = match scenario {
            "hold" | "hold-ambiguous" | "paused" | "paused-checkpoint" => {
                "SELECT EXISTS(SELECT 1 FROM delegation_provisioning WHERE role_id='worker-general' AND status='ready')"
            }
            "review-hold" => {
                "SELECT EXISTS(SELECT 1 FROM delegation_provisioning WHERE role_id='worker-code-reviewer' AND status='ready')"
            }
            "verify-slow" => {
                "SELECT EXISTS(SELECT 1 FROM runtime_events WHERE type='NATIVE_COMMAND_STARTED')"
            }
            "question" => "SELECT EXISTS(SELECT 1 FROM pending_questions WHERE status='open')",
            _ => unreachable!(),
        };
        restart_signal(&store, signal).await;
        if matches!(scenario, "hold" | "hold-ambiguous" | "paused" | "review-hold") {
            let marker = if scenario != "review-hold" {
                "worker-entered"
            } else {
                "review-entered"
            };
            tokio::time::timeout(Duration::from_secs(5), async {
                while !f.0.join("project").join(marker).exists() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
        }
        if scenario == "paused" || checkpoint_pause {
            let live_checkpoint = checkpoint_pause.then(|| {
                let root = f.0.join("project");
                let git = std::process::Command::new("/usr/bin/git")
                    .args(["status", "--porcelain", "--", "work.txt", "third.txt"])
                    .current_dir(&root)
                    .output().unwrap();
                assert!(git.status.success());
                assert_eq!(git.stdout, b" M work.txt\n?? third.txt\n");
                let checkpoint = pause_checkpoint(&store, &root);
                checkpoint.assert_fixture();
                checkpoint
            });
            let execution: String = store
                .read(|db| {
                    Ok(
                        db.query_row("SELECT execution_id FROM workspace_executions", [], |r| {
                            r.get(0)
                        })?,
                    )
                })
                .unwrap();
            rpc(
                &socket,
                "executions.control",
                json!({"projectId":id,"executionId":execution,
                "requestId":"pause-before-crash","action":"pause"}),
            )
            .await;
            // Pause replies only after the owned pump's processes settled
            // (Python `workspace_api/control.py` answers after `settled`), so a
            // later service death leaves nothing unknown and nothing to replay.
            let settled = |db: &rusqlite::Connection| -> CoreResult<()> {
                let (state, blocker): (String, Option<String>) =
                    db.query_row("SELECT state,blocker FROM runtime_tasks", [], |r| {
                        Ok((r.get(0)?, r.get(1)?))
                    })?;
                assert_eq!((state.as_str(), blocker), ("PAUSED", None));
                for (sql, what) in [
                    (
                        "SELECT count(*) FROM delegation_provisioning WHERE status!='terminated'",
                        "unsettled session",
                    ),
                    (
                        "SELECT count(*) FROM capacity_reservations WHERE state!='released'",
                        "unreleased capacity",
                    ),
                    (
                        "SELECT count(*) FROM trusted_channels WHERE revoked_at IS NULL",
                        "live channel",
                    ),
                    (
                        "SELECT count(*) FROM runtime_events WHERE type='NATIVE_RECOVERY_REQUIRED'",
                        "recovery barrier",
                    ),
                ] {
                    assert_eq!(
                        db.query_row(sql, [], |r| r.get::<_, i64>(0))?,
                        0,
                        "paused task: {what}"
                    );
                }
                Ok(())
            };
            store.read(settled).unwrap();
            let before_checkpoint = if let Some(live) = live_checkpoint {
                let saved = pause_checkpoint(&store, &f.0.join("project"));
                saved.assert_fixture();
                assert_eq!(saved.identity, live.identity);
                assert_eq!(saved.files, live.files, "Pause changed worker files");
                assert_eq!(saved.reports, live.reports, "Pause changed worker reports");
                assert_eq!(saved.effects, live.effects, "Pause replayed a command or answer");
                assert_eq!(saved.answers, live.answers, "Pause changed the retained answer");
                assert_eq!(saved.commands, live.commands, "Pause changed broker receipts");
                Some((pause_history(&socket, id, created["target"].as_str().unwrap()).await, saved))
            } else {
                None
            };
            let before: i64 = store
                .read(|db| {
                    Ok(
                        db.query_row("SELECT count(*) FROM delegation_provisioning", [], |r| {
                            r.get(0)
                        })?,
                    )
                })
                .unwrap();
            child.kill().await.unwrap();
            use std::os::unix::process::ExitStatusExt;
            assert_eq!(child.wait().await.unwrap().signal(), Some(libc::SIGKILL));
            child = spawn_service();
            // Activation reconciles retained tasks before it reports the project ready;
            // `alreadyActive` means the supervisor's activation already did.
            tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    if let Ok(mut stream) = workspace_service::connect(&socket).await {
                        workspace_service::write_frame(
                            &mut stream,
                            &json!({"jsonrpc":"2.0","id":1,
                            "method":"projects.activate","params":{"projectId":id}}),
                        )
                        .await
                        .unwrap();
                        let reply = workspace_service::read_frame(&mut stream).await.unwrap();
                        if reply["result"]["executionHost"] == "rust"
                            || reply["result"]["alreadyActive"] == true
                        {
                            break;
                        }
                        assert_eq!(
                            reply["error"]["message"], "project_activation_running",
                            "{reply}"
                        );
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("restarted service did not activate the project");
            // The hold survives restart unchanged: no session replay, no recovery
            // barrier and no automatic continuation.
            store
                .read(|db| {
                    settled(db)?;
                    assert_eq!(
                        db.query_row("SELECT count(*) FROM delegation_provisioning", [], |r| r
                            .get::<_, i64>(0))?,
                        before,
                        "paused session replayed"
                    );
                    Ok(())
                })
                .unwrap();
            if let Some((history, saved)) = &before_checkpoint {
                let reopened = rpc(&socket, "native.board", json!({
                    "protocol":{"major":2,"mapping":2},"requestId":"reopen-after-kill","projectId":id,
                    "operation":"tasks.board","payload":{"id":id}
                })).await;
                let row = reopened["data"]["value"]["items"].as_array().unwrap().iter()
                    .find(|row| row["taskId"] == created["target"])
                    .expect("same draft on reopened board");
                assert_eq!(row["executionId"], execution);
                assert_eq!(&pause_checkpoint(&store, &f.0.join("project")), saved);
                assert_eq!(&pause_history(&socket, id, created["target"].as_str().unwrap()).await, history);
            }
            // Only an explicit owner Resume continues. The runtime may finish
            // without a second coordinator on the clean synthesis path.
            std::fs::write(f.0.join("project/scenario.txt"), "complete").unwrap();
            let version: i64 = store
                .read(|db| {
                    Ok(db.query_row(
                        "SELECT t.version FROM workspace_tasks t JOIN workspace_executions e USING(task_id)",
                        [],
                        |r| r.get(0),
                    )?)
                })
                .unwrap();
            rpc(
                &socket,
                "executions.control",
                json!({"projectId":id,"executionId":execution,"requestId":"resume-after-crash",
                "action":"resume","expectedVersion":version.to_string()}),
            )
            .await;
            restart_signal(
                &store,
                "SELECT EXISTS(SELECT 1 FROM runtime_tasks WHERE state='COMPLETED')",
            )
            .await;
            store
                .read(|db| {
                    assert!(
                        db.query_row("SELECT count(*) FROM delegation_provisioning", [], |r| r.get::<_, i64>(0))?
                            > before,
                        "Resume did not start a fresh session"
                    );
                    assert_eq!(
                        db.query_row("SELECT count(*) FROM delegation_provisioning WHERE status!='terminated'", [], |r| r.get::<_, i64>(0))?,
                        0
                    );
                    Ok(())
                })
                .unwrap();
            if let Some((_, saved)) = &before_checkpoint {
                saved.assert_resumed(&pause_checkpoint(&store, &f.0.join("project")));
                println!("checkpoint pause/restart: retained task, reports, conversation and file effects; interrupted worker continued with a fresh attempt and channel; completed broker command and delivered owner answer were not replayed");
            }
            unsafe {
                libc::kill(child.id().unwrap() as i32, libc::SIGTERM);
            }
            assert!(tokio::time::timeout(Duration::from_secs(5), child.wait())
                .await
                .unwrap()
                .unwrap()
                .success());
            println!(
                "service SIGKILL after settled Pause: hold retained without recovery barrier or replay; explicit Resume completed"
            );
            return;
        }
        let before: i64 = store
            .read(|db| {
                Ok(
                    db.query_row("SELECT count(*) FROM delegation_provisioning", [], |r| {
                        r.get(0)
                    })?,
                )
            })
            .unwrap();
        let project = f.0.join("project").canonicalize().unwrap();
        let peer_exit_gate = project.join(".git/restart-peer-exit-gate");
        let project_process_running = || {
            std::fs::read_dir("/proc").unwrap().any(|entry| {
                let entry = entry.unwrap();
                entry.file_name().to_string_lossy().parse::<u32>().is_ok()
                    && std::fs::read_link(entry.path().join("cwd"))
                        .is_ok_and(|cwd| cwd.starts_with(&project))
            })
        };
        if matches!(scenario, "hold" | "hold-ambiguous") {
            std::fs::write(&peer_exit_gate, "").unwrap();
        }
        child.kill().await.unwrap();
        assert!(!child.wait().await.unwrap().success());
        if scenario == "hold" {
            // Reaping the service doesn't reap its engine peers or their relays.
            // The safe restart must observe their absence, not assume it.
            assert!(project_process_running(), "fixture did not hold an old peer");
            std::fs::remove_file(&peer_exit_gate).unwrap();
            tokio::time::timeout(Duration::from_secs(5), async {
                while project_process_running() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("old fixture peers did not exit after the service was killed");
        }
        // A real SIGKILL and observed child wait, not a synthetic host reopen.
        let last_attempt: i64 = store
            .read(|db| {
                Ok(db.query_row(
                    "SELECT coalesce(max(rowid),0) FROM delegation_provisioning",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        let old_worker = matches!(scenario, "hold" | "hold-ambiguous").then(|| {
            store.read(|db| {
                Ok(db.query_row(
                    "SELECT p.task_id,p.attempt_id,p.channel_id,p.engine_session_ref,n.revision,n.node_id
                     FROM delegation_provisioning p JOIN runtime_nodes n
                        ON n.task_id=p.task_id AND n.assignment_ref=p.idempotency_key
                     JOIN runtime_tasks t ON t.task_id=n.task_id AND t.revision=n.revision
                     WHERE p.role_id='worker-general' AND p.status='ready'",
                    [], |r| Ok((r.get::<_, String>(0)?,r.get::<_, String>(1)?,r.get::<_, String>(2)?,
                                r.get::<_, String>(3)?,r.get::<_, i64>(4)?,r.get::<_, String>(5)?)),
                )?)
            }).unwrap()
        });
        // The test and its service child see the same shared /proc from the
        // same restriction context. Classify independently of the stored decision.
        let observe = || {
            Service::recovery_process_observation(
                std::slice::from_ref(&project),
            )
            .expect("could not identify recovery process candidates")
        };
        let opaque_before = (scenario == "hold").then(|| {
            let (visible, opaque) = observe();
            assert!(!visible, "the old project engine is still visible before restart");
            opaque
        });
        child = spawn_service();
        // A worker question keeps its own wait (a recovery barrier); anything else
        // resumes in its state on the same rung (a restart is infrastructure), or, while
        // a process or command is unconfirmed, is a continuation the runtime relaunches.
        restart_signal(
            &store,
            "SELECT EXISTS(SELECT 1 FROM runtime_events WHERE type IN ('NATIVE_RECOVERY_REQUIRED','AUTOMATIC_CONTINUATION') OR (type='NATIVE_RECOVERY_RESUMED' AND json_extract(payload_json,'$.restart_resume')=1))",
        )
        .await;
        let opaque_restart = opaque_before.is_some_and(|before| {
            let (_, after) = observe();
            assert_eq!(
                before, after,
                "opaque process identities changed across the recovery decision"
            );
            !before.is_empty()
        });
        store.read(|db| {
            // The interrupted sessions are never replayed: no earlier attempt is live again.
            assert_eq!(db.query_row("SELECT count(*) FROM delegation_provisioning WHERE rowid<=? AND status='ready'",[last_attempt],|r|r.get::<_,i64>(0))?,0,"unknown session replayed");
            assert!(db.query_row("SELECT count(*) FROM delegation_provisioning",[],|r|r.get::<_,i64>(0))?>=before);
            if scenario!="question" {
                let resumed:i64=db.query_row("SELECT count(*) FROM runtime_events WHERE type='NATIVE_RECOVERY_RESUMED' AND json_extract(payload_json,'$.restart_resume')=1",[],|r|r.get(0))?;
                if resumed==0 {
                    let reason:String=db.query_row("SELECT json_extract(payload_json,'$.reason') FROM runtime_events WHERE type='AUTOMATIC_CONTINUATION' ORDER BY id LIMIT 1",[],|r|r.get(0))?;
                    assert!(matches!(reason.as_str(),"native_verification_outcome_unknown"|"native_session_outcome_unknown"|"native_service_interrupted"),"{scenario}: {reason}");
                }
                assert_eq!(db.query_row("SELECT count(*) FROM runtime_events WHERE type='AUTOMATIC_PAUSED'",[],|r|r.get::<_,i64>(0))?,0);
                assert_eq!(db.query_row("SELECT count(*) FROM pending_questions WHERE status='open'",[],|r|r.get::<_,i64>(0))?,0);
            }
            if scenario=="question" {
                let (state,blocker):(String,String)=db.query_row("SELECT state,blocker FROM runtime_tasks",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
                assert_eq!(state,"RECOVERING");
                assert_eq!(blocker,"native_session_outcome_unknown");
                assert_eq!(db.query_row("SELECT count(*) FROM delegation_provisioning",[],|r|r.get::<_,i64>(0))?,before,"unknown session replayed");
                assert_eq!(db.query_row("SELECT count(*) FROM trusted_channels WHERE revoked_at IS NULL",[],|r|r.get::<_,i64>(0))?,0);
                assert_eq!(db.query_row("SELECT count(*) FROM pending_questions WHERE status='open'",[],|r|r.get::<_,i64>(0))?,1);
                let payload:String=db.query_row("SELECT payload_json FROM runtime_events WHERE type='WORKER_WAIT_CHANGED' ORDER BY id DESC LIMIT 1",[],|r|r.get(0))?;
                let wait:Value=serde_json::from_str(&payload)?;
                assert_eq!(wait["status"],"open");
                assert_eq!(wait["continuation_required"],true);
            }
            Ok(())
        }).unwrap();
        if scenario == "hold-ambiguous" || opaque_restart {
            if scenario == "hold-ambiguous" {
                assert!(project_process_running(), "fixture did not hold an old peer");
            }
            let (task, attempt, channel, _, _, _) = old_worker.as_ref().unwrap();
            store.read(|db| {
                assert_eq!(db.query_row("SELECT count(*) FROM delegation_provisioning", [], |r| r.get::<_, i64>(0))?, before, "replacement provisioned with unconfirmed liveness");
                assert!(db.query_row(
                    "SELECT EXISTS(
                        SELECT 1 FROM delegation_provisioning d
                        JOIN capacity_reservations c USING(attempt_id)
                        JOIN trusted_channels ch ON ch.channel_id=d.channel_id
                        JOIN runtime_events e ON e.task_id=d.task_id, json_each(e.payload_json,'$.attempts') a
                        WHERE d.task_id=? AND d.attempt_id=? AND ch.channel_id=? AND ch.revoked_at IS NOT NULL
                          AND d.status='ambiguous' AND c.state='ambiguous'
                          AND e.type='NATIVE_PROCESS_UNCONFIRMED' AND a.value=d.attempt_id)",
                    (task, attempt, channel), |r| r.get::<_, bool>(0),
                )?);
                assert!(db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM runtime_events WHERE task_id=? AND type='NATIVE_RECOVERY_REQUIRED'
                        AND json_extract(payload_json,'$.reason')='native_session_outcome_unknown')",
                    [task], |r| r.get::<_, bool>(0),
                )?);
                assert_eq!(db.query_row("SELECT count(*) FROM trusted_channels WHERE revoked_at IS NULL", [], |r| r.get::<_,i64>(0))?,0);
                Ok(())
            }).unwrap();
            if opaque_restart {
                println!("stable opaque candidate across real service restart: old channel fenced, no replacement; confirmed exit covered by the controlled-process test");
            } else {
                // Keep the peer live until the restarted service is stopped below.
                println!("live old fixture peer: restart fenced its channel and did not provision a replacement");
            }
        }
        if scenario == "hold" && !opaque_restart {
            let (task, attempt, channel, session, revision, node) = old_worker.as_ref().unwrap();
            tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    let ready = store.read(|db| {
                        Ok(db.query_row(
                            "SELECT EXISTS(SELECT 1 FROM delegation_provisioning p
                             JOIN runtime_events e ON e.task_id=p.task_id AND e.type='NATIVE_SESSION_CONFIGURED'
                                AND json_extract(e.payload_json,'$.channel_id')=p.channel_id
                             WHERE p.rowid>? AND p.task_id=? AND p.role_id='worker-general' AND p.status='ready')",
                            (last_attempt, task), |r| r.get::<_, bool>(0),
                        )?)
                    }).unwrap();
                    if ready {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }).await.expect("clear process observations did not yield a ready replacement");
            store.read(|db| {
                assert!(db.query_row(
                    "SELECT EXISTS(
                        SELECT 1 FROM delegation_provisioning d
                        JOIN trusted_channels ch ON ch.channel_id=d.channel_id
                        JOIN capacity_reservations c USING(attempt_id)
                        JOIN runtime_events e ON e.task_id=d.task_id, json_each(e.payload_json,'$.delegations') a
                        WHERE d.task_id=? AND d.attempt_id=? AND d.channel_id=? AND d.engine_session_ref=?
                          AND ch.revoked_at IS NOT NULL AND d.status='terminated'
                          AND c.state='released' AND c.release_observation='no_engine_process'
                          AND e.type='NATIVE_PROCESS_SETTLED'
                          AND json_extract(e.payload_json,'$.evidence')='service_gone_and_no_engine_process_in_project'
                          AND json_extract(a.value,'$.attempt')=d.attempt_id)",
                    (task, attempt, channel, session), |r| r.get::<_, bool>(0),
                )?);
                assert_eq!(db.query_row(
                    "SELECT count(*) FROM delegation_provisioning WHERE task_id=? AND rowid>? AND role_id='worker-general'",
                    (task, last_attempt), |r| r.get::<_, i64>(0),
                )?, 1);
                let (fresh_attempt, fresh_channel): (String, String) = db.query_row(
                    "SELECT p.attempt_id,p.channel_id FROM runtime_nodes n
                     JOIN delegation_provisioning p ON p.task_id=n.task_id AND p.idempotency_key=n.assignment_ref
                     JOIN trusted_channels ch ON ch.channel_id=p.channel_id AND ch.attempt_id=p.attempt_id
                     JOIN runtime_events e ON e.task_id=p.task_id AND e.type='NATIVE_SESSION_CONFIGURED'
                        AND json_extract(e.payload_json,'$.engine_session_ref')='native:'||p.attempt_id||':'||p.engine_session_ref
                        AND json_extract(e.payload_json,'$.channel_id')=ch.channel_id
                     WHERE n.task_id=? AND n.revision=? AND n.node_id=? AND p.rowid>?
                        AND p.status='ready' AND ch.revoked_at IS NULL AND length(p.engine_session_ref)>0",
                    (task, revision, node, last_attempt), |r| Ok((r.get(0)?,r.get(1)?)),
                )?;
                assert_ne!(&fresh_attempt, attempt);
                assert_ne!(&fresh_channel, channel);
                Ok(())
            }).unwrap();
            // Release only the fixture peer. No owner Resume/Retry RPC was sent.
            std::fs::write(f.0.join("project/scenario.txt"), "complete").unwrap();
            restart_signal(
                &store,
                "SELECT EXISTS(SELECT 1 FROM runtime_tasks WHERE state='COMPLETED')",
            ).await;
            println!("live service SIGKILL: replacement worker ran automatically and the task completed without an owner action");
        }
        unsafe {
            libc::kill(child.id().unwrap() as i32, libc::SIGTERM);
        }
        assert!(tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success());
        println!(
            "service SIGKILL during {scenario}: no session/command replay; a continuation (or the question's own wait) carries the unknown outcome"
        );
        return;
    }
    tokio::time::timeout(Duration::from_secs(20),async {
        loop {
            let state:String=store.read(|db|Ok(db.query_row("SELECT state FROM runtime_tasks",[],|r|r.get(0))?)).unwrap();
            if state=="COMPLETED" {break;}
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap_or_else(|_| {
        let diag=store.read(|db|Ok(db.query_row("SELECT coalesce(group_concat(type||':'||payload_json),'') FROM runtime_events WHERE type IN ('NATIVE_DRIVER_STOPPED','NATIVE_SESSION_START_FAILED')",[],|r|r.get::<_,String>(0))?)).unwrap();
        panic!("binary native task did not complete: {diag}");
    });
    store.read(|db| {
        assert!(db.query_row("SELECT EXISTS(SELECT 1 FROM runtime_events WHERE type='TASK_CREATED' AND json_extract(payload_json,'$.execution_host')='rust')",[],|r|r.get::<_,bool>(0))?);
        assert_eq!(db.query_row("SELECT count(*) FROM delegation_provisioning WHERE status!='terminated'",[],|r|r.get::<_,i64>(0))?,0);
        Ok(())
    }).unwrap();
    unsafe {
        libc::kill(child.id().unwrap() as i32, libc::SIGTERM);
    }
    assert!(tokio::time::timeout(Duration::from_secs(5), child.wait())
        .await
        .unwrap()
        .unwrap()
        .success());
    println!(
        "built service binary: native create/start/review/verify/completion through socket; private HOME/XDG, PATH fake engine"
    );
}
async fn maintenance_admission() {
    let f = Fixture::new();
    let service = Service::bind_native(f.config(), Arc::new(Routes))
        .await
        .unwrap();
    let registered = service
        .register(&f.0.join("project"), "Fixture")
        .await
        .unwrap();
    let id = registered["projectId"].as_str().unwrap();
    service.activate(id).await.unwrap();
    let created = service
        .workspace(command(
            id,
            "tasks.create",
            json!(id),
            "create-maintenance",
            json!({"description":"Held before any engine dispatch"}),
        ))
        .await
        .unwrap();
    let job_id = "b".repeat(32);
    let job = f.0.join("state/maintenance").join(&job_id);
    std::fs::create_dir_all(&job).unwrap();
    for dir in [&job, job.parent().unwrap()] {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    std::fs::write(
        job.join("status.json"),
        json!({"kind":"install","phase":"unknown","updated":0}).to_string(),
    )
    .unwrap();
    let start = command(
        id,
        "tasks.start",
        created["target"].clone(),
        "start-maintenance",
        json!({}),
    );
    assert_eq!(
        service.workspace(start).await.unwrap_err().to_string(),
        "maintenance_busy"
    );
    for action in ["resume", "retry", "prompt", "rerun_check"] {
        let request = json!({"projectId":id,"executionId":"unknown","requestId":format!("maintenance-{action}"),"action":action});
        assert_eq!(
            service
                .control_execution(request)
                .await
                .unwrap_err()
                .to_string(),
            "maintenance_busy"
        );
    }
    let store = f.store();
    store
        .read(|db| {
            for table in [
                "runtime_tasks",
                "workspace_starts",
                "workspace_executions",
                "delegation_provisioning",
            ] {
                assert_eq!(
                    db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                        .get::<_, i64>(0))?,
                    0
                );
            }
            Ok(())
        })
        .unwrap();
    let stop = json!({"projectId":id,"executionId":"unknown","requestId":"maintenance-stop","action":"pause"});
    assert_ne!(
        service
            .control_execution(stop)
            .await
            .unwrap_err()
            .to_string(),
        "maintenance_busy"
    );
    service.stop().await.unwrap();
    println!(
        "native maintenance: Start/resume/retry/prompt/rerun hold, Stop remains available; no engine or task admission"
    );
}


async fn worktree_fixture_peer() {
    use cortex_engine::wire::{read_frame, write_frame};
    use tokio::io::BufReader;
    let mut input = BufReader::new(tokio::io::stdin());
    let mut output = tokio::io::stdout();
    let mut server = Value::Null;
    let options = json!([
        {"id":"model","currentValue":"fixture-model","options":[{"value":"fixture-model"}]},
        {"id":"mode","currentValue":"default","options":[{"value":"default"}]}
    ]);
    while let Some(frame) = read_frame(&mut input).await.unwrap() {
        let call_id = &frame["id"];
        if call_id.is_null() { continue; }
        let params = &frame["params"];
        let result = match frame["method"].as_str() {
            Some("initialize") => json!({"protocolVersion":1}),
            Some("session/new") => {
                let cwd = std::env::current_dir().unwrap();
                assert_eq!(params["cwd"], json!(cwd));
                server = params["mcpServers"][0].clone();
                json!({"sessionId":"fixture","configOptions":options})
            }
            Some("session/set_config_option") => json!({"configOptions":options}),
            Some("session/prompt") => {
                if let Ok(expected) = std::fs::read_to_string("expected-attachment.txt") {
                    assert!(carries_text(&params["prompt"], &expected));
                    let other = if expected.ends_with("first") { "second" } else { "first" };
                    assert!(!carries_text(&params["prompt"], &format!("Scoped attachment {other}")));
                    write_frame(&mut output, &json!({"jsonrpc":"2.0","id":call_id,
                        "result":{"stopReason":"end_turn"}})).await.unwrap();
                    continue;
                }
                let Some(calls) = params["prompt"].as_array().and_then(|blocks| {
                    blocks.iter().rev().find_map(|block| {
                        let text = block["text"].as_str()?;
                        serde_json::from_str::<Vec<Value>>(text.rsplit_once("\n\n")?.1).ok()
                    })
                }) else {
                    write_frame(&mut output,&json!({"jsonrpc":"2.0","id":call_id,
                        "result":{"stopReason":"max_turn_requests"}})).await.unwrap();
                    continue;
                };
                write_frame(&mut output,&json!({"jsonrpc":"2.0","method":"session/update",
                    "params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_message_chunk",
                    "content":{"type":"text","text":"Fixture call starting"}}}})).await.unwrap();
                let mut relay = tokio::process::Command::new(server["command"].as_str().unwrap())
                    .arg(server["args"][0].as_str().unwrap())
                    .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped())
                    .kill_on_drop(true).spawn().unwrap();
                let mut stdin = relay.stdin.take().unwrap();
                let mut stdout = BufReader::new(relay.stdout.take().unwrap());
                let mut observed = true;
                for (index, call) in calls.into_iter().map(fixture_defaults).enumerate() {
                    if write_frame(&mut stdin, &json!({"jsonrpc":"2.0","id":index+1,
                        "method":"tools/call","params":call})).await.is_err() {
                        observed = false;
                        break;
                    }
                    write_frame(&mut output,&json!({"jsonrpc":"2.0","method":"session/update",
                        "params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_message_chunk",
                        "content":{"type":"text","text":format!("Fixture call sent {index}")}}}})).await.unwrap();
                    let reply = read_frame(&mut stdout).await.ok().flatten().unwrap_or_else(|| {
                        json!({"error":{"message":format!("relay_closed_at_{index}"),"code":-32000}})
                    });
                    if reply["error"].is_object() || reply["result"]["isError"] == true {
                        // Only fixture-safe error tokens; no body, credentials or endpoint.
                        let code = reply["result"]["structuredContent"]["code"].as_str()
                            .or(reply["error"]["message"].as_str()).unwrap_or("unknown");
                        write_frame(&mut output,&json!({"jsonrpc":"2.0","method":"session/update",
                            "params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_message_chunk",
                            "content":{"type":"text","text":format!("Fixture call refused: {code}")}}}})).await.unwrap();
                        observed = false;
                        break;
                    }
                }
                let _ = relay.kill().await;
                json!({"stopReason":if observed {"end_turn"} else {"refusal"}})
            }
            _ => continue,
        };
        write_frame(&mut output,&json!({"jsonrpc":"2.0","id":call_id,"result":result})).await.unwrap();
    }
}

async fn bound_worktree_journey(attachment_store: Option<&cortex_core::store::StoreRoot>) {
    use cortex_core::workspace::{create_draft, start_native_worktree, worktrees::resolve};
    use workspace_service::native_sessions::{NativeHost, SessionRole};
    let f = Fixture::new();
    let root = f.0.join("project").canonicalize().unwrap();
    let trees = root.parent().unwrap().join("trees");
    std::fs::create_dir(&trees).unwrap();
    let home = f.0.join("fake-home");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    let git = |path: &Path, argv: &[&str]| {
        let o = std::process::Command::new("/usr/bin/git")
            .env_clear().env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(path).args(["-c", "core.hooksPath=/dev/null"]).args(argv)
            .output().unwrap();
        assert!(o.status.success(), "{argv:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_owned()
    };
    git(&root, &["symbolic-ref","HEAD","refs/heads/main"]);
    git(&root, &["config", "user.name", "Fixture"]);
    git(&root, &["config", "user.email", "fixture@example.invalid"]);
    std::fs::write(root.join(".gitignore"), ".cortex/\n.cortex-dev/\nlocal.tmp\n").unwrap();
    git(&root, &["add", "--", "work.txt", ".gitignore"]);
    git(&root, &["commit", "-qm", "Baseline"]);
    git(&root, &["branch", "backup"]);
    let service = Service::bind_native(f.config(), Arc::new(Routes)).await.unwrap();
    let registered = service.register(&root, "Worktree fixture").await.unwrap();
    let id = registered["projectId"].as_str().unwrap();
    let call = |op: &str, params: Value| {
        let service = service.clone();
        let request = serde_json::from_value(json!({"op":op,"projectId":id,"params":params})).unwrap();
        async move { service.machine(request).await.unwrap() }
    };
    let key = if let Some(attachment_store) = attachment_store {
        attachment_store.project_key(&root).unwrap()
    } else {
        cortex_core::ProjectKey::new(&root, if workspace_protocol::channel::current().is_dev() {
            cortex_core::StoreChannel::Dev
        } else { cortex_core::StoreChannel::Release }).unwrap()
    };
    let reader_key = key.clone();
    let state = f.0.join("state");
    let host = tokio::task::spawn_blocking(move || NativeHost::open_workspace(key, Default::default(), state)).await.unwrap().unwrap();
    let store = Store::open(reader_key, OpenMode::RuntimeValidate).unwrap();
    let actor = format!("uid:{}", unsafe { libc::getuid() });
    store.write(|db| {
        db.execute("INSERT INTO workspace_projects VALUES (?,?,?,'fixture',1)", (id,root.to_str(),&actor))?;
        Ok(())
    }).unwrap();
    let exe = std::env::current_exe().unwrap();
    let route = |mode: &str| SessionRoute {
        launch: EngineLaunch {
            engine: EngineKind::Claude, executable: exe.clone(), args: vec![mode.into()],
            cwd:root.clone(), native_home:home.clone(), credential_directory:home.join(".claude"),
            base_environment: [("PATH".into(), "/usr/bin:/bin".into())].into(),
            codex_launcher:None, confinement:None,
        },
        relay:exe.clone(), broker_parent:store.key().directory(),
        connection:"worktree-fake".into(), connection_limit:4, model:"fixture-model".into(),
        parameters:Default::default(), instructions:"Offline worktree fixture.".into(),
        deadline:Duration::from_secs(10),
    };
    let refusals = |task: &str| store.read(|db| {
        let mut q = db.prepare("SELECT h.text FROM host_transcript h JOIN acp_host_sessions s USING(session_id)
            WHERE s.task_id=? AND h.text LIKE 'Fixture call%'")?;
        let rows = q.query_map([task], |r| r.get::<_,String>(0))?.collect::<Result<Vec<_>,_>>()?;
        Ok(rows)
    }).unwrap();
    let mut runs = Vec::new();
    for label in ["first", "second"] {
        let mut create = command(id, "tasks.create", json!(id), label,
            json!({"description":format!("Worktree {label}"),"checkout":{"kind":"worktree"}}));
        create["actorId"] = json!(actor);
        let created = create_draft(&store,id,&actor,&create).unwrap().receipt;
        let draft = created["target"].as_str().unwrap().to_owned();
        // The public rollout flag is intentionally off at this stage. Exercise the
        // same trusted admission directly, then only production driver/gateway calls.
        let mut start = command(id, "tasks.start", json!(draft), &format!("start-{label}"), json!({}));
        start["actorId"] = json!(actor);
        let admitted = start_native_worktree(&store, id, &actor, &start, &trees).unwrap();
        let task = admitted["task"].as_str().unwrap().to_owned();
        let owner = cortex_core::ownership::OwnerEpoch {
            owner: admitted["owner"]["owner"].as_str().unwrap().into(),
            epoch: admitted["owner"]["epoch"].as_i64().unwrap()
        };
        let w = resolve(&store,&task,&owner).unwrap().worktree.unwrap();
        if attachment_store.is_some() {
            use cortex_core::input::{retain_for_answer, Block, Capture};
            let text = format!("Scoped attachment {label}");
            std::fs::write(w.path.join("expected-attachment.txt"), &text).unwrap();
            retain_for_answer(&store, &task, label, "Fixture attachment", &Capture {
                blocks: vec![Block {
                    index: 0,
                    kind: "resource".into(),
                    mime: Some("text/plain".into()),
                    name: Some("scope.txt".into()),
                    uri: None,
                    availability: "stored".into(),
                    reason: None,
                    body: Some(text.into_bytes()),
                }],
            }).unwrap();
            let session = host.dispatch(task.clone(), owner, SessionRole::Coordinator, route("worktree-fixture-peer")).await.unwrap();
            let turn = session.prompt("Inspect the scoped attachment.").await.unwrap();
            assert_eq!(turn.stop_reason, "end_turn");
            session.shutdown().await.unwrap();
            continue;
        }
        std::fs::write(w.path.join("expected.txt"), label).unwrap();
        git(&w.path, &["add", "--", "expected.txt"]);
        git(&w.path, &["commit", "-qm", "Checkout-specific verification fixture"]);
        eprintln!("worktree fixture: planning {label}");
        let session = host.dispatch(task.clone(),owner.clone(),SessionRole::Coordinator,route("worktree-fixture-peer")).await.unwrap();
        let plan = json!({"name":"plan_submit","arguments":{"request_key":"plan","plan":{
            "tasks":[{"id":"work","role":"general","objective":"Edit work.txt","dependencies":[],"scope":["work.txt"],"model":"auto"}],
            "verification":[["/usr/bin/cmp","expected.txt","work.txt"]]
        }}});
        let turn = tokio::time::timeout(Duration::from_secs(15), session.prompt(&json!([plan]).to_string()))
            .await.expect("plan prompt timeout").unwrap();
        assert_eq!(turn.stop_reason, "end_turn", "{:?}", refusals(&task));
        eprintln!("worktree fixture: plan turn returned {label}");
        session.shutdown().await.unwrap();
        let step = host.advance(task.clone(),owner.clone()).await.unwrap();
        let assignment = step["assignments"][0]["assignment_ref"].as_str().unwrap_or_else(|| panic!("{step}"));
        let worker = host.dispatch(task.clone(),owner.clone(),SessionRole::Worker { assignment:assignment.into() },route("worktree-fixture-peer")).await.unwrap();
        eprintln!("worktree fixture: worker claimed {label}");
        runs.push((label, draft, task, owner, w, worker));
    }
    if attachment_store.is_some() {
        tokio::task::spawn_blocking(move || drop(host)).await.unwrap();
        service.stop().await.unwrap();
        return;
    }
    assert_ne!(runs[0].4.path, runs[1].4.path);
    let report = "# Fixture report\n\n## Evidence and work\nEdited work.txt in the disposable worktree.\n\n## Verification\nRuntime verification follows.\n\n## Risks and remaining work\nNo live checks.";
    for (label, _, task, _, _, worker) in &runs {
        let request = json!([
            {"name":"project_read","arguments":{"path":"work.txt"}},
            {"name":"project_edit","arguments":{"path":"work.txt","edits":[{"old_string":"before","new_string":label}],"request_key":"edit"}},
            {"name":"result_submit","arguments":{"report":report,"summary":"Edited the fixture.","checks":[],"request_key":"result"}}
        ]);
        let turn = tokio::time::timeout(Duration::from_secs(15), worker.prompt(&request.to_string()))
            .await.unwrap_or_else(|_| panic!("{label}: worker prompt timed out"));
        // The worker may be revoked after its publication commits. The review
        // consumes the actual retained report, not the fake peer's stop reason.
        let completed = store.read(|db| Ok(db.query_row(
            "SELECT count(*) FROM runtime_events WHERE task_id=? AND type='WORKER_COMPLETED'
             AND json_type(payload_json,'$.result.report_ref')='text'",
            [task], |r| r.get::<_, i64>(0),
        )?)).unwrap();
        assert_eq!(completed, 1, "{label}: turn {:?}: {:?}", turn.as_ref().map(|t| &t.stop_reason), refusals(task));
    }
    eprintln!("worktree fixture: both worker turns returned");
    let snap = call("repo.snapshot", json!({})).await;
    assert_eq!(snap["ok"], true, "{snap}");
    for (label, draft, _, _, w, _) in &runs {
        let changes = snap["result"]["taskDiffs"][draft].to_string();
        assert!(changes.contains(label), "{draft} {changes}");
        let other = if *label == "first" { "second" } else { "first" };
        assert!(!changes.contains(other), "{draft} {changes}");
        let code = call("repo.file", json!({"checkoutId":w.id, "file":"work.txt", "taskId":draft})).await;
        assert_eq!(code["result"]["text"], *label, "{code}");
        let denied = call("repo.file.save", json!({"checkoutId":w.id,"taskId":draft,
            "file":"work.txt","revision":code["result"]["revision"],"text":"must not write"})).await;
        assert_eq!(denied["code"], "edit_lease_lost", "{denied}");
        let wrong = call("repo.file", json!({"checkoutId":format!("{id}:main"),"taskId":draft,"file":"work.txt"})).await;
        assert_eq!(wrong["code"], "worktree_binding_invalid", "{wrong}");
        assert_eq!(std::fs::read_to_string(w.path.join("work.txt")).unwrap(), *label);
    }
    assert_eq!(std::fs::read_to_string(root.join("work.txt")).unwrap(), "before");
    for (label, draft, task, owner, w, worker) in runs {
        worker.shutdown().await.unwrap();
        let step = host.advance(task.clone(),owner.clone()).await.unwrap();
        let brief = &step["assignments"][0];
        assert_eq!(brief["stage"], "review", "{step}");
        let packet = brief["review_packet"].to_string();
        assert!(packet.contains("work.txt"), "{packet}");
        eprintln!("worktree fixture: reviewing {label}");
        let reviewer = host.dispatch(task.clone(),owner.clone(),
            SessionRole::Worker { assignment:brief["assignment_ref"].as_str().unwrap().into() },route("worktree-fixture-peer")).await.unwrap();
        let worker_report: String = store.read(|db| Ok(db.query_row(
            "SELECT json_extract(result_json,'$.report_ref') FROM runtime_nodes WHERE task_id=? AND stage='execution'",
            [&task], |r| r.get(0),
        )?)).unwrap();
        let mut review_report = "# Fixture review".to_owned();
        for section in brief["report"]["sections"].as_array().unwrap() {
            if section["required"] == true {
                review_report.push_str(&format!("\n\n{}\nObserved the fixture's changed bytes and report.", section["heading"].as_str().unwrap()));
            }
        }
        let calls = json!([
            {"name":"project_read","arguments":{"path":"work.txt"}},
            {"name":"read_report","arguments":{"report_id":worker_report}},
            {"name":"result_submit","arguments":{"report":review_report,"summary":"Approved the checkout.","checks":[],"request_key":"verdict","verdict":"APPROVE","findings":[]}}
        ]);
        let turn = tokio::time::timeout(Duration::from_secs(15), reviewer.prompt(&calls.to_string()))
            .await.expect("review prompt timeout");
        let verdict: Option<String> = store.read(|db| Ok(db.query_row(
            "SELECT json_extract(result_json,'$.verdict') FROM runtime_nodes WHERE task_id=? AND stage='review'",
            [&task], |r| r.get(0),
        )?)).unwrap();
        assert_eq!(verdict.as_deref(), Some("APPROVE"), "{label}: {:?}: {:?}", turn.as_ref().map(|t| &t.stop_reason), refusals(&task));
        reviewer.shutdown().await.unwrap();
        host.advance(task.clone(),owner.clone()).await.unwrap();
        let receipt = store.read(|db| {
            let raw: String = db.query_row("SELECT payload_json FROM runtime_events WHERE task_id=? AND type='VERIFICATION_PASSED' ORDER BY id DESC LIMIT 1",
                [&task], |r| r.get(0))?;
            Ok(serde_json::from_str::<Value>(&raw)?)
        }).unwrap();
        assert_eq!(receipt["checks"][0]["cwd"], json!(w.path));
        assert_eq!(receipt["checks"][0]["checkout"]["id"], w.id);
        assert_eq!(receipt["checks"][0]["task"], task);
        store.read(|db| {
            use cortex_core::workspace::worktrees::receipt_matches;
            let check = &receipt["checks"][0];
            assert!(receipt_matches(db, &task, check, true)?);
            let mut wrong = check.clone();
            wrong["cwd"] = json!(root);
            assert!(!receipt_matches(db, &task, &wrong, true)?);
            wrong = check.clone();
            wrong["checkout"]["owner_epoch"] = json!(owner.epoch + 1);
            assert!(!receipt_matches(db, &task, &wrong, true)?);
            // An outside_command receipt names no checkout; its cwd inside the task
            // checkout binds it, a cwd elsewhere never does.
            let mut outside = check.clone();
            outside.as_object_mut().unwrap().remove("checkout");
            outside["cwd"] = json!(w.path.join("sub"));
            cortex_core::workspace::worktrees::bind_outside_receipt(db, &task, &mut outside)?;
            assert!(receipt_matches(db, &task, &outside, false)?);
            let mut elsewhere = outside.clone();
            elsewhere.as_object_mut().unwrap().remove("checkout");
            elsewhere["cwd"] = json!(root);
            cortex_core::workspace::worktrees::bind_outside_receipt(db, &task, &mut elsewhere)?;
            assert!(elsewhere["checkout"].is_null());
            Ok(())
        }).unwrap();
        {
            // An ignored local artifact does not invalidate a deliverable check,
            // but the stronger cleanup proof must retain this second checkout.
            if label == "second" { std::fs::write(w.path.join("local.tmp"), "keep me").unwrap(); }
            let facts = call("product.read", json!({})).await;
            let action = &facts["result"]["tasks"][&draft]["reviewActions"];
            assert_eq!(action["accept"], true, "{action}");
            let accept = call("product.task",json!({"action":"accept","taskId":draft,"version":action["version"],"digest":action["digest"]})).await;
            assert_eq!(accept["ok"], true, "{accept}");
            let staged = call("git", json!({"action":"stage","checkoutId":w.id,"taskId":draft,"path":"work.txt","staged":true})).await;
            assert_eq!(staged["ok"], true, "{staged}");
            assert_eq!(git(&w.path,&["diff","--cached","--name-only"]), "work.txt");
            assert!(git(&root,&["diff","--cached","--name-only"]).is_empty());
            let committed = call("git", json!({"action":"commit","checkoutId":w.id,"taskId":draft,
                "message":"Task change"})).await;
            assert_eq!(committed["ok"], true, "{committed}");
            let target = if label == "first" { "main" } else { "backup" };
            if label == "first" {
                let refused = call("product.integrate",json!({"taskId":draft,"requestId":"bad-cleanup-type",
                    "method":"squash","targetBranch":target,"confirmed":true,"digest":action["digest"],
                    "message":"Must not merge","deleteWorktree":"false"})).await;
                assert_eq!(refused["code"], "invalid_request", "{refused}");
                assert_eq!(git(&root,&["show","main:work.txt"]), "before");
                assert!(w.path.is_dir());
            }
            let merge = call("product.integrate",json!({"taskId":draft,"requestId":format!("squash-{label}"),
                "method":"squash","targetBranch":target,"confirmed":true,"digest":action["digest"],"message":format!("Merge {label}")})).await;
            assert_eq!(git(&root,&["show",&format!("{target}:work.txt")]), label);
            assert!(!git(&root,&["rev-parse",&format!("refs/heads/{}",w.branch)]).is_empty());
            if label == "first" {
                assert_eq!(merge["result"]["worktreeCleanup"]["status"], "removed", "{merge}");
                assert!(!w.path.exists());
                let missing = call("repo.file", json!({"checkoutId":w.id,"taskId":draft,"file":"work.txt"})).await;
                assert_eq!(missing["code"], "worktree_closed", "{missing}");
            } else {
                assert_eq!(merge["result"]["worktreeCleanup"]["reason"], "worktree_dirty", "{merge}");
                assert_eq!(std::fs::read_to_string(w.path.join("local.tmp")).unwrap(), "keep me");
                let retained = call("repo.file", json!({"checkoutId":w.id,"taskId":draft,"file":"work.txt"})).await;
                assert_eq!(retained["result"]["text"], "second", "{retained}");
            }
        }
    }
    assert_eq!(std::fs::read_to_string(root.join("work.txt")).unwrap(), "first");
    tokio::task::spawn_blocking(move || drop(host)).await.unwrap();
    service.stop().await.unwrap();
}

async fn terminal_mcp_server() {
    use cortex_engine::wire;
    let mut input = tokio::io::BufReader::new(tokio::io::stdin());
    let mut output = tokio::io::stdout();
    while let Some(request) = wire::read_frame(&mut input).await.unwrap() {
        let result = match request["method"].as_str().unwrap() {
            "initialize" => json!({"protocolVersion":"2025-11-25","capabilities":{"tools":{}},
                "serverInfo":{"name":"terminal-fixture","version":"1"}}),
            "tools/list" => json!({"tools":[{"name":"lookup","inputSchema":{"type":"object"}}]}),
            "tools/call" => {
                assert_eq!(request["params"]["name"], "lookup");
                assert_eq!(request["params"]["arguments"], json!({"sample":"one"}));
                json!({"content":[{"type":"text","text":"The fixture returned one sample."}]})
            }
            _ if request.get("id").is_none() => continue,
            _ => panic!("unexpected fixture request"),
        };
        wire::write_frame(&mut output,
            &json!({"jsonrpc":"2.0","id":request["id"],"result":result})).await.unwrap();
    }
}

struct TerminalRoutes(workspace_service::native_routes::RouteEnvironment);
impl NativeRoutes for TerminalRoutes {
    fn route(&self, root: &Path, role: &str) -> CoreResult<SessionRoute> {
        let mut route = Routes.route(root, role)?;
        if route.launch.engine == EngineKind::Codex {
            // The fixture ACP peer consumes the launcher's relay handoff just as
            // the packaged Codex route does, without starting real App Server.
            let launcher = std::env::current_exe()?;
            route.launch.codex_launcher = Some(cortex_engine::environment::CodexLauncher::new(
                move || Ok(launcher.clone()),
            ));
        }
        Ok(route)
    }

    fn mcp_registry_for(&self, root: &Path) -> CoreResult<workspace_service::native_mcp::Registry> {
        workspace_service::native_mcp::Registry::load_for_project(&self.0, root)
    }
}

async fn terminal_mcp_journey(scenario: &str, engine: &str) {
    use sha2::{Digest, Sha256};
    let f = Fixture::new();
    let root = f.0.join("project");
    std::fs::write(root.join("scenario.txt"), scenario).unwrap();
    let config = f.config();
    let env = workspace_service::native_routes::RouteEnvironment::for_workspace(&config).unwrap();
    assert!(hermetic::is_private_home(&env.home));
    let registry = workspace_service::native_mcp::project_registry_path(&env.config.join("cortex"), &root).unwrap();
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o700)
        .create(registry.parent().unwrap()).unwrap();
    let executable = std::env::current_exe().unwrap();
    std::fs::write(&registry, json!({"version":1,"servers":{"terminal-fixture":{
        "command":executable,"args":["terminal-mcp-server"],"read_paths":[executable],
        "allowed_tools":["lookup"],"read_only_tools":["lookup"],"roles":["coordinator"],
        "containment":"contained"}}}).to_string()).unwrap();
    std::fs::set_permissions(&registry, std::fs::Permissions::from_mode(0o600)).unwrap();
    let service = Service::bind_native(config, Arc::new(TerminalRoutes(env))).await.unwrap();
    let project = service.register(&root, "Terminal MCP fixture").await.unwrap();
    let id = project["projectId"].as_str().unwrap();
    service.activate(id).await.unwrap();
    let runner = tokio::spawn(service.clone().serve());
    let created = service.workspace(command(id, "tasks.create", json!(id), "terminal-create",
        json!({"description":"Read the fixture once and submit the direct answer.",
            "checkout":{"kind":"main"}}))).await.unwrap();
    let start = service.workspace(command(id, "tasks.start", created["target"].clone(),
        "terminal-start", json!({}))).await.unwrap();
    assert_eq!(start["outcome"], "recorded");
    let store = f.store();
    let state = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let state: String = store.read(|db| Ok(db.query_row(
                "SELECT state FROM runtime_tasks", [], |row| row.get(0),
            )?)).unwrap();
            if matches!(state.as_str(), "COMPLETED" | "FAILED" | "WAITING_USER" | "CANCELLED") {
                break state;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await;
    let state = state.unwrap_or_else(|_| {
        let diagnostics = store.read(|db| Ok(db.query_row(
            "SELECT group_concat(type || ':' || coalesce(json_extract(payload_json,'$.reason'),
                 json_extract(payload_json,'$.state'), json_extract(payload_json,'$.code'), ''))
             FROM runtime_events", [], |row| row.get::<_, String>(0),
        )?)).unwrap();
        panic!("{scenario} task did not settle: {diagnostics}");
    });
    store.read(|db| {
        let events = |kind: &str| -> CoreResult<Vec<(i64, Value)>> {
            let mut stmt = db.prepare("SELECT id,payload_json FROM runtime_events WHERE type=? ORDER BY id")?;
            let rows = stmt.query_map([kind], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))?;
            rows.map(|row| {
                let (id, payload) = row?;
                Ok((id, serde_json::from_str(&payload)?))
            }).collect()
        };
        assert_eq!(state, "COMPLETED", "{:?} {:?}",
            events("NATIVE_EXTERNAL_MCP_WITHHELD")?, events("NATIVE_DRIVER_STOPPED")?);
        let ([(session_id, session)], [(auth_id, auth)], [(result_id, result)], [(answer_id, answer)]) = (
            &events("NATIVE_SESSION_CONFIGURED")?[..], &events("EXTERNAL_TOOL_AUTHORIZED")?[..],
            &events("EXTERNAL_TOOL_RESULT")?[..], &events("ANSWER_SUBMITTED")?[..],
        ) else { panic!("expected one session, authorization, result and answer") };
        assert_eq!(session["engine"], engine);
        let channel = session["channel_id"].as_str().unwrap();
        assert_eq!(auth["channel_id"], channel);
        assert_eq!(result["channel_id"], channel);
        assert_eq!(answer["actor"], channel);
        assert_eq!(auth["tool"], "lookup");
        assert_eq!(auth["server"], "terminal-fixture");
        assert_eq!(auth["request_id"], 42);
        assert_eq!(result["request_id"], 42);
        assert_eq!(answer["strategy"], json!({"mode":"direct","ground":"informational"}));
        assert_eq!(answer["text"], "The fixture returned one sample.");
        let complete = events("TASK_STATE_CHANGED")?.pop().unwrap();
        assert_eq!(complete.1["state"], "COMPLETED");
        assert!(session_id < auth_id && auth_id < result_id && result_id < answer_id && *answer_id < complete.0);
        assert!(events("PLAN_ACCEPTED")?.is_empty());
        let arguments = format!("{:x}", Sha256::digest(b"cortex:mcp-arguments:v1\0{\"sample\":\"one\"}"));
        let params = if engine == "codex-acp" {
            json!({"_meta":{"progressToken":"fixture-progress"},"arguments":{"sample":"one"},"name":"lookup"})
        } else {
            json!({"arguments":{"sample":"one"},"name":"lookup"})
        };
        let full = format!("{:x}", Sha256::digest(serde_json::to_vec(&params)?));
        assert_eq!(auth["arguments_digest_v1"], arguments);
        assert_eq!(auth["digest"], full);
        let (n, digest, receipt): (i64, String, String) = db.query_row(
            "SELECT count(*),digest,result_json FROM runtime_requests WHERE operation='external_call' AND actor=?",
            [channel], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let total: i64 = db.query_row("SELECT count(*) FROM runtime_requests WHERE operation='external_call'", [], |row| row.get(0))?;
        assert_eq!((n, total), (1, 1));
        assert_eq!(digest, full);
        let saved: Value = serde_json::from_str(&receipt)?;
        assert_eq!(saved["complete"], true);
        assert_eq!(saved["arguments_digest_v1"], arguments);
        assert_eq!(saved["receipt"]["id"], 42);
        assert_eq!(saved["receipt"]["result"]["content"][0]["text"], answer["text"]);
        assert!(!receipt.contains("fixture-progress"));
        Ok(())
    }).unwrap();
    drop(store);
    service.stop().await.unwrap();
    runner.await.unwrap().unwrap();
}

fn coordinator_worker_stop_probe() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        tokio::time::timeout(Duration::from_secs(70), coordinator_stops_exact_worker_and_replans())
            .await.expect("coordinator worker stop journey timed out");
    });
    println!("Coordinator stop: exact refusal and replay, supervised command and wait settled, sibling retained, replacement reviewed and verified");
}

fn main() {
    if std::env::args().nth(1).as_deref()
        == Some(workspace_service::native_command_supervisor::MODE)
    {
        std::process::exit(
            if workspace_service::native_command_supervisor::run().is_ok() {
                0
            } else {
                1
            },
        );
    }
    let mode = std::env::args().nth(1).unwrap_or_default();
    if mode == "terminal-mcp-server" {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
            .block_on(terminal_mcp_server());
        return;
    }
    if mode.is_empty() || mode == "terminal-mcp-probe" {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            terminal_mcp_journey("mcp-terminal-codex", "codex-acp").await;
            terminal_mcp_journey("mcp-terminal-claude", "claude-agent-acp").await;
        });
        println!("Both adapter routes recorded one external call and one completed direct answer");
        if !mode.is_empty() {
            return;
        }
    }
    if matches!(mode.as_str(), "typed-deliverables-probe" | "typed-deliverables-replan-probe" | "typed-deliverables-auto-probe") {
        assert!(!namespace_host::assert_unavailable_view(), "typed deliverables need the real plan-admission namespace");
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            tokio::time::timeout(Duration::from_secs(110), typed_deliverables::run(mode.ends_with("replan-probe"), mode.ends_with("auto-probe")))
                .await.expect("typed deliverables timed out").expect("typed deliverables refused");
        });
        return;
    }
    if matches!(mode.as_str(), "handoff-pump-probe" | "handoff-pump-interrupt-probe") {
        assert!(!namespace_host::assert_unavailable_view(), "the handoff pump journey needs the real plan-admission namespace");
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            tokio::time::timeout(Duration::from_secs(110), handoff_pump::run(mode.contains("interrupt")))
                .await.expect("handoff pump journey timed out").expect("handoff pump journey refused");
        });
        println!("handoff pump journey ({mode}) passed");
        return;
    }
    if matches!(mode.as_str(), "waits-restart-handoff-probe" | "waits-restart-outage-probe") {
        assert!(!namespace_host::assert_unavailable_view(), "the waits restart journey needs the real plan-admission namespace");
        let outage = mode.contains("outage");
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            tokio::time::timeout(Duration::from_secs(150), waits_restart::run(outage))
                .await.expect("waits restart journey timed out").expect("waits restart journey refused");
        });
        println!("waits restart journey ({mode}) passed");
        return;
    }
    if mode == "language-probe" {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            tokio::time::timeout(Duration::from_secs(40), worker_language())
                .await
                .expect("worker language journey timeout");
        });
        println!("English communication policy: delivered to execution and review despite Russian task language");
        return;
    }
    if mode == "native-baseline-probe" {
        #[cfg(feature = "test-observations")]
        native_baseline::run();
        #[cfg(not(feature = "test-observations"))]
        panic!("native-baseline-probe requires --features test-observations");
        return;
    }
    if mode == "service-regression-peer" {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(service_regressions::peer());
        return;
    }
    if service_regressions::run(&mode) {
        return;
    }
    if mode == "worktree-fixture-peer" {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(worktree_fixture_peer());
        return;
    }
    if mode.starts_with("desktop-") || mode.starts_with('/') {
        peer::main();
        if std::env::args().nth(2).as_deref() == Some("codex-acp-fixture-restart") {
            // Hold the fake peer across service exit without depending on scheduling.
            while Path::new(".git/restart-peer-exit-gate").exists() {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        return;
    }
    if mode.is_empty() || mode == "worktree-bound-probe" {
        if !namespace_host::assert_unavailable_view() {
            tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
                tokio::time::timeout(Duration::from_secs(90), bound_worktree_journey(None))
                    .await.expect("bound worktree journey timeout");
            });
            println!("two task checkouts passed Changes, Code, independent review, verification and squash cleanup");
        }
        if !mode.is_empty() { return; }
    }
    if mode.is_empty() || mode == "sprint-cross-task-probe" {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            tokio::time::timeout(Duration::from_secs(45), sprint_cross_task_gateway())
                .await
                .expect("sprint cross-task gateway timeout")
                .expect("sprint cross-task gateway failed");
        });
        println!(
            "sprint graph: authenticated coordinator read its dependency graph through the broker"
        );
        if !mode.is_empty() {
            return;
        }
    }


    if mode == "external-job-wait-probe" || mode == "external-job-wait-restart-probe" {
        assert!(!namespace_host::assert_unavailable_view(), "external job wait needs the real plan-admission namespace");
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            if mode == "external-job-wait-probe" {
                for scenario in ["external-job-wait-success", "external-job-wait-failure", "external-job-wait-error",
                    "external-job-wait-deadline", "external-job-wait-mismatch", "external-job-wait-stop"] {
                    tokio::time::timeout(Duration::from_secs(27), controls(scenario, "external-job-wait"))
                        .await.unwrap_or_else(|_| panic!("{scenario} exceeded its deadline"));
                }
            }
            tokio::time::timeout(Duration::from_secs(33), binary_journey("external-job-wait-restart"))
                .await.expect("external job wait restart exceeded its deadline");
        });
        return;
    }
    if mode == "command-wait-probe" || mode == "command-wait-restart-probe" {
        assert!(!namespace_host::assert_unavailable_view(), "command wait needs the real command namespace");
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            if mode == "command-wait-restart-probe" {
                tokio::time::timeout(Duration::from_secs(40), binary_journey("command-restart-wait"))
                    .await.expect("command wait restart qualification timed out");
            } else {
                for scenario in ["command-wait-project", "command-wait-outside"] {
                    tokio::time::timeout(Duration::from_secs(35), controls(scenario, "command-wait"))
                        .await.unwrap_or_else(|_| panic!("{scenario}: command wait qualification timed out"));
                    println!("{scenario}: one launch, idle wait, denied unrelated mutation and exact terminal continuation passed");
                }
            }
        });
        return;
    }
    if mode == "coordinator-prompt-language-probe" {
        assert!(!namespace_host::assert_unavailable_view(), "the prompt language probe needs the real plan-admission namespace");
        assert_coordinator_prompt_language(&tokio::runtime::Runtime::new().unwrap());
        return;
    }

    if mode == "coordinator-worker-stop-probe" {
        assert!(!namespace_host::assert_unavailable_view(), "the stop fixture needs the real plan-admission namespace");
        coordinator_worker_stop_probe();
        return;
    }
    // Unlike the generic task controls, this journey needs a worker ID and
    // reason bound to the exact live assignment.
    if mode == "control-probe=stop-siblings:worker_stop" {
        assert!(!namespace_host::assert_unavailable_view(), "the owner stop fixture needs the real plan-admission namespace");
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            tokio::time::timeout(Duration::from_secs(30), positive_owner_control("worker_stop"))
                .await.expect("owner worker stop journey timed out");
        });
        println!("Owner worker stop: exact worker exited and independent sibling finished");
        return;
    }
    if mode == "active-steering-journey-probe" {
        assert!(!namespace_host::assert_unavailable_view(), "the steering journey needs the real plan-admission namespace");
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            tokio::time::timeout(Duration::from_secs(60), active_steering_journey())
                .await.expect("active steering journey timed out");
        });
        return;
    }

    if mode == "active-steering-regression-probe" {
        assert!(!namespace_host::assert_unavailable_view(), "the explicit steering probe needs the real plan-admission namespace");
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            tokio::time::timeout(Duration::from_secs(60), active_steering_regressions())
                .await.expect("active steering regressions timed out");
        });
        return;
    }

    if mode == "attachments-probe" {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            tokio::time::timeout(Duration::from_secs(60), attachments_journey(None))
                .await
                .expect("attachments journey timeout");
            if !namespace_host::assert_unavailable_view() {
                tokio::time::timeout(Duration::from_secs(60), answer_attachments_journey())
                    .await
                    .expect("answer attachments journey timeout");
            }
        });
        println!(
            "owner attachments: draft Start, follow-up message and answer retained and delivered to the engine"
        );
        return;
    }
    if mode == "relocated-attachments-probe" || mode == "relocated-worktree-attachments-probe" {
        use cortex_core::{store::StoreRoot, StoreChannel};
        let scope = Fixture::new();
        let state = scope.0.join("private-store-state");
        workspace_service::store_locations::configure(&state).unwrap();
        let channel = if workspace_protocol::channel::current().is_dev() {
            StoreChannel::Dev
        } else {
            StoreChannel::Release
        };
        let root = StoreRoot::new(&state, channel).unwrap();
        if mode == "relocated-worktree-attachments-probe" {
            tokio::runtime::Runtime::new().unwrap().block_on(async {
                tokio::time::timeout(Duration::from_secs(60), bound_worktree_journey(Some(&root)))
                    .await.expect("relocated worktree attachment journey timed out");
            });
            println!("{} channel: two linked checkouts received only their own task's attachments", workspace_protocol::channel::current().name);
            return;
        }
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            for placement in [AttachmentPlacement::FreshHome, AttachmentPlacement::Migrated, AttachmentPlacement::Returned] {
                tokio::time::timeout(Duration::from_secs(60), attachments_journey(Some((&root, placement))))
                    .await
                    .unwrap_or_else(|_| panic!("attachment journey timed out for {placement:?}"));
            }
        });
        println!("{} channel: draft and follow-up attachments delivered from fresh, migrated, and returned stores", workspace_protocol::channel::current().name);
        return;
    }
    if mode.is_empty() || mode == "prompt-usage-refusal" {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            tokio::time::timeout(
                Duration::from_secs(60),
                degenerate_turn_journey("usage-refusal-twice"),
            )
            .await
            .expect("prompt usage refusal journey timeout");
        });
        println!("settled ACP refusals each account once, including the fresh-session retry");
        if mode == "prompt-usage-refusal" {
            return;
        }
    }
    // The degenerate-turn watchdog: a coordinator-only stop runs on every host; the
    // retried journey runs a worker, which needs the namespace sandbox.
    if mode.is_empty() || mode == "degenerate-probe" {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            tokio::time::timeout(
                Duration::from_secs(60),
                degenerate_turn_journey("degenerate-twice"),
            )
            .await
            .expect("degenerate-twice journey timeout");
        });
        if !namespace_host::assert_unavailable_view() {
            tokio::runtime::Runtime::new().unwrap().block_on(async {
                tokio::time::timeout(
                    Duration::from_secs(60),
                    degenerate_turn_journey("degenerate-once"),
                )
                .await
                .expect("degenerate-once journey timeout");
                tokio::time::timeout(
                    Duration::from_secs(60),
                    degenerate_turn_journey("degenerate-worker"),
                )
                .await
                .expect("degenerate-worker journey timeout");
            });
            println!(
                "degenerate coordinator and worker turns retried once in a fresh session; the tasks completed"
            );
        }
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            tokio::time::timeout(
                Duration::from_secs(60),
                degenerate_turn_journey("tool-loop-twice"),
            )
            .await
            .expect("tool-loop-twice journey timeout");
        });
        println!(
            "a coordinator turn repeating one refused call is ended, recorded (tool_loop) and continued like a degenerate turn"
        );
        println!(
            "degenerate coordinator turns: cancelled, recorded, retried once in a fresh session, then continued on an escalated rung (no owner stop)"
        );
        if mode == "degenerate-probe" {
            return;
        }
    }
    if mode.is_empty() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            service_regressions::batch().await;
            service_regressions::sprint().await;
            service_regressions::planning_no_progress().await;
            service_regressions::planning_correction().await;
        });
    }
    // Coordinator admission and configure need no namespace sandbox, so the
    // saved-settings Start regression runs on every host.
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        for route in [CLAUDE_ROUTE, CODEX_ROUTE] {
            for sprint in [true, false] {
                tokio::time::timeout(Duration::from_secs(60), saved_settings_start(route, sprint))
                    .await
                    .expect("saved settings Start timeout");
            }
        }
    });
    if mode == "saved-settings-probe" {
        return;
    }
    if mode == "task-settings-probe" {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            tokio::time::timeout(Duration::from_secs(30), positive_owner_control("task_settings"))
                .await
                .expect("running-task settings timeout");
        });
        println!("running task settings: recorded for the next use without waiting for the turn");
        return;
    }
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(maintenance_admission());
    let namespace_restricted = namespace_host::assert_unavailable_view();
    if namespace_restricted {
        assert_ne!(mode, "active-steering-probe", "the explicit steering probe needs the real plan-admission namespace");
        assert_ne!(mode, "verification-command-stop-probe", "the explicit stop probe needs the real plan-admission namespace");
        return;
    }
    if mode == "verification-command-stop-probe" {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            tokio::time::timeout(Duration::from_secs(30), positive_owner_control("command_stop"))
                .await
                .expect("positive control timeout");
        });
        println!("Verification command and its owner rerun stopped");
        return;
    }
    if mode.is_empty() {
        assert_coordinator_prompt_language(&tokio::runtime::Runtime::new().unwrap());
        coordinator_worker_stop_probe();
    }
    if mode.is_empty() || mode == "active-steering-probe" {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            tokio::time::timeout(Duration::from_secs(45), active_steering_journey())
                .await.expect("active steering journey timeout");
        });
        println!("active steering: ordered replies, accepted plan amendment, exact-attempt guidance and the last-worker race");
        if mode == "active-steering-probe" { return; }
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            tokio::time::timeout(Duration::from_secs(60), active_steering_regressions())
                .await.expect("active steering regressions timed out");
        });
    }
    if mode == "binary_journey" {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            for scenario in ["paused-checkpoint", "hold", "hold-ambiguous", "command-restart-lost"] {
                tokio::time::timeout(Duration::from_secs(90), binary_journey(scenario))
                    .await
                    .unwrap_or_else(|_| panic!("binary journey timed out: {scenario}"));
            }
        });
        return;
    }
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        if mode.is_empty() {
            service_regressions::verification().await;
        }
        if mode == "waiting-worker-probe" {
            for variant in ["guidance", "preempt"] {
                tokio::time::timeout(Duration::from_secs(30), waiting_worker(variant))
                    .await
                    .expect("waiting worker journey timeout");
            }
            println!("waiting worker guidance and pre-empted guidance passed");
            return;
        }
        if mode == "batch-probe" {
            tokio::time::timeout(Duration::from_secs(35), controls("batch", "answer_batch"))
                .await
                .expect("batch control journey timeout");
            return;
        }
        if mode == "repair-probe" { controls("repair-failed-test", "repair").await; return; }
        if mode == "rolling-probe" {
            tokio::time::timeout(Duration::from_secs(35), controls("rolling", "rolling"))
                .await
                .expect("rolling dispatch journey timeout");
            println!("rolling dispatch: dependent worker started while an independent sibling was held");
            return;
        }
        if mode == "access-retry-probe" {
            for action in ["release", "deny"] {
                tokio::time::timeout(Duration::from_secs(30), controls("access-retry", action)).await.expect("access retry journey timeout");
            }
            println!("access retry grant and denial delivered");
            return;
        }
        // One owner-control journey alone: `control-probe=<scenario>:<action>`.
        if let Some((scenario, action)) = mode.strip_prefix("control-probe=").and_then(|s| s.split_once(':')) {
            workspace_service::native_runtime::set_retry_window((scenario == "exit").then_some(
                cortex_core::scheduler::retry::RetryWindow { first_delay: 0.0, max_delay: 0.0, window: 0.5 },
            ));
            tokio::time::timeout(Duration::from_secs(35), controls(scenario, action))
                .await
                .expect("control journey timeout");
            println!("native desktop control {scenario}:{action} passed");
            return;
        }
        if mode == "steering-probe" {
            tokio::time::timeout(Duration::from_secs(35), controls("hold", "prompt"))
                .await
                .expect("steering control journey timeout");
            println!("owner message during a running worker: nothing interrupted, replied before the worker finished");
            tokio::time::timeout(Duration::from_secs(40), queued_message_journey())
                .await
                .expect("queued message journey timeout");
            println!("queued owner message: editable until taken, sent by the service at the boundary, delivered once");
            return;
        }
        tokio::time::timeout(Duration::from_secs(40), worker_language())
            .await
            .expect("worker language journey timeout");
        tokio::time::timeout(Duration::from_secs(40), worker_route())
            .await
            .expect("worker route journey timeout");
        if mode == "worker-route-probe" {
            println!("worker routes: each worker session configured and shown on its own routed engine and model");
            return;
        }
        if mode == "legacy-recovery-probe" {
            for stage in 0..7 { checkpoint_recovery(stage, true).await; }
            println!("Legacy-owned checkpoints: planning, execution, review, verification and owner-question recovery passed");
            return;
        }
        if mode == "managed-command-stop" {
            tokio::time::timeout(Duration::from_secs(40), binary_journey("command-scratch-hold"))
                .await
                .expect("managed command stop exceeded deadline");
            return;
        }
        if mode == "command-restart-lost-probe" {
            for _ in 0..12 {
                tokio::time::timeout(Duration::from_secs(40), binary_journey("command-restart-lost"))
                    .await
                    .unwrap();
            }
            return;
        }
        if mode == "command-restart-probe" {
            for scenario in [
                "command-restart-exit",
                "command-restart-offline",
                "command-restart-stop",
                "command-restart-lost",
            ] {
                tokio::time::timeout(Duration::from_secs(40), binary_journey(scenario))
                    .await
                    .unwrap();
            }
            return;
        }
        for action in [
            "worker_message",
            "worker_stop",
            "command_stop",
            "rerun_check",
            "task_settings",
        ] {
            println!("positive native owner control: {action}");
            tokio::time::timeout(Duration::from_secs(30), positive_owner_control(action))
                .await
                .expect("positive control timeout");
        }
        for scenario in [
            "command-restart-exit",
            "command-restart-offline",
            "command-restart-stop",
            "command-restart-lost",
        ] {
            tokio::time::timeout(Duration::from_secs(40), binary_journey(scenario))
                .await
                .unwrap();
        }
        for stage in 0..3 {
            checkpoint_recovery(stage, false).await;
        }
        for stage in 0..7 {
            checkpoint_recovery(stage, true).await;
        }
        completed_legacy_questions_are_readable().await;
        for scenario in [
            "complete",
            "hold",
            "hold-ambiguous",
            "review-hold",
            "verify-slow",
            "question",
            "paused",
            "paused-checkpoint",
        ] {
            binary_journey(scenario).await;
        }
        tokio::time::timeout(Duration::from_secs(45), journey())
            .await
            .expect("service journey timeout");
        tokio::time::timeout(Duration::from_secs(120), controls_after_a_paused_task())
            .await
            .expect("controls after a paused task timeout");
        tokio::time::timeout(Duration::from_secs(30), waiting_worker("guidance"))
            .await
            .expect("guidance while waiting timeout");
        tokio::time::timeout(Duration::from_secs(30), waiting_worker("preempt"))
            .await
            .expect("pre-empted guidance timeout");
        workspace_service::native_runtime::set_retry_window(Some(
            cortex_core::scheduler::retry::RetryWindow { first_delay: 0.0, max_delay: 0.0, window: 0.5 },
        ));
        tokio::time::timeout(Duration::from_secs(30), waiting_worker("worker_exit"))
            .await
            .expect("worker exit while waiting timeout");
        workspace_service::native_runtime::set_retry_window(None);
        for (scenario, action) in [
            ("access-retry", "release"),
            ("access-retry", "deny"),
            ("pending-result", "pending-result"),
            ("pending-end-turn", "pending-end-turn"),
            ("command-wait-project", "command-wait"),
            ("command-wait-outside", "command-wait"),
            ("external-job-wait-success", "external-job-wait"),
            ("hold", "pause"),
            ("hold", "stop"),
            ("hold", "prompt"),
            ("question", "answer"),
            ("question", "pause_resume_question"),
            ("reconcile-question", "pause_resume_question"),
            ("rolling", "rolling"),
            ("repair-failed-test", "repair"),
            ("batch", "answer_batch"),
            ("exit", "retry"),
            ("hold", "mark_resolved"),
            ("hold", "ambiguous"),
            ("hold", "unavailable"),
        ] {
            println!("native desktop control: {action}");
            // Python's tests shorten the lost-worker retry window the same way;
            // the default 600-second window would hold this journey for minutes.
            workspace_service::native_runtime::set_retry_window((scenario == "exit").then_some(
                cortex_core::scheduler::retry::RetryWindow {
                    first_delay: 0.0,
                    max_delay: 0.0,
                    window: 0.5,
                },
            ));
            tokio::time::timeout(Duration::from_secs(35), controls(scenario, action))
                .await
                .expect("control journey timeout");
            workspace_service::native_runtime::set_retry_window(None);
        }
    });
    if mode == "command-restart-probe" {
        println!(
            "brokered-command restart probe: four service SIGKILL/attachment scenarios passed"
        );
    } else {
        println!(
            "native desktop Start: completion, independent review, bounded verification, versioned UI delta; zero retained-controller launches/mutations"
        );
    }
}

/// The owner's controls run on one serial lane. A paused task must release it, so a
/// later worker stop on another task of the same project completes (the rendered
/// journey: guidance, pause, then Stop worker on a new task).
async fn controls_after_a_paused_task() {
    let f = Fixture::new();
    std::fs::write(f.0.join("project/scenario.txt"), "guidance").unwrap();
    let service = Service::bind_native(f.config(), Arc::new(Routes))
        .await
        .unwrap();
    let registered = service
        .register(&f.0.join("project"), "Serial controls")
        .await
        .unwrap();
    let id = registered["projectId"].as_str().unwrap().to_owned();
    service.activate(&id).await.unwrap();
    let runner = tokio::spawn(service.clone().serve());
    let store = f.store();
    async fn wait_for(store: &Store, sql: &str) {
        tokio::time::timeout(Duration::from_secs(30), async {
            while !store.read(|db| Ok(db.query_row(sql, [], |r| r.get::<_, bool>(0))?)).unwrap() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            let dump = store.read(|db| Ok(db.prepare("SELECT t.task_id||' '||t.state||' '||coalesce((SELECT group_concat(type,',') FROM (SELECT type FROM runtime_events e WHERE e.task_id=t.task_id ORDER BY id DESC LIMIT 8)),'') FROM runtime_tasks t")?.query_map([], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?)).unwrap();
            panic!("checkpoint missing: {sql}\n{dump:#?}")
        });
    }
    let start = |title: &'static str| {
        let service = service.clone();
        let id = id.clone();
        async move {
            let created = service
                .workspace(command(
                    &id,
                    "tasks.create",
                    json!(id),
                    if title.starts_with("Guidance") {
                        "create-a"
                    } else {
                        "create-b"
                    },
                    json!({"description":title,"checkout":{"kind":"main"}}),
                ))
                .await
                .unwrap();
            let started = service
                .workspace(command(
                    &id,
                    "tasks.start",
                    created["target"].clone(),
                    if title.starts_with("Guidance") {
                        "start-a"
                    } else {
                        "start-b"
                    },
                    json!({}),
                ))
                .await
                .unwrap();
            (
                created["target"].as_str().unwrap().to_owned(),
                started["target"].as_str().unwrap().to_owned(),
            )
        }
    };
    let worker_of = |task_title: &'static str| {
        let service = service.clone();
        let id = id.clone();
        async move {
            let call =
                serde_json::from_value(json!({"op":"product.facts","projectId":id,"params":{}}))
                    .unwrap();
            let facts = service.machine(call).await.unwrap();
            let _ = task_title;
            facts["result"]["workers"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|w| w["status"] == "working")
                .map(|w| w["id"].as_str().unwrap().to_owned())
                .last()
                .unwrap()
        }
    };
    let (draft, execution) = start("Guidance then pause").await;
    wait_for(&store, "SELECT EXISTS(SELECT 1 FROM delegation_provisioning WHERE role_id='worker-general' AND status='ready')").await;
    let worker = worker_of("Guidance then pause").await;
    tokio::time::timeout(Duration::from_secs(20), service.control_execution(json!({"action":"worker_message","workerId":worker,
        "text":"Keep the worker message verbatim","attachments":[],"projectId":id,"executionId":execution,"requestId":"guide"})))
        .await
        .expect("worker message hung")
        .unwrap();
    let query = json!({"protocol":{"major":2,"mapping":2},"requestId":"page","projectId":id,"operation":"tasks.page","payload":{"target":id,"cursor":null,"limit":50}});
    let page = read_page(&service, query).await;
    let version = page["data"]["value"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == json!(draft))
        .map(|t| t["version"].clone())
        .unwrap_or(Value::Null);
    tokio::time::timeout(
        Duration::from_secs(20),
        service.control_execution(json!({"action":"pause","projectId":id,
        "executionId":execution,"requestId":"pause","expectedVersion":version})),
    )
    .await
    .expect("pause hung: the serial control lane stays held")
    .unwrap();
    std::fs::write(f.0.join("project/scenario.txt"), "stop-siblings").unwrap();
    let (_, execution) = start("Stop one worker").await;
    wait_for(
        &store,
        "SELECT EXISTS(SELECT 1 FROM runtime_nodes WHERE node_id='second' AND status='completed')
        AND EXISTS(SELECT 1 FROM runtime_nodes WHERE node_id='work' AND status='running')",
    )
    .await;
    let worker = worker_of("Stop one worker").await;
    // The owner reaches Stop worker after the sibling peer has given up waiting for its
    // release signal (5 s): the stop must still complete.
    tokio::time::sleep(Duration::from_secs(7)).await;
    let began = std::time::Instant::now();
    tokio::time::timeout(
        Duration::from_secs(20),
        service.control_execution(json!({"action":"worker_stop","workerId":worker,
        "projectId":id,"executionId":execution,"requestId":"stop-one"})),
    )
    .await
    .expect("worker stop hung after a paused task")
    .unwrap();
    eprintln!("worker stop took {:?}", began.elapsed());
    service.stop().await.unwrap();
    let _ = runner.await;
}

const PNG_BYTES: &[u8] = b"\x89PNG\r\n\x1a\nowner screenshot";
fn wire_file(name: &str, mime: &str, bytes: &[u8]) -> Value {
    use base64::Engine as _;
    json!({"name":name,"mimeType":mime,"data":base64::engine::general_purpose::STANDARD.encode(bytes)})
}
/// The one upload of an owner file: its reference is what every later command carries.
async fn sent_file(service: &Service, name: &str, mime: &str, bytes: &[u8]) -> Value {
    let refs = machine(
        service,
        "product.attachment",
        "",
        json!({"action":"upload","files":[wire_file(name, mime, bytes)]}),
    )
    .await;
    assert!(!refs.to_string().contains("\"data\""), "{refs}");
    refs[0].clone()
}
/// The engine's prompt blocks recorded by the fixture peer, oldest first.
fn engine_prompts(f: &Fixture) -> Vec<Value> {
    std::fs::read_to_string(f.0.join("project/prompt-log.jsonl"))
        .map(|log| {
            log.lines()
                .map(|l| serde_json::from_str::<Value>(l).unwrap()["prompt"].clone())
                .collect()
        })
        .unwrap_or_default()
}
fn carries_image(prompt: &Value) -> bool {
    use base64::Engine as _;
    prompt.as_array().is_some_and(|blocks| {
        blocks.iter().any(|b| {
            b["type"] == "image"
                && b["mimeType"] == "image/png"
                && b["data"] == base64::engine::general_purpose::STANDARD.encode(PNG_BYTES)
        })
    })
}
fn carries_text(prompt: &Value, needle: &str) -> bool {
    prompt.as_array().is_some_and(|blocks| {
        blocks.iter().any(|b| {
            b["resource"]["text"] == needle
                || b["text"]
                    .as_str()
                    .is_some_and(|t| t.contains(&format!("\n{needle}\n")))
        })
    })
}
/// Owner files, end to end through the real service entry: the service advertises
/// attachments, a draft keeps its files, Start retains them as private bodies and the
/// engine's first prompt carries the image and the text; a later owner message with a
/// file retains and delivers it too; invalid files refuse before anything is kept.
#[derive(Clone, Copy, Debug)]
enum AttachmentPlacement {
    FreshHome,
    Migrated,
    Returned,
}

async fn attachments_journey(placement: Option<(&cortex_core::store::StoreRoot, AttachmentPlacement)>) {
    let f = Fixture::new();
    // The coordinator plans; its worker holds until the follow-up message is recorded.
    std::fs::write(f.0.join("project/scenario.txt"), "hold").unwrap();
    std::fs::write(f.0.join("project/record-prompts"), "").unwrap();
    let service = Service::bind_native(f.config(), Arc::new(Routes))
        .await
        .unwrap();
    let registered = service
        .register(&f.0.join("project"), "Files")
        .await
        .unwrap();
    let id = registered["projectId"].as_str().unwrap().to_owned();
    // The real Dev registration writes its ownership marker before a
    // checkout-local fixture can be considered an existing Dev store.
    let key = placement.map(|(root, placement)| {
        use cortex_core::store::{administration, migration};
        let key = root.project_key(f.0.join("project")).unwrap();
        if matches!(placement, AttachmentPlacement::Migrated | AttachmentPlacement::Returned) {
            let local = cortex_core::ProjectKey::new(key.root(), key.channel()).unwrap();
            drop(Store::open(local, OpenMode::Initialize).unwrap());
        }
        if matches!(placement, AttachmentPlacement::Returned) {
            drop(Store::open(key.clone(), OpenMode::Initialize).unwrap());
            let entry = administration::list(root).unwrap().into_iter()
                .find(|entry| entry.project_root == key.root()).unwrap();
            migration::return_to_project(&key, &entry.store_id, true).unwrap();
        }
        key
    });
    service.activate(&id).await.unwrap();
    let runner = tokio::spawn(service.clone().serve());
    let store = match key {
        Some(key) => {
            let (_, placement) = placement.unwrap();
            let expected = match placement {
                AttachmentPlacement::Returned => key.anchor_directory(),
                _ => key.home_directory().unwrap(),
            };
            let store = Store::open(key, OpenMode::RuntimeValidate).unwrap();
            assert_eq!(store.key().directory(), expected);
            store
        }
        None => f.store(),
    };
    // The capability the desktop reads (through `projects.status`) is explicit.
    let status = service.project_status(&id).await.unwrap();
    assert_eq!(status["capabilities"]["attachments"], true, "{status}");
    workspace_protocol::validate("Capabilities", &status["capabilities"]).unwrap();
    // Invalid files refuse their upload; a command with inline bytes or an unknown
    // reference refuses the draft; nothing is stored.
    for bad in [
        wire_file("../x.png", "image/png", PNG_BYTES),
        json!({"name":"x.png","mimeType":"image/png","data":"not base64!"}),
    ] {
        let reply = service
            .machine(
                serde_json::from_value(
                    json!({"op":"product.attachment","params":{"action":"upload","files":[bad]}}),
                )
                .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(reply["code"], "invalid_attachments", "{reply}");
    }
    let unknown = json!({"name":"x.png","mimeType":"image/png","size":3,"sha256":"0".repeat(64)});
    for (n, (bad, code)) in [
        (
            wire_file("x.png", "image/png", PNG_BYTES),
            "inline_attachment_refused",
        ),
        (unknown, "attachment_unavailable"),
    ]
    .into_iter()
    .enumerate()
    {
        let refused = service
            .workspace(command(
                &id,
                "tasks.create",
                json!(id),
                &format!("bad-{n}"),
                json!({"description":"Bad files","attachments":[bad],"checkout":{"kind":"main"}}),
            ))
            .await
            .unwrap_err()
            .to_string();
        assert_eq!(refused, code);
    }
    let shot = sent_file(&service, "shot.png", "image/png", PNG_BYTES).await;
    let notes = sent_file(&service, "notes.txt", "text/plain", b"read me first").await;
    let created = service
        .workspace(command(
            &id,
            "tasks.create",
            json!(id),
            "create",
            json!({"description":"Look at the screenshot","checkout":{"kind":"main"},
            "attachments":[shot.clone(), notes]}),
        ))
        .await
        .unwrap();
    // The saved draft reads its files back for editing.
    let saved = machine(
        &service,
        "product.read",
        &id,
        json!({"taskId":created["target"],"attachments":true}),
    )
    .await;
    assert_eq!(saved.as_array().unwrap().len(), 2);
    assert_eq!(saved[0], shot, "the draft reads back references, not bytes");
    let started = service
        .workspace(command(
            &id,
            "tasks.start",
            created["target"].clone(),
            "start",
            json!({}),
        ))
        .await
        .unwrap_or_else(|e| panic!("Start with files refused: {e}"));
    let execution = started["target"].as_str().unwrap().to_owned();
    tokio::time::timeout(Duration::from_secs(25), async {
        while !engine_prompts(&f).iter().any(carries_image) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the engine never received the image block");
    let first = engine_prompts(&f).into_iter().find(carries_image).unwrap();
    assert!(carries_text(&first, "read me first"), "{first}");
    store.read(|db| {
        let mut q = db.prepare("SELECT kind,mime,name,sha256,size_bytes FROM source_blocks WHERE availability='stored' ORDER BY block_index")?;
        let rows = q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, i64>(4)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        use sha2::{Digest, Sha256};
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], ("image".into(), "image/png".into(), "shot.png".into(), format!("{:x}", Sha256::digest(PNG_BYTES)), PNG_BYTES.len() as i64));
        assert_eq!(rows[1].2, "notes.txt");
        let events: String = db.query_row("SELECT coalesce(group_concat(payload_json),'') FROM runtime_events", [], |r| r.get(0))?;
        assert!(!events.contains(&wire_file("x", "x", PNG_BYTES)["data"].as_str().unwrap()[..24].to_owned()), "file bytes reached an event");
        Ok(())
    }).unwrap();
    // A follow-up owner message with a file (also Request changes): refused when invalid, else
    // retained as the next revision and delivered to the engine.
    let refused = service
        .prompt_execution(
            &id,
            &execution,
            "More",
            Some("bad-files"),
            json!([{"name":"b.txt","mimeType":"text/plain","data":"YQ=="}]),
        )
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(refused, "inline_attachment_refused");
    let more = sent_file(&service, "more.txt", "text/plain", b"second file body").await;
    let before = engine_prompts(&f).len();
    let receipt = service
        .prompt_execution(
            &id,
            &execution,
            "Also read this",
            Some("with-file"),
            json!([more.clone()]),
        )
        .await
        .unwrap();
    assert_eq!(receipt["native"], true);
    assert_eq!(
        service
            .prompt_execution(
                &id,
                &execution,
                "Also read this",
                Some("with-file"),
                json!([more.clone()])
            )
            .await
            .unwrap(),
        receipt
    );
    // The message waits for the coordinator's next turn; the work it arrived during finishes.
    std::fs::write(f.0.join("project/scenario.txt"), "complete").unwrap();
    // The coordinator turn that receives the message also carries its file.
    tokio::time::timeout(Duration::from_secs(25), async {
        while !engine_prompts(&f)[before..].iter().any(|p| {
            carries_text(p, "second file body")
                && p[0]["text"].as_str().is_some_and(|t| {
                    t.contains("1. Also read this") && t.contains("Attached: more.txt")
                })
        }) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the follow-up file never reached the engine with its message");
    assert_eq!(
        store
            .read(|db| Ok(
                db.query_row("SELECT count(*) FROM source_revisions", [], |r| r
                    .get::<_, i64>(0))?
            ))
            .unwrap(),
        2
    );
    // Worker guidance still carries no files, with its own reason.
    assert_eq!(service.control_execution(json!({"action":"worker_message","workerId":"w","text":"x","projectId":id,
        "executionId":execution,"requestId":"worker-file","attachments":[sent_file(&service, "a.txt", "text/plain", b"a").await]})).await.unwrap_err().to_string(),
        "native_attachments_unavailable");
    service.stop().await.unwrap();
    let _ = runner.await;
}
/// Files typed with an answer to an open question are retained in the answer's own
/// transaction and reach the engine session that continues after it.
async fn answer_attachments_journey() {
    let f = Fixture::new();
    std::fs::write(f.0.join("project/scenario.txt"), "question").unwrap();
    std::fs::write(f.0.join("project/record-prompts"), "").unwrap();
    let service = Service::bind_native(f.config(), Arc::new(Routes))
        .await
        .unwrap();
    let registered = service
        .register(&f.0.join("project"), "Answer files")
        .await
        .unwrap();
    let id = registered["projectId"].as_str().unwrap().to_owned();
    service.activate(&id).await.unwrap();
    let runner = tokio::spawn(service.clone().serve());
    let store = f.store();
    let created = service
        .workspace(command(
            &id,
            "tasks.create",
            json!(id),
            "create",
            json!({"description":"Answer files","checkout":{"kind":"main"}}),
        ))
        .await
        .unwrap();
    let started = service
        .workspace(command(
            &id,
            "tasks.start",
            created["target"].clone(),
            "start",
            json!({}),
        ))
        .await
        .unwrap();
    let execution = started["target"].as_str().unwrap().to_owned();
    tokio::time::timeout(Duration::from_secs(20), async {
        while !store
            .read(|db| {
                Ok(db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM pending_questions WHERE status='open')",
                    [],
                    |r| r.get::<_, bool>(0),
                )?)
            })
            .unwrap()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("no question was asked");
    let page = service
        .workspace(
            json!({"protocol":{"major":1,"minor":8},"projectId":id,"requestId":"questions",
        "operation":"decisions.list","target":execution,"cursor":null,"limit":100}),
        )
        .await
        .unwrap();
    let d = &page["items"][0];
    // The owner chooses an option, adds their own words and attaches a file: one answer.
    let brief = d["options"][1].clone();
    assert_eq!(brief["label"], "Brief", "{d}");
    let answer = |request: &str, files: Value| {
        let mut c = command(
            &id,
            "decisions.answer",
            d["decisionId"].clone(),
            request,
            json!({"executionId":execution,"acpSessionId":d["acpSessionId"],"batchId":null,"answers":[{
                "decisionId":d["decisionId"],"questionId":d["questionId"],"expectedVersion":d["version"],
                "optionId":brief["optionId"],"text":"Brief\n\nsee the screenshot","attachments":files}]}),
        );
        c["expectedVersion"] = d["version"].clone();
        c["ownerEpoch"] = d["ownerEpoch"].clone();
        c
    };
    let refused = service
        .workspace(answer(
            "answer-bad",
            json!([wire_file("shot.png", "image/png", PNG_BYTES)]),
        ))
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(refused, "inline_attachment_refused");
    let shot = sent_file(&service, "shot.png", "image/png", PNG_BYTES).await;
    assert_eq!(
        store
            .read(|db| Ok(
                db.query_row("SELECT count(*) FROM source_revisions", [], |r| r
                    .get::<_, i64>(0))?
            ))
            .unwrap(),
        0
    );
    let command = answer("answer", json!([shot.clone()]));
    let receipt = service
        .workspace(command.clone())
        .await
        .unwrap_or_else(|e| panic!("answer with files refused: {e}"));
    assert_eq!(service.workspace(command).await.unwrap(), receipt);
    assert_eq!(
        store
            .read(|db| Ok(
                db.query_row("SELECT count(*) FROM source_revisions", [], |r| r
                    .get::<_, i64>(0))?
            ))
            .unwrap(),
        1
    );
    tokio::time::timeout(Duration::from_secs(25), async {
        while !engine_prompts(&f).iter().any(carries_image) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the answered turn never received the image block");
    // The answered turn's prompt carries the chosen option and the owner's words with the file.
    let delivered = engine_prompts(&f).into_iter().find(carries_image).unwrap();
    assert!(
        delivered
            .to_string()
            .contains(r"Brief\n\nsee the screenshot"),
        "{delivered}"
    );
    // The settled question reads its option, the owner's words and its own file, also on a later read.
    let page = service
        .workspace(
            json!({"protocol":{"major":1,"minor":8},"projectId":id,"requestId":"questions-after",
        "operation":"decisions.list","target":execution,"cursor":null,"limit":100}),
        )
        .await
        .unwrap();
    let settled = &page["items"][0];
    assert_eq!(settled["status"], "answered", "{settled}");
    assert_eq!(settled["answerText"], "Brief\n\nsee the screenshot");
    assert_eq!(settled["answerAttachments"], json!([shot]), "{settled}");
    store
        .read(|db| {
            let payload: String = db.query_row(
                "SELECT payload_json FROM runtime_events WHERE type='USER_ANSWER_ATTACHMENTS'",
                [],
                |r| r.get(0),
            )?;
            assert!(
                payload.contains("shot.png") && !payload.contains("iVBOR"),
                "{payload}"
            );
            let owners: Value = serde_json::from_str(&payload).unwrap();
            assert_eq!(
                owners["question_ids"],
                json!([d["questionId"]]),
                "{payload}"
            );
            let command_json: String = db.query_row(
                "SELECT coalesce(group_concat(payload_json),'') FROM runtime_events",
                [],
                |r| r.get(0),
            )?;
            assert!(
                !command_json.contains("iVBOR"),
                "file bytes reached an event"
            );
            Ok(())
        })
        .unwrap();
    // The answer's file is kept like a message's: a saved product record references it,
    // so the retention sweep keeps it past the unsent grace while it removes a stale
    // upload nothing references, and the settled question's chip still opens.
    let state = f.0.join("state");
    let product_file = state.join("product").join(format!("{id}.json"));
    let saved = |path: &std::path::Path| -> Value {
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    };
    let task = created["target"].as_str().unwrap();
    let digest = shot["sha256"].as_str().unwrap().to_owned();
    let kept = |p: &Value| {
        p["answerFiles"][task]["attachments"]
            .as_array()
            .is_some_and(|a| a.iter().any(|r| r["sha256"] == json!(digest)))
    };
    assert!(kept(&saved(&product_file)), "{}", saved(&product_file));
    let stray = sent_file(&service, "stray.txt", "text/plain", b"never sent").await;
    let age = |sha: &Value| {
        std::fs::File::options()
            .write(true)
            .open(state.join("attachments").join(sha.as_str().unwrap()))
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(25 * 3600))
            .unwrap();
    };
    age(&shot["sha256"]);
    age(&stray["sha256"]);
    machine(&service, "cleanup.run", "", json!({})).await;
    assert!(state.join("attachments").join(&digest).is_file());
    assert!(!state
        .join("attachments")
        .join(stray["sha256"].as_str().unwrap())
        .exists());
    let opened = machine(
        &service,
        "product.attachment",
        "",
        json!({"action":"read","sha256":digest}),
    )
    .await;
    assert_eq!(opened["size"], json!(PNG_BYTES.len()), "{opened}");
    // An answer recorded before answers were kept (no saved reference) becomes
    // referenced from Core's exact record on the next product read, and is then kept.
    let mut legacy = saved(&product_file);
    legacy.as_object_mut().unwrap().remove("answerFiles");
    std::fs::write(&product_file, serde_json::to_vec(&legacy).unwrap()).unwrap();
    machine(&service, "product.read", &id, Value::Null).await;
    assert!(kept(&saved(&product_file)), "{}", saved(&product_file));
    age(&shot["sha256"]);
    machine(&service, "cleanup.run", "", json!({})).await;
    machine(
        &service,
        "product.attachment",
        "",
        json!({"action":"read","sha256":digest}),
    )
    .await;
    service.stop().await.unwrap();
    let _ = runner.await;
}

/// A fixture tool call with the goal-outcome fields the advertised contract requires
/// filled in when the fixture leaves them out (one outcome `goal`, delivered and done).
fn fixture_defaults(mut call: Value) -> Value {
    let name = call["name"].as_str().unwrap_or_default().to_owned();
    let arguments = &mut call["arguments"];
    if name == "plan_submit" {
        fixture_choices::fill_plan_choices(&mut arguments["plan"]);
    }
    match name.as_str() {
        "plan_submit" if arguments["plan"]["outcomes"].is_null() => {
            arguments["plan"]["outcomes"] = json!([{"id":"goal","statement":"The requested work is done"}]);
            for task in arguments["plan"]["tasks"].as_array_mut().into_iter().flatten() {
                if task["delivers"].is_null() {
                    task["delivers"] = json!(["goal"]);
                }
            }
        }
        "synthesis_submit" | "answer_submit" if arguments["outcomes"].is_null() => {
            arguments["outcomes"] = json!([{"id":"goal","status":"done","evidence":"fixture"}]);
        }
        "result_submit" if arguments["verdict"].is_null() && arguments["objective_status"].is_null() => {
            arguments["objective_status"] = json!("complete");
        }
        "result_submit"
            if arguments["verdict"].as_str().is_some_and(|v| v.eq_ignore_ascii_case("APPROVE"))
                && arguments["goal_coverage"].is_null() =>
        {
            arguments["goal_coverage"] = json!([{"id":"goal","delivered":true}]);
        }
        _ => {}
    }
    call
}
