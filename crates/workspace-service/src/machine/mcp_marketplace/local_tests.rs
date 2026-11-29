use super::*;
use crate::{native_mcp::Registry, native_routes::RouteEnvironment};
use cortex_engine::{
    environment::EngineKind,
    external::{ExternalCore, Reservation},
    gateway::{Channel, Credentials},
    Error, FutureResult,
};
use std::fs;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
};

struct Fixture {
    base: PathBuf,
    config: crate::Config,
    cache: PathBuf,
    launcher: PathBuf,
    registry: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "cw-marketplace-{}",
            crate::native_effects::identity().unwrap()
        ));
        crate::local::private_directory(&base).unwrap();
        let config_base = base.join("settings");
        let folder = config_base.join("cortex");
        crate::local::private_tree(&folder).unwrap();
        let mut launch = crate::LaunchSpec::bare();
        launch.dev_config = Some(config_base);
        let config = crate::Config {
            runtime_dir: base.join("runtime"),
            state_dir: base.join("state"),
            allowed_root: base.clone(),
            launch,
            request_timeout: Duration::from_secs(3),
            shutdown_timeout: Duration::from_millis(100),
            event_capacity: 16,
        };
        let fixture = Self {
            cache: base.join("cache"),
            launcher: base.join("fake-launcher"),
            registry: folder.join("mcp-servers.json"),
            base,
            config,
        };
        fixture.write_registry(&json!({
            "version":1, "containment":"none", "untouched":"metadata",
            "servers":{"retained":{
                "enabled":false,"command":"/bin/false","allowed_tools":["other"],
                "custom":"retained"
            }}
        }));
        fixture
    }

    fn write_registry(&self, data: &Value) {
        fs::write(&self.registry, serde_json::to_vec(data).unwrap()).unwrap();
        fs::set_permissions(&self.registry, fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn peer(&self, tools: &str) {
        self.script(&format!(
            r#"read -r line || exit 1
printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":"2024-11-05"}}}}'
read -r line || exit 1
read -r line || exit 1
printf '%s\n' '{{"jsonrpc":"2.0","id":2,"result":{{"tools":{tools}}}}}'
read -r line
"#
        ));
    }

    fn script(&self, body: &str) {
        super::super::write_fixture_program(&self.launcher, &format!("#!/bin/sh\n{body}"));
    }

    fn locate(&self, _: &str) -> Option<PathBuf> {
        Some(self.launcher.clone())
    }

    fn deadline(&self) -> Instant {
        Instant::now() + Duration::from_secs(10)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn npm() -> Plan {
    Plan::from_package(&json!({
        "registryType":"npm","identifier":"fixture","version":"1.2.3",
        "transport":{"type":"stdio"},
        "environmentVariables":[{"name":"SERVICE_TOKEN","isRequired":true,"isSecret":true}]
    }))
    .unwrap()
}

fn draft(plan: &Plan) -> Value {
    json!({
        "id":{"name":"io.example/fixture","version":"1.2.3"},
        "packageIndex":0,"package":plan.identity(),"planRevision":plan.preview()["planRevision"],
        "serverName":"fixture","isolation":"contained","noneConfirmed":false,
        "environment":{"SERVICE_TOKEN":"fixture-only-value"},"arguments":{}
    })
}

fn install(draft: Value, id: &Value, rev: &str) -> Value {
    json!({
        "draft":draft,"probeId":id,"expectedRevision":rev,
        "allowedTools":["read","write"],"readOnlyTools":["read"],
        "allowedToolsConfirmed":true,"readOnlyToolsConfirmed":true
    })
}

#[tokio::test]
async fn marketplace_install_failed_empty_and_timed_out_probes_leave_registry_byte_exact() {
    let f = Fixture::new();
    let expected = fs::read(&f.registry).unwrap();
    let probes = Probes::default();
    for (program, duration, code) in [
        ("exit 1", 4_000, "mcp_marketplace_probe_failed"),
        (
            "read -r line; read -r line",
            1_400,
            "mcp_marketplace_probe_timeout",
        ),
        ("", 4_000, "mcp_marketplace_probe_empty"),
    ] {
        if program.is_empty() {
            f.peer("[]");
        } else {
            f.script(program);
        }
        let plan = npm();
        let request = draft(&plan);
        let result = probes
            .observe(
                serde_json::from_value(request.clone()).unwrap(),
                plan,
                &f.cache,
                &|name| f.locate(name),
                Instant::now() + Duration::from_millis(duration),
            )
            .await
            .unwrap_err();
        assert_eq!(result.code, code);
        assert_eq!(fs::read(&f.registry).unwrap(), expected);
        assert!(probes.0.lock().unwrap().is_empty());
        let no_proof = install(request, &json!("fabricated"), "absent");
        assert_eq!(
            probes
                .commit(
                    &f.config,
                    serde_json::from_value(no_proof).unwrap(),
                    &f.cache,
                    &|name| f.locate(name),
                    f.deadline(),
                )
                .unwrap_err()
                .code,
            "mcp_marketplace_probe_required"
        );
    }
}

#[tokio::test]
async fn marketplace_probe_rejects_malformed_tool_schemas_without_a_proof_or_write() {
    let f = Fixture::new();
    let before = fs::read(&f.registry).unwrap();
    let probes = Probes::default();
    for malformed in [
        json!({"name":"write"}),
        json!({"name":"write","inputSchema":null}),
        json!({"name":"write","inputSchema":[]}),
    ] {
        let tools = json!([{"name":"read","inputSchema":{"type":"object"}}, malformed]);
        f.peer(&tools.to_string());

        let plan = npm();
        let result = probes
            .observe(
                serde_json::from_value(draft(&plan)).unwrap(),
                plan,
                &f.cache,
                &|name| f.locate(name),
                f.deadline(),
            )
            .await
            .unwrap_err();
        assert_eq!(result.code, "mcp_marketplace_probe_failed");
        assert!(probes.0.lock().unwrap().is_empty());
        assert_eq!(fs::read(&f.registry).unwrap(), before);
    }
}

#[tokio::test]
async fn marketplace_install_appends_exactly_one_and_attaches_explicit_role_grants() {
    let f = Fixture::new();
    let before = fs::read(&f.registry).unwrap();
    f.peer(r#"[{"name":"read","inputSchema":{"type":"object"},"description":"fixture-only-value","annotations":{"destructiveHint":true}},{"name":"write","inputSchema":{"type":"object"},"annotations":{"readOnlyHint":true}}]"#);
    let plan = npm();
    let request = draft(&plan);
    let cache = plan.cache_path(&f.cache).unwrap().unwrap();
    let probes = Probes::default();
    let observed = probes
        .observe(
            serde_json::from_value(request.clone()).unwrap(),
            plan,
            &f.cache,
            &|name| f.locate(name),
            f.deadline(),
        )
        .await
        .unwrap();
    assert_eq!(
        observed["tools"],
        json!([
            {"name":"read","hint":"destructive"},{"name":"write","hint":"read"}
        ])
    );
    assert!(!observed.to_string().contains("fixture-only-value"));
    assert_eq!(fs::read(&f.registry).unwrap(), before);
    assert_eq!(
        fs::metadata(&cache).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let revision = crate::machine::project_config_save::token(Some(&before));
    let params = install(request, &observed["probeId"], &revision);
    let commit = |params: Value| {
        probes.commit(
            &f.config,
            serde_json::from_value(params).unwrap(),
            &f.cache,
            &|name| f.locate(name),
            f.deadline(),
        )
    };
    for (field, value, code) in [
        ("expectedRevision", json!("absent"), "revision_conflict"),
        (
            "readOnlyToolsConfirmed",
            json!(false),
            "mcp_marketplace_grants_unconfirmed",
        ),
        (
            "allowedToolsConfirmed",
            json!(false),
            "mcp_marketplace_grants_unconfirmed",
        ),
        (
            "allowedTools",
            json!(["missing", "read"]),
            "mcp_marketplace_grants_invalid",
        ),
        (
            "readOnlyTools",
            json!(["missing"]),
            "mcp_marketplace_grants_invalid",
        ),
        ("allowedTools", json!([]), "mcp_marketplace_grants_invalid"),
    ] {
        let mut rejected = params.clone();
        rejected[field] = value;
        assert_eq!(commit(rejected).unwrap_err().code, code);
        assert_eq!(fs::read(&f.registry).unwrap(), before);
    }
    let mut substituted = params.clone();
    substituted["draft"]["environment"]["SERVICE_TOKEN"] = json!("different-value");
    assert_eq!(
        commit(substituted).unwrap_err().code,
        "mcp_marketplace_probe_required"
    );
    let saved = commit(params.clone()).unwrap();
    assert_eq!(saved["changed"], true);
    assert_eq!(saved["name"], "fixture");
    assert!(!saved.to_string().contains("fixture-only-value"));
    assert_eq!(
        commit(params).unwrap_err().code,
        "mcp_marketplace_probe_required"
    );
    let data: Value = serde_json::from_slice(&fs::read(&f.registry).unwrap()).unwrap();
    let original: Value = serde_json::from_slice(&before).unwrap();
    assert_eq!(data["untouched"], original["untouched"]);
    assert_eq!(data["servers"]["retained"], original["servers"]["retained"]);
    assert_eq!(data["containment"], "none");
    let installed = &data["servers"]["fixture"];
    assert_eq!(installed["containment"], "contained");
    assert_eq!(installed["allowed_tools"], json!(["read", "write"]));
    assert_eq!(installed["read_only_tools"], json!(["read"]));
    assert_eq!(installed["read_paths"], json!([cache]));
    assert_eq!(installed["write_paths"], json!([cache]));
    assert!(!installed["args"].to_string().contains("fixture-only-value"));

    let env = RouteEnvironment {
        home: f.base.clone(),
        config: f.base.join("settings"),
        state: f.base.join("state"),
        routing_override: None,
    };
    let loaded = Registry::load(&env).unwrap();
    let root = f.base.join("project");
    fs::create_dir(&root).unwrap();
    for (role, profile, expected_tools) in [
        ("worker", Some("worker-general"), &["read", "write"][..]),
        ("coordinator", None, &["read"][..]),
    ] {
        let channel = Channel {
            task: "fixture".into(),
            attempt: "probe".into(),
            owner_epoch: 1,
            principal: role.into(),
            role: role.into(),
            profile: profile.map(str::to_owned),
            stage: (role == "worker").then(|| "execution".into()),
        };
        let mut attached = vec![];
        let mut withheld = vec![];
        loaded
            .attach(
                &channel,
                EngineKind::Codex,
                &root,
                &[],
                &f.base,
                &f.launcher,
                || {
                    Credentials::new(
                        "ch_000000000001".into(),
                        root.clone(),
                        "fixture-secret-for-broker".into(),
                    )
                },
                Arc::new(ObserveOnlyCore(channel.clone())),
                &mut attached,
                &mut withheld,
            )
            .await
            .unwrap();
        assert!(
            withheld.is_empty(),
            "{:?}",
            withheld.iter().map(|w| w.reason).collect::<Vec<_>>()
        );
        let entry = attached.pop().expect("marketplace server attached");
        assert!(attached.is_empty());
        // Connect as the fixture engine to the installed relay's broker, using
        // the endpoint supplied to the real stdio adapter.
        entry.bind(std::process::id()).unwrap();
        let endpoint = serde_json::to_value(entry.entry()).unwrap()["args"][0]
            .as_str()
            .map(PathBuf::from)
            .unwrap();
        let token = fs::read_to_string(endpoint.parent().unwrap().join("relay.token")).unwrap();
        let listed = tokio::time::timeout(Duration::from_secs(3), async {
            let stream = UnixStream::connect(endpoint).await.unwrap();
            let mut relay = BufReader::new(stream);
            relay
                .write_all(format!("{token}\n").as_bytes())
                .await
                .unwrap();
            let mut line = String::new();
            for (request, expected_id) in [
                (
                    concat!(
                        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}}"#,
                        "\n"
                    ),
                    1,
                ),
                (
                    concat!(
                        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                        "\n",
                        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
                        "\n"
                    ),
                    2,
                ),
            ] {
                relay.write_all(request.as_bytes()).await.unwrap();
                line.clear();
                assert_ne!(relay.read_line(&mut line).await.unwrap(), 0);
                let reply: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(reply["id"], expected_id);
                assert!(reply["result"].is_object());
            }
            serde_json::from_str::<Value>(&line).unwrap()
        })
        .await
        .unwrap();
        let names: Vec<_> = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, expected_tools, "{role}");
        entry.shutdown().await.unwrap();
    }

    // An installed server can print a bare credential on exit; it must not
    // appear in the attachment diagnostic even without a secret-looking label.
    f.script(r#"printf '%s\n' "$SERVICE_TOKEN" >&2"#);
    let channel = Channel {
        task: "fixture".into(),
        attempt: "probe".into(),
        owner_epoch: 1,
        principal: "coordinator".into(),
        role: "coordinator".into(),
        profile: None,
        stage: None,
    };
    let mut attached = vec![];
    loaded
        .attach(
            &channel,
            EngineKind::Codex,
            &root,
            &[],
            &f.base,
            &f.launcher,
            || {
                Credentials::new(
                    "ch_000000000001".into(),
                    root.clone(),
                    "fixture-secret-for-broker".into(),
                )
            },
            Arc::new(ObserveOnlyCore(channel.clone())),
            &mut attached,
            &mut vec![],
        )
        .await
        .unwrap();
    let entry = attached.pop().unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(line) = entry.stderr_line() {
                assert_eq!(line, "<redacted>");
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    entry.shutdown().await.unwrap();
}

struct ObserveOnlyCore(Channel);
impl ExternalCore for ObserveOnlyCore {
    fn authorize<'a>(&'a self, _: &'a Credentials, _: &'a str) -> FutureResult<'a, Channel> {
        Box::pin(async { Ok(self.0.clone()) })
    }

    fn reserve<'a>(
        &'a self,
        _: &'a Credentials,
        _: &'a Channel,
        _: &'a str,
        _: Value,
        _: String,
    ) -> FutureResult<'a, Reservation> {
        Box::pin(async { Err(Error::Forbidden) })
    }

    fn complete<'a>(
        &'a self,
        _: &'a Credentials,
        _: &'a str,
        _: Value,
        _: Value,
    ) -> FutureResult<'a, ()> {
        Box::pin(async { Err(Error::Forbidden) })
    }
}

#[tokio::test]
async fn marketplace_install_docker_consent_plan_and_executable_checked_before_spawn() {
    let f = Fixture::new();
    let probes = Probes::default();
    let plan = || {
        Plan::from_package(&json!({
            "registryType":"oci","identifier":"docker.io/hashicorp/terraform-mcp-server:1.4.1",
            "transport":{"type":"stdio"},
            "environmentVariables":[{"name":"SERVICE_TOKEN","isRequired":true}]
        }))
        .unwrap()
    };
    let mut request = draft(&plan());
    request["isolation"] = json!("none");
    assert_eq!(
        probes
            .observe(
                serde_json::from_value(request.clone()).unwrap(),
                plan(),
                &f.cache,
                &|_| panic!("unconsented draft reached executable discovery"),
                f.deadline()
            )
            .await
            .unwrap_err()
            .code,
        "mcp_marketplace_none_consent_required"
    );
    request["noneConfirmed"] = json!(true);
    let consented = request.clone();
    request["planRevision"] = json!("0".repeat(64));
    assert_eq!(
        probes
            .observe(
                serde_json::from_value(request).unwrap(),
                plan(),
                &f.cache,
                &|_| panic!("changed plan reached executable discovery"),
                f.deadline()
            )
            .await
            .unwrap_err()
            .code,
        "mcp_marketplace_plan_changed"
    );
    assert_eq!(
        probes
            .observe(
                serde_json::from_value(consented.clone()).unwrap(),
                plan(),
                &f.cache,
                &|_| None,
                f.deadline()
            )
            .await
            .unwrap_err()
            .code,
        "mcp_marketplace_executable_missing"
    );
    assert!(!f.cache.exists());

    // Replays a local Docker CLI shape only; no Docker binary, daemon or image.
    let script = r#"if [ "$1" = container ]; then
    [ -z "${SERVICE_TOKEN+x}" ] || exit 1
    IFS= read -r name < .docker-probe-name || exit 1
    case "$2" in
        rm)
            [ "$#" -eq 4 ] && [ "$3" = --force ] && [ "$4" = "$name" ] || exit 1
            [ MODE = forced ]
            exit
            ;;
        ls)
            [ "$#" -eq 7 ] && [ "$3" = --all ] && [ "$4" = --filter ] &&
                [ "$5" = "name=^/?${name}\$" ] && [ "$6" = --format ] &&
                [ "$7" = '{{.Names}}' ] || exit 1
            printf '%s\n' checked > "$0.checked"
            queries=0
            [ ! -e "$0.count" ] || read -r queries < "$0.count" || exit 1
            queries=$((queries + 1))
            printf '%s\n' "$queries" > "$0.count"
            case MODE in
                absent | incomplete) exit 0;;
                present) printf '%s\n' "$name"; exit 0;;
                removing) [ "$queries" -ge 3 ] || printf '%s\n' "$name"; exit 0;;
                output_error | output_stall | exit_stall | malformed | overlong)
                    # A mistaken retry would see an empty successful response.
                    [ "$queries" -eq 1 ] || exit 0
                    case MODE in
                        output_error) printf '%s\n' "$name"; exit 1;;
                        output_stall) printf '%s\n' "$name"; exec sleep 20;;
                        exit_stall) exec 1>&-; exec sleep 20;;
                        malformed) printf 'wrong\n'; exit 0;;
                        overlong) printf '%s\nextra\n' "$name"; exit 0;;
                    esac
                    ;;
                timed_out) exec sleep 20;;
                *) exit 1;;
            esac
            ;;
        *) exit 1;;
    esac
fi
[ "$1" = run ] && [ "$2" = -i ] && [ "$3" = --rm ] && [ "$4" = --name ] || exit 1
case "$5" in cortex-mcp-probe-*) ;; *) exit 1;; esac
[ "$6" = -e ] && [ "$7" = SERVICE_TOKEN ] && [ "$8" = docker.io/hashicorp/terraform-mcp-server:1.4.1 ] || exit 1
[ "$#" -eq 8 ] && [ "$SERVICE_TOKEN" = fixture-only-value ] || exit 1
printf '%s\n' "$5" > .docker-probe-name
[ MODE = incomplete ] && exit 1
read -r line || exit 1
printf '%s\n' '{"id":1,"result":{"protocolVersion":"2024-11-05"}}'
read -r line || exit 1
read -r line || exit 1
printf '%s\n' '{"id":2,"result":{"tools":[{"name":"read","inputSchema":{"type":"object"}}]}}'
[ MODE = absent ] && exit 0
read -r line
"#;
    let before = fs::read(&f.registry).unwrap();
    let checked = f.launcher.with_extension("checked");
    let count = f.launcher.with_extension("count");
    // Expected absence queries: Some(n) exactly, None for repeated until the
    // bounded window closes. `removing` models Docker's own `--rm` removal
    // still in progress: listed twice, then gone.
    for (mode, succeeds, checks_absence, queries) in [
        ("forced", true, false, Some(0)),
        ("absent", true, true, Some(1)),
        ("removing", true, true, Some(3)),
        ("present", false, true, None),
        ("unavailable", false, true, Some(1)),
        ("output_error", false, true, Some(1)),
        ("output_stall", false, true, Some(1)),
        ("exit_stall", false, true, Some(1)),
        ("malformed", false, true, Some(1)),
        ("overlong", false, true, Some(1)),
        ("timed_out", false, true, Some(1)),
        ("incomplete", false, false, Some(0)),
    ] {
        for stale in [&checked, &count] {
            if stale.exists() {
                fs::remove_file(stale).unwrap();
            }
        }
        f.script(&script.replace("MODE", mode));
        let probes = Probes::default();
        let result = probes
            .observe(
                serde_json::from_value(consented.clone()).unwrap(),
                plan(),
                &f.cache,
                &|name| f.locate(name),
                f.deadline(),
            )
            .await;
        if succeeds {
            let observed = result.unwrap_or_else(|_| panic!("{mode}: probe refused"));
            assert_eq!(observed["tools"], json!([{"name":"read","hint":null}]), "{mode}");
            assert_eq!(probes.0.lock().unwrap().len(), 1, "{mode}");
        } else {
            let error = result.unwrap_err();
            assert_eq!(error.code, "mcp_marketplace_probe_cleanup_unconfirmed", "{mode}");
            assert!(error.message.contains("cortex-mcp-probe-"), "{mode}");
            assert!(!error.message.contains("fixture-only-value"), "{mode}");
            assert!(probes.0.lock().unwrap().is_empty(), "{mode}");
        }
        assert_eq!(checked.exists(), checks_absence, "{mode}");
        let observed = fs::read_to_string(&count).map_or(0, |n| n.trim().parse::<u32>().unwrap());
        match queries {
            Some(n) => assert_eq!(observed, n, "{mode}"),
            None => assert!(observed > 1, "{mode}: absence was queried once"),
        }
        assert_eq!(fs::read(&f.registry).unwrap(), before, "{mode}");
    }
}

#[tokio::test]
async fn marketplace_install_machine_routes_refuse_invalid_input_without_network() {
    let f = Fixture::new();
    let service = crate::Service::bind(f.config.clone()).await.unwrap();
    for (op, params) in [
        ("config.mcp.marketplace.search", json!({"query":"ab"})),
        (
            "config.mcp.marketplace.card",
            json!({"id":{"name":"invalid", "version":"1"}}),
        ),
        (
            workspace_protocol::mcp_marketplace::PROBE,
            json!({"draft":{}}),
        ),
        ("config.mcp.marketplace.install", json!({"draft":{}})),
    ] {
        assert!(crate::machine::native::supported(op));
        let reply = service
            .machine(serde_json::from_value(json!({"op":op,"params":params})).unwrap())
            .await
            .unwrap();
        assert_eq!(reply["ok"], false);
        assert_eq!(reply["code"], "mcp_marketplace_invalid_request");
    }
    service.stop().await.unwrap();
}
