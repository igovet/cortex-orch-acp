use cortex_engine::{
    broker::Handler,
    external::{ExternalCore, ExternalLaunch, ExternalProxy, Grants, Reservation},
    gateway::{Channel, Credentials},
    Error, FutureResult,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
struct Core {
    live: AtomicBool,
    requests: Mutex<HashMap<String, (String, Option<Value>)>>,
    dispatches: AtomicUsize,
}
impl ExternalCore for Core {
    fn authorize<'a>(&'a self, _: &'a Credentials, _: &'a str) -> FutureResult<'a, Channel> {
        Box::pin(async move {
            if !self.live.load(Ordering::SeqCst) {
                return Err(Error::Forbidden);
            }
            Ok(Channel {
                task: "fixture".into(),
                attempt: "fixture".into(),
                owner_epoch: 1,
                principal: "fixture".into(),
                role: "worker".into(),
                profile: Some("worker-backend-dev".into()),
                stage: Some("execution".into()),
            })
        })
    }
    fn reserve<'a>(
        &'a self,
        _: &'a Credentials,
        _: &'a Channel,
        _: &'a str,
        id: Value,
        digest: String,
    ) -> FutureResult<'a, Reservation> {
        Box::pin(async move {
            let mut r = self.requests.lock().unwrap();
            if let Some((d, response)) = r.get(&id.to_string()) {
                if *d != digest {
                    return Err(Error::Invalid);
                }
                return Ok(match response {
                    Some(reply) => Reservation::Replay(reply.clone()),
                    None => Reservation::Unknown,
                });
            }
            r.insert(id.to_string(), (digest, None));
            self.dispatches.fetch_add(1, Ordering::SeqCst);
            Ok(Reservation::Dispatch)
        })
    }
    fn complete<'a>(
        &'a self,
        _: &'a Credentials,
        _: &'a str,
        id: Value,
        reply: Value,
    ) -> FutureResult<'a, ()> {
        Box::pin(async move {
            self.requests
                .lock()
                .unwrap()
                .get_mut(&id.to_string())
                .unwrap()
                .1 = Some(reply);
            Ok(())
        })
    }
}
fn core() -> Arc<Core> {
    Arc::new(Core {
        live: AtomicBool::new(true),
        requests: Mutex::new(HashMap::new()),
        dispatches: AtomicUsize::new(0),
    })
}
async fn proxy(mode: &str, c: Arc<Core>) -> ExternalProxy {
    let home = std::env::current_dir().unwrap();
    ExternalProxy::launch(
        ExternalLaunch {
            executable: PathBuf::from(env!("CARGO_BIN_EXE_fake-engine")),
            args: vec![mode.into()],
            cwd: home,
            environment: BTreeMap::new(),
        },
        Credentials::new(
            "ch_123456abcdef".into(),
            std::env::current_dir().unwrap(),
            "fixture-secret-12345".into(),
        )
        .unwrap(),
        c,
        Grants {
            name: "fixture".into(),
            allowed_tools: BTreeSet::from(["lookup".into(), "hang".into()]),
            always_load: BTreeSet::from(["lookup".into()]),
            read_only_tools: BTreeSet::from(["lookup".into()]),
            coordinator_tools: None,
        },
    )
    .await
    .unwrap()
}
fn request(id: u64, tool: &str) -> Value {
    let arguments = match tool {
        "search_graph" => json!({"project":"fixture"}),
        "search_code" => json!({"project":"fixture","pattern":"reference"}),
        "get_code_snippet" => json!({"project":"fixture","qualified_name":"root.symbol"}),
        "trace_path" => json!({"project":"fixture","function_name":"root.symbol"}),
        _ => json!({}),
    };
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":tool,"arguments":arguments}})
}
#[tokio::test]
async fn external_filter_receipts_replay_and_conflict() {
    let c = core();
    let p = proxy("external", c.clone()).await;
    let tools = p
        .handle(json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 1);
    assert_eq!(
        tools["result"]["tools"][0]["_meta"]["anthropic/alwaysLoad"],
        true
    );
    assert!(p
        .handle(request(2, "write"))
        .await
        .unwrap()
        .unwrap()
        .get("error")
        .is_some());
    let r = p.handle(request(3, "lookup")).await.unwrap().unwrap();
    assert!(r.get("result").is_some());
    assert_eq!(p.handle(request(3, "lookup")).await.unwrap().unwrap(), r);
    let mut changed = request(3, "lookup");
    changed["params"]["arguments"] = json!({"different":true});
    assert!(p
        .handle(changed)
        .await
        .unwrap()
        .unwrap()
        .get("error")
        .is_some());
    assert_eq!(c.dispatches.load(Ordering::SeqCst), 1);
    let r = p
        .handle(json!({"jsonrpc":"2.0","id":4,"method":"resources/list"}))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(r["result"]["resources"], json!([]));
    assert!(p
        .handle(json!({"jsonrpc":"2.0","id":5,"method":"sampling/createMessage"}))
        .await
        .unwrap()
        .unwrap()
        .get("error")
        .is_some());
    p.shutdown().await.unwrap();
}
#[tokio::test]
async fn mismatched_response_and_dropped_action_stay_unknown() {
    let c = core();
    let p = proxy("mismatch", c.clone()).await;
    assert!(p
        .handle(request(1, "lookup"))
        .await
        .unwrap()
        .unwrap()
        .get("error")
        .is_some());
    assert!(
        p.handle(request(1, "lookup")).await.unwrap().unwrap()["error"]["message"]
            == "deadline_outcome_unknown"
    );
    assert_eq!(c.dispatches.load(Ordering::SeqCst), 1);
    p.shutdown().await.unwrap();
    let c = core();
    let p = proxy("external", c.clone()).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(40), p.handle(request(2, "hang")))
            .await
            .is_err()
    );
    assert!(
        p.handle(request(2, "hang")).await.unwrap().unwrap()["error"]["message"]
            == "deadline_outcome_unknown"
    );
    assert_eq!(c.dispatches.load(Ordering::SeqCst), 1);
    p.shutdown().await.unwrap();
}
#[tokio::test]
async fn revoked_external_channel_cannot_dispatch() {
    let c = core();
    let p = proxy("external", c.clone()).await;
    c.live.store(false, Ordering::SeqCst);
    assert!(p
        .handle(request(1, "lookup"))
        .await
        .unwrap()
        .unwrap()
        .get("error")
        .is_some());
    assert_eq!(c.dispatches.load(Ordering::SeqCst), 0);
    tokio::time::timeout(Duration::from_secs(3), p.shutdown())
        .await
        .unwrap()
        .unwrap();
}

/// A server that exits on its own leaves a short, credential-filtered last stderr line
/// so a withheld server can be explained.
#[tokio::test]
async fn an_exited_server_exposes_a_safe_last_stderr_line() {
    let launch = |script: &str| ExternalLaunch {
        executable: PathBuf::from("/bin/sh"),
        args: vec!["-c".into(), script.into()],
        cwd: std::env::current_dir().unwrap(),
        environment: BTreeMap::new(),
    };
    for (script, expected) in [
        ("echo first >&2; echo 'node: Permission denied: /etc/ssl/openssl.cnf' >&2; exit 3", "node: Permission denied: /etc/ssl/openssl.cnf"),
        ("echo 'Authorization Bearer abc123' >&2; exit 3", "<redacted> <redacted> <redacted>"),
    ] {
        let p = ExternalProxy::launch(
            launch(script),
            Credentials::new("ch_123456abcdef".into(), std::env::current_dir().unwrap(), "fixture-secret-12345".into()).unwrap(),
            core(),
            Grants {
                name: "fixture".into(),
                allowed_tools: BTreeSet::from(["lookup".into()]),
                always_load: BTreeSet::new(),
                read_only_tools: BTreeSet::new(),
                coordinator_tools: None,
            },
        )
        .await
        .unwrap();
        for _ in 0..100 {
            if p.exited() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(p.exited());
        assert_eq!(p.stderr_line().as_deref(), Some(expected));
    }
}

struct ExternalFixture(PathBuf);
impl ExternalFixture {
    fn new() -> Self {
        use std::os::unix::fs::DirBuilderExt;
        let parent = std::env::temp_dir();
        for nonce in 0..100 {
            let root = parent.join(format!("cortex-external-overlap-{}-{nonce}", std::process::id()));
            match std::fs::DirBuilder::new().mode(0o700).create(&root) {
                Ok(()) => return Self(root),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("failed to create disposable external fixture: {error}"),
            }
        }
        panic!("no disposable external fixture directory");
    }

    async fn start(&self, core: Arc<Core>, name: &str, grant_search_code: bool) -> ExternalProxy {
        let executable = self.0.join("codebase-memory-mcp");
        let fake = env!("CARGO_BIN_EXE_fake-engine");
        if std::fs::hard_link(fake, &executable).is_err() {
            std::fs::copy(fake, &executable).unwrap();
        }
        let mut read_only_tools = BTreeSet::from(["search_graph".into(), "get_code_snippet".into(), "trace_path".into(), "unknown_read".into()]);
        if grant_search_code {
            read_only_tools.insert("search_code".into());
        }
        ExternalProxy::launch(
            ExternalLaunch {
                executable,
                args: vec![],
                cwd: self.0.clone(),
                environment: BTreeMap::from([("CORTEX_EXTERNAL_OVERLAP_FIXTURE".into(), "1".into())]),
            },
            Credentials::new("ch_123456abcdef".into(), self.0.clone(), "fixture-secret-12345".into()).unwrap(),
            core,
            Grants {
                name: name.into(),
                allowed_tools: BTreeSet::from(["search_graph".into(), "search_code".into(), "get_code_snippet".into(), "trace_path".into(), "unknown_read".into(), "mutate".into()]),
                read_only_tools,
                coordinator_tools: None,
                always_load: BTreeSet::new(),
            },
        ).await.unwrap()
    }
}
impl Drop for ExternalFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn discover(proxy: &ExternalProxy) {
    for (method, id) in [("initialize", Some(-9)), ("notifications/initialized", None), ("tools/list", Some(8))] {
        let mut request = json!({"jsonrpc":"2.0","method":method});
        if let Some(id) = id {
            request["id"] = json!(id);
            let reply = proxy.handle(request).await.unwrap().unwrap();
            assert_eq!(reply["id"], id);
            assert!(reply.get("result").is_some(), "{reply}");
        } else {
            assert!(proxy.handle(request).await.unwrap().is_none());
        }
    }
}

#[tokio::test]
async fn trusted_same_server_reads_overlap_and_restore_out_of_order_caller_ids() {
    let fixture = ExternalFixture::new();
    let core = core();
    let p = fixture.start(core.clone(), "codebase-memory-mcp", true).await;
    let mut graph = request(101, "search_graph");
    graph["id"] = json!("graph-caller");
    graph["params"]["arguments"]["pair"] = json!(true);
    let mut code = request(422, "search_code");
    code["params"]["arguments"]["pair"] = json!(true);
    assert!(!p.independent(&graph));
    discover(&p).await;
    assert!(p.independent(&graph) && p.independent(&code));
    assert!(p.independent(&request(424, "get_code_snippet")));
    let mut trace = request(425, "trace_path");
    assert!(p.independent(&trace));
    trace["params"]["arguments"]["cursor"] = json!("previous-page");
    assert!(!p.independent(&trace));
    for tool in ["unknown_read", "mutate"] {
        assert!(!p.independent(&request(100, tool)));
    }
    let mut malformed = graph.clone();
    malformed["params"]["arguments"] = json!([]);
    assert!(!p.independent(&malformed));
    let (graph_reply, code_reply) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(p.handle(graph.clone()), p.handle(code))
    }).await.expect("independent read replies could not overlap");
    assert_eq!(graph_reply.unwrap().unwrap(), json!({"jsonrpc":"2.0","id":"graph-caller","result":{"tool":"search_graph"}}));
    assert_eq!(code_reply.unwrap().unwrap(), json!({"jsonrpc":"2.0","id":422,"result":{"tool":"search_code"}}));
    assert_eq!(core.dispatches.load(Ordering::SeqCst), 2);
    assert_eq!(p.handle(graph).await.unwrap().unwrap()["result"]["tool"], "search_graph");
    assert_eq!(core.dispatches.load(Ordering::SeqCst), 2);
    p.shutdown().await.unwrap();
}

#[tokio::test]
async fn unknown_reads_mutations_and_control_wait_for_a_running_external_read() {
    let fixture = ExternalFixture::new();
    let core = core();
    let p = fixture.start(core.clone(), "codebase-memory-mcp", true).await;
    discover(&p).await;
    let mut graph = request(101, "search_graph");
    graph["params"]["arguments"]["hold"] = json!(true);
    let graph = p.handle(graph);
    tokio::pin!(graph);
    tokio::time::timeout(Duration::from_secs(3), async {
        tokio::select! {
            _ = &mut graph => panic!("the fixture read finished before release"),
            _ = async {
                while !fixture.0.join("entered").is_file() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            } => {}
        }
    }).await.unwrap();
    let unknown = p.handle(request(102, "unknown_read"));
    let mutation = p.handle(request(103, "mutate"));
    let ping = p.handle(json!({"jsonrpc":"2.0","id":104,"method":"ping"}));
    tokio::pin!(unknown, mutation, ping);
    tokio::select! {
        _ = &mut unknown => panic!("unknown tool bypassed the barrier"),
        _ = &mut mutation => panic!("mutation bypassed the barrier"),
        _ = &mut ping => panic!("control bypassed the barrier"),
        _ = tokio::time::sleep(Duration::from_millis(60)) => {}
    }
    assert_eq!(core.dispatches.load(Ordering::SeqCst), 1);
    std::fs::write(fixture.0.join("release"), b"finish").unwrap();
    let result = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(&mut graph, &mut unknown, &mut mutation, &mut ping)
    }).await.unwrap();
    assert_eq!(result.0.unwrap().unwrap()["result"]["tool"], "search_graph");
    assert_eq!(result.1.unwrap().unwrap()["result"]["tool"], "unknown_read");
    assert_eq!(result.2.unwrap().unwrap()["result"]["tool"], "mutate");
    assert!(result.3.unwrap().unwrap().get("result").is_some());
    assert_eq!(core.dispatches.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn concurrency_requires_exact_registry_identity_and_read_grant() {
    for (server, allowed) in [("another-server", true), ("codebase-memory-mcp", false)] {
        let fixture = ExternalFixture::new();
        let p = fixture.start(core(), server, allowed).await;
        discover(&p).await;
        assert!(!p.independent(&request(101, "search_code")));
        p.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn dropping_a_concurrent_external_read_fences_both_in_flight_exchanges() {
    let fixture = ExternalFixture::new();
    let core = core();
    let p = fixture.start(core.clone(), "codebase-memory-mcp", true).await;
    discover(&p).await;
    let mut hold = request(201, "search_graph");
    hold["params"]["arguments"]["hold"] = json!(true);
    let mut first = Box::pin(p.handle(hold));
    tokio::time::timeout(Duration::from_secs(3), async {
        tokio::select! {
            _ = &mut first => panic!("held read unexpectedly settled"),
            _ = async {
                while !fixture.0.join("entered").is_file() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            } => {}
        }
    }).await.unwrap();
    let second_request = request(202, "search_code");
    let mut second = Box::pin(p.handle(second_request.clone()));
    tokio::time::timeout(Duration::from_secs(3), async {
        tokio::select! {
            _ = &mut first => panic!("held read unexpectedly settled"),
            _ = &mut second => panic!("sibling unexpectedly settled"),
            _ = async {
                while core.dispatches.load(Ordering::SeqCst) < 2 {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            } => {}
        }
    }).await.unwrap();
    drop(first);
    let reply = tokio::time::timeout(Duration::from_secs(3), second)
        .await.unwrap().unwrap().unwrap();
    assert_eq!(reply["id"], 202);
    assert!(reply.get("error").is_some(), "{reply}");
    assert!(p.exited());
    let replay = p.handle(second_request.clone()).await.unwrap().unwrap();
    assert!(replay.get("error").is_some());
    assert_eq!(core.dispatches.load(Ordering::SeqCst), 2);
    assert!(core.requests.lock().unwrap().values().all(|(_, reply)| reply.is_none()));
    core.live.store(false, Ordering::SeqCst);
    assert!(p.authorize_independent_reply(&second_request).await.is_err());
    p.shutdown().await.unwrap();
}
