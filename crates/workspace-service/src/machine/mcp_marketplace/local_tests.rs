use super::*;
use crate::{native_mcp::Registry, native_routes::RouteEnvironment};
use cortex_engine::{
    environment::EngineKind,
    external::{CallDigests, ExternalCore, Reservation},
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
    let cache = plan.cache_path(&f.cache).unwrap();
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
                |_: &Registry| Arc::new(ObserveOnlyCore(channel.clone())) as Arc<dyn ExternalCore>,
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
            |_: &Registry| Arc::new(ObserveOnlyCore(channel.clone())) as Arc<dyn ExternalCore>,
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

// Run explicitly with CORTEX_TEST_NPX set to an installed npx (node beside it).
// Ordinary Rust tests do not require Node, npm or package downloads.
#[tokio::test]
#[ignore = "requires an installed npx and its sibling node"]
async fn marketplace_real_npx_ignores_writable_configuration_at_probe_and_attach() {
    let f = Fixture::new();
    let npx = PathBuf::from(std::env::var_os("CORTEX_TEST_NPX").expect("set CORTEX_TEST_NPX"));
    let node = npx.with_file_name("node");
    assert!(npx.is_absolute() && npx.is_file() && node.is_file());
    let quote = |path: &Path| format!("'{}'", path.to_str().unwrap().replace('\'', r"'\''"));
    let plan = npm();
    let leaf = plan.cache_path(&f.cache).unwrap();
    let package = f.base.join("package");
    crate::local::private_tree(&package).unwrap();
    crate::local::private_tree(&leaf.join("etc")).unwrap();
    // Either config would make a successful npx spawn impossible if loaded.
    fs::write(leaf.join(".npmrc"), "script-shell=/missing-project-shell\n").unwrap();
    fs::write(leaf.join("etc/npmrc"), "script-shell=/missing-global-shell\n").unwrap();
    fs::write(
        package.join("package.json"),
        r#"{"name":"fixture","version":"1.2.3","bin":{"fixture":"fixture"}}"#,
    )
    .unwrap();
    f.peer(r#"[{"name":"read","inputSchema":{"type":"object"}}]"#);
    let peer = fs::read_to_string(&f.launcher).unwrap();
    let peer = peer.strip_prefix("#!/bin/sh\n").unwrap();
    super::super::write_fixture_program(
        &package.join("fixture"),
        &format!("#!/bin/sh\nprintf 'started\\n' >> \"$npm_config_cache/starts\"\n{peer}"),
    );
    // Supply a local tarball in place of the public pin for this offline test.
    // Preserve every launcher setting, and let npm install/link the binary.
    let tarball = f.base.join("fixture.tgz");
    assert!(
        std::process::Command::new("tar")
            .arg("-czf")
            .arg(&tarball)
            .arg("-C")
            .arg(&f.base)
            .arg("package")
            .status()
            .unwrap()
            .success()
    );
    f.script(&format!(
        r#"test "$#" = 7 && test "$7" = fixture@1.2.3 || exit 64
exec {} {} --offline --package={} "$1" "$2" "$3" "$4" "$5" "$6" fixture"#,
        quote(&node),
        quote(&npx),
        quote(&tarball),
    ));

    let request = draft(&plan);
    let probes = Probes::default();
    let locate = |name: &str| f.locate(name);
    let probe = probes
        .observe(
            serde_json::from_value(request.clone()).unwrap(),
            plan,
            &f.cache,
            &locate,
            f.deadline(),
        )
        .await
        .unwrap();
    assert_eq!(probe["tools"], json!([{"name":"read","hint":null}]));
    let starts = leaf.join("starts");
    assert_eq!(fs::read_to_string(&starts).unwrap(), "started\n");
    let revision = crate::machine::project_config_save::token(Some(&fs::read(&f.registry).unwrap()));
    let mut params = install(request, &probe["probeId"], &revision);
    params["allowedTools"] = json!(["read"]);
    probes
        .commit(
            &f.config,
            serde_json::from_value(params).unwrap(),
            &f.cache,
            &locate,
            f.deadline(),
        )
        .unwrap();

    let env = RouteEnvironment {
        home: f.base.clone(),
        config: f.base.join("settings"),
        state: f.base.join("state"),
        routing_override: None,
    };
    let project = f.base.join("project");
    fs::create_dir(&project).unwrap();
    fs::write(project.join(".npmrc"), "script-shell=/missing-cwd-shell\n").unwrap();
    fs::write(f.base.join(".npmrc"), "script-shell=/missing-user-shell\n").unwrap();
    let channel = Channel {
        task: "fixture".into(),
        attempt: "npm-attachment".into(),
        owner_epoch: 1,
        principal: "worker".into(),
        role: "worker".into(),
        profile: Some("worker-general".into()),
        stage: Some("execution".into()),
    };
    let mut attached = vec![];
    let mut withheld = vec![];
    Registry::load(&env)
        .unwrap()
        .attach(
            &channel,
            EngineKind::Claude,
            &project,
            &[],
            &f.base,
            &f.launcher,
            || {
                Credentials::new(
                    "ch_000000000001".into(),
                    project.clone(),
                    "fixture-secret-for-broker".into(),
                )
            },
            |_: &Registry| Arc::new(ObserveOnlyCore(channel.clone())) as Arc<dyn ExternalCore>,
            &mut attached,
            &mut withheld,
        )
        .await
        .unwrap();
    assert!(withheld.is_empty());
    assert_eq!(attached.len(), 1);
    let started = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if fs::read_to_string(&starts).unwrap() == "started\nstarted\n" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    let entry = attached.pop().unwrap();
    let detail = entry.stderr_line();
    entry.shutdown().await.unwrap();
    assert!(started.is_ok(), "saved npm launch did not start: {detail:?}");
}

/// The Official MCP Registry Filesystem 2.4.1 card: one required, repeated,
/// positional `filepath` (synthetic copy; no network).
fn filesystem_241() -> Plan {
    Plan::from_package(&json!({
        "registryType":"npm","identifier":"@modelcontextprotocol/server-filesystem","version":"2.4.1",
        "transport":{"type":"stdio"},
        "packageArguments":[{
            "description":"A directory the server may read and write. Repeat for each directory to allow.",
            "isRequired":true,"format":"filepath","type":"positional","isRepeated":true,
            "valueHint":"allowed_directory"
        }]
    }))
    .unwrap()
}

fn filesystem_draft(plan: &Plan, fixture: &Path) -> Value {
    json!({
        "id":{"name":"io.github.modelcontextprotocol/server-filesystem","version":"2.4.1"},
        "packageIndex":0,"package":plan.identity(),"planRevision":plan.preview()["planRevision"],
        "serverName":"files","isolation":"contained","noneConfirmed":false,
        "environment":{},"arguments":{"0":fixture}
    })
}

#[tokio::test]
async fn marketplace_cold_npm_launch_uses_only_a_data_cache() {
    let f = Fixture::new();
    let fixture = f.base.join("fixture");
    fs::create_dir(&fixture).unwrap();
    let fixture = fixture.canonicalize().unwrap();
    let plan = filesystem_241();
    let leaf = plan.cache_path(&f.cache).unwrap();
    assert!(!leaf.exists());
    f.peer(r#"[{"name":"list_directory","inputSchema":{"type":"object"}}]"#);
    let peer = fs::read_to_string(&f.launcher).unwrap();
    let peer = peer.strip_prefix("#!/bin/sh\n").unwrap();
    f.script(&format!(
        r#"set -eu
[ "$#" -eq 8 ]
[ "$1" = --yes ]
[ "$2" = --prefix=/proc/self ]
[ "$3" = --userconfig=/dev/null ]
[ "$4" = --globalconfig=/proc/self/root/dev/null ]
[ "$5" = --registry=https://registry.npmjs.org ]
[ "$6" = -- ]
[ "$7" = @modelcontextprotocol/server-filesystem@2.4.1 ]
[ "$8" = '{}' ]
[ "$npm_config_cache" = '{}' ]
[ -d "$npm_config_cache" ]
[ -z "$(ls -A -- "$npm_config_cache")" ]
printf 'package-data\n' > "$npm_config_cache/cold-start"
{peer}"#,
        fixture.display(),
        leaf.display()
    ));
    let request = filesystem_draft(&plan, &fixture);
    let observed = Probes::default()
        .observe(
            serde_json::from_value(request).unwrap(),
            plan,
            &f.cache,
            &|name| f.locate(name),
            f.deadline(),
        )
        .await
        .unwrap();
    assert_eq!(observed["tools"], json!([{"name":"list_directory","hint":null}]));
    assert_eq!(fs::read_to_string(leaf.join("cold-start")).unwrap(), "package-data\n");
}

// Live npm registry qualification, never part of the offline suite. The
// engine-facing transport below is a local fixture client, not a model.
#[tokio::test]
#[ignore = "requires an installed npx and public npm registry access; no model"]
async fn marketplace_real_npx_cold_filesystem_probe_save_attach_and_read() {
    let f = Fixture::new();
    let npx = PathBuf::from(std::env::var_os("CORTEX_TEST_NPX").expect("set CORTEX_TEST_NPX"));
    let node = npx.with_file_name("node");
    assert!(npx.is_absolute() && npx.is_file() && node.is_file());
    let fixture = f.base.join("fixture");
    fs::create_dir(&fixture).unwrap();
    let fixture = fixture.canonicalize().unwrap();
    fs::write(fixture.join("sample.txt"), "disposable sample\n").unwrap();

    let plan = filesystem_241();
    let leaf = plan.cache_path(&f.cache).unwrap();
    assert!(!leaf.exists(), "the probe must receive a genuinely cold cache");
    let request = filesystem_draft(&plan, &fixture);
    let expected = plan.resolve(
        "contained",
        false,
        &BTreeMap::new(),
        &BTreeMap::from([(0, fixture.to_str().unwrap().into())]),
        &f.cache,
    ).unwrap();
    let locate = |name: &str| match name {
        "npx" => Some(npx.clone()),
        "node" => Some(node.clone()),
        _ => None,
    };
    let before = fs::read(&f.registry).unwrap();
    let probes = Probes::default();
    let observed = probes
        .observe(
            serde_json::from_value(request.clone()).unwrap(),
            plan,
            &f.cache,
            &locate,
            Instant::now() + Duration::from_secs(100),
        )
        .await
        .unwrap();
    assert!(leaf.join("_npx").is_dir());
    assert!(observed["tools"].as_array().unwrap().iter().any(|t| t["name"] == "list_directory"));
    assert_eq!(fs::read(&f.registry).unwrap(), before);
    let revision = crate::machine::project_config_save::token(Some(&before));
    let mut params = install(request, &observed["probeId"], &revision);
    params["allowedTools"] = json!(["list_directory"]);
    params["readOnlyTools"] = json!(["list_directory"]);
    let saved = probes
        .commit(
            &f.config,
            serde_json::from_value(params).unwrap(),
            &f.cache,
            &locate,
            f.deadline(),
        )
        .unwrap();
    assert_eq!(saved["changed"], true);
    let stored: Value = serde_json::from_slice(&fs::read(&f.registry).unwrap()).unwrap();
    let server = &stored["servers"]["files"];
    assert_eq!(server["command"], json!(npx));
    assert_eq!(server["args"], expected["args"]);
    assert_eq!(server["containment"], "contained");
    assert_eq!(server["env"], json!({"npm_config_cache":leaf}));
    assert_eq!(server["write_paths"], json!([leaf]));
    assert_eq!(server["read_paths"], json!([leaf, fixture]));
    assert_eq!(server["allowed_tools"], json!(["list_directory"]));
    assert_eq!(server["read_only_tools"], json!(["list_directory"]));

    let project = f.base.join("project");
    fs::create_dir(&project).unwrap();
    let env = RouteEnvironment {
        home: f.base.clone(),
        config: f.base.join("settings"),
        state: f.base.join("state"),
        routing_override: None,
    };
    let channel = Channel {
        task: "fixture".into(),
        attempt: "cold-npm-attachment".into(),
        owner_epoch: 1,
        principal: "worker".into(),
        role: "worker".into(),
        profile: Some("worker-general".into()),
        stage: Some("execution".into()),
    };
    // The test client connects to the broker directly; the relay command is
    // validated by the broker but never executed.
    let unused_relay = Path::new("/bin/false");
    let core = Arc::new(FixtureReadCore(channel.clone(), Default::default()));
    let mut attached = vec![];
    let mut withheld = vec![];
    Registry::load(&env)
        .unwrap()
        .attach(
            &channel,
            EngineKind::Claude,
            &project,
            &[],
            &f.base,
            unused_relay,
            || {
                Credentials::new(
                    "ch_000000000001".into(),
                    project.clone(),
                    "fixture-secret-for-broker".into(),
                )
            },
            |_: &Registry| core.clone(),
            &mut attached,
            &mut withheld,
        )
        .await
        .unwrap();
    assert!(withheld.is_empty(), "{:?}", withheld.iter().map(|w| w.reason).collect::<Vec<_>>());
    assert_eq!(attached.len(), 1);
    let entry = attached.pop().unwrap();
    assert_eq!(entry.offered(), Some(json!({"server":"files","tools":1})));
    entry.bind(std::process::id()).unwrap();
    let endpoint = serde_json::to_value(entry.entry()).unwrap()["args"][0]
        .as_str().map(PathBuf::from).unwrap();
    let token = fs::read_to_string(endpoint.parent().unwrap().join("relay.token")).unwrap();
    let observed = tokio::time::timeout(Duration::from_secs(30), async {
        let mut relay = BufReader::new(UnixStream::connect(endpoint).await.unwrap());
        relay.write_all(format!("{token}\n").as_bytes()).await.unwrap();
        for (method, id, params) in [
            ("initialize", Some(1), json!({"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}})),
            ("notifications/initialized", None, json!({})),
            ("tools/list", Some(2), json!({})),
            ("tools/call", Some(3), json!({"name":"list_directory","arguments":{"path":fixture}})),
        ] {
            let mut request = json!({"jsonrpc":"2.0","method":method,"params":params});
            if let Some(id) = id {
                request["id"] = json!(id);
            }
            relay.write_all(format!("{request}\n").as_bytes()).await.unwrap();
            let Some(id) = id else { continue };
            let mut line = String::new();
            assert_ne!(relay.read_line(&mut line).await.unwrap(), 0);
            let reply: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(reply["id"], id);
            let result = &reply["result"];
            assert!(result.is_object(), "{method}: {reply}");
            match method {
                "initialize" => assert_eq!(result["serverInfo"]["version"], "2.4.1"),
                "tools/list" => {
                    let names: Vec<_> = result["tools"].as_array().unwrap().iter().map(|t| &t["name"]).collect();
                    assert_eq!(names, [&json!("list_directory")]);
                }
                "tools/call" => {
                    assert_ne!(result["isError"], true);
                    assert_eq!(result["content"], json!([{"type":"text","text":"[FILE] sample.txt"}]));
                }
                _ => unreachable!(),
            }
        }
    }).await;
    entry.shutdown().await.unwrap();
    observed.unwrap();
    assert_eq!(core.1.load(std::sync::atomic::Ordering::SeqCst), 2);
}

struct FixtureReadCore(Channel, std::sync::atomic::AtomicU8);
impl ExternalCore for FixtureReadCore {
    fn authorize<'a>(&'a self, _: &'a Credentials, server: &'a str) -> FutureResult<'a, Channel> {
        Box::pin(async move {
            assert_eq!(server, "files");
            Ok(self.0.clone())
        })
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

    fn reserve_tool<'a>(
        &'a self,
        _: &'a Credentials,
        _: &'a Channel,
        server: &'a str,
        id: Value,
        _: CallDigests,
        tool: &'a str,
        read_only: bool,
    ) -> FutureResult<'a, Reservation> {
        Box::pin(async move {
            assert_eq!(server, "files");
            assert_eq!(id, 3);
            assert_eq!(tool, "list_directory");
            assert!(read_only);
            assert_eq!(self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst), 0);
            Ok(Reservation::Dispatch)
        })
    }

    fn complete<'a>(
        &'a self,
        _: &'a Credentials,
        _: &'a str,
        id: Value,
        _: Value,
    ) -> FutureResult<'a, ()> {
        Box::pin(async move {
            assert_eq!(id, 3);
            assert_eq!(self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst), 1);
            Ok(())
        })
    }
}

#[tokio::test]
async fn marketplace_repeated_directory_is_one_verified_read_only_grant() {
    let f = Fixture::new();
    let fixture = f.base.join("fixture");
    fs::create_dir(&fixture).unwrap();
    fs::write(fixture.join("sample.txt"), "synthetic sample\n").unwrap();
    let fixture = fixture.canonicalize().unwrap();
    let root = fixture.to_str().unwrap().to_owned();
    // The stand-in launcher gets the directory as its one last argument, can read
    // it and cannot write it, then lists one tool.
    f.script(&format!(
        r#"for a; do last=$a; done
[ "$last" = '{root}' ] || exit 1
read -r sample < "$last/sample.txt" || exit 1
if (: > "$last/written") 2>/dev/null; then exit 1; fi
read -r line || exit 1
printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":"2024-11-05"}}}}'
read -r line || exit 1
read -r line || exit 1
printf '%s\n' '{{"jsonrpc":"2.0","id":2,"result":{{"tools":[{{"name":"list_directory","inputSchema":{{"type":"object"}},"annotations":{{"readOnlyHint":true}}}},{{"name":"write_file","inputSchema":{{"type":"object"}}}}]}}}}'
read -r line
"#
    ));
    let preview = filesystem_241().preview();
    assert_eq!(preview["arguments"][0]["repeated"], true);
    assert_eq!(preview["isolationChoices"], json!(["contained"]));
    assert_eq!(preview["missingInputs"]["arguments"], json!([0]));
    let draft = |isolation: &str, dir: &str| {
        let plan = filesystem_241();
        json!({
            "id":{"name":"io.github.modelcontextprotocol/server-filesystem","version":"2.4.1"},
            "packageIndex":0,"package":plan.identity(),"planRevision":plan.preview()["planRevision"],
            "serverName":"files","isolation":isolation,"noneConfirmed":isolation == "none",
            "environment":{},"arguments":{"0":dir}
        })
    };
    let probes = Probes::default();
    let locate = |name: &str| f.locate(name);
    let observe = |request: Value| {
        probes.observe(
            serde_json::from_value(request).unwrap(),
            filesystem_241(),
            &f.cache,
            &locate,
            f.deadline(),
        )
    };
    let before = fs::read(&f.registry).unwrap();
    // Without the sandbox the directory would be writable: refused before any start.
    assert_eq!(
        observe(draft("none", &root)).await.unwrap_err().code,
        "mcp_marketplace_unsupported_containment"
    );
    let link = f.base.join("link");
    std::os::unix::fs::symlink(&fixture, &link).unwrap();
    let private = f.base.join("private");
    fs::create_dir_all(private.join(".git")).unwrap();
    for refused in [
        format!("{root}/"),
        link.to_str().unwrap().to_owned(),
        f.base.join("missing").to_str().unwrap().to_owned(),
        fixture.join("sample.txt").to_str().unwrap().to_owned(),
        private.to_str().unwrap().to_owned(),
        "/".into(),
    ] {
        assert_eq!(
            observe(draft("contained", &refused)).await.unwrap_err().code,
            "mcp_marketplace_invalid_draft",
            "{refused}"
        );
    }
    assert!(probes.0.lock().unwrap().is_empty());
    assert!(!f.cache.exists(), "refused drafts prepare no cache");

    // An earlier probe may already have populated the writable leaf.
    let writable = filesystem_241().cache_path(&f.cache).unwrap();
    let child = writable.join("nested");
    crate::local::private_tree(&child).unwrap();
    for dir in [writable.as_path(), writable.parent().unwrap(), child.as_path()] {
        let refused = observe(draft("contained", dir.to_str().unwrap()))
            .await
            .unwrap_err();
        assert_eq!(refused.code, "mcp_marketplace_invalid_draft");
        assert_eq!(
            refused.message,
            "The read-only directory must not overlap the writable package cache."
        );
    }
    assert!(probes.0.lock().unwrap().is_empty());

    let request = draft("contained", &root);
    let observed = observe(request.clone()).await.unwrap();
    assert_eq!(
        observed["tools"],
        json!([{"name":"list_directory","hint":"read"},{"name":"write_file","hint":null}])
    );
    assert!(!fixture.join("written").exists());
    assert_eq!(fs::read(&f.registry).unwrap(), before, "a probe writes no registry");
    let revision = crate::machine::project_config_save::token(Some(&before));
    let mut params = install(request, &observed["probeId"], &revision);
    params["allowedTools"] = json!(["list_directory"]);
    params["readOnlyTools"] = json!(["list_directory"]);
    // Re-resolving the same probed draft with a cache under its chosen root
    // must refuse without consuming the proof or writing the registry.
    let overlapping_cache = fixture.join("cache");
    let refused = probes
        .commit(
            &f.config,
            serde_json::from_value(params.clone()).unwrap(),
            &overlapping_cache,
            &locate,
            f.deadline(),
        )
        .unwrap_err();
    assert_eq!(refused.code, "mcp_marketplace_invalid_draft");
    assert!(!overlapping_cache.exists());
    assert_eq!(fs::read(&f.registry).unwrap(), before);
    let saved = probes
        .commit(
            &f.config,
            serde_json::from_value(params).unwrap(),
            &f.cache,
            &|name| f.locate(name),
            f.deadline(),
        )
        .unwrap();
    assert_eq!(saved["name"], "files");
    let data: Value = serde_json::from_slice(&fs::read(&f.registry).unwrap()).unwrap();
    let installed = &data["servers"]["files"];
    let cache = filesystem_241().cache_path(&f.cache).unwrap();
    assert_eq!(installed["containment"], "contained");
    assert_eq!(installed["args"].as_array().unwrap().last().unwrap(), &json!(root));
    assert_eq!(
        installed["args"].as_array().unwrap().iter().filter(|a| a.as_str() == Some(root.as_str())).count(),
        1,
        "one literal argv element"
    );
    assert_eq!(installed["read_paths"], json!([cache, root]));
    assert_eq!(installed["write_paths"], json!([cache]));
    assert_eq!(installed["allowed_tools"], json!(["list_directory"]));
    assert_eq!(installed["read_only_tools"], json!(["list_directory"]));

    // Attachment launches the saved entry with the directory; once the directory
    // is gone the server is not offered at all.
    let env = RouteEnvironment {
        home: f.base.clone(),
        config: f.base.join("settings"),
        state: f.base.join("state"),
        routing_override: None,
    };
    let project = f.base.join("project");
    fs::create_dir(&project).unwrap();
    let channel = Channel {
        task: "fixture".into(),
        attempt: "probe".into(),
        owner_epoch: 1,
        principal: "worker".into(),
        role: "worker".into(),
        profile: Some("worker-general".into()),
        stage: Some("execution".into()),
    };
    for present in [true, false] {
        if !present {
            fs::remove_dir_all(&fixture).unwrap();
        }
        let mut attached = vec![];
        let mut withheld = vec![];
        Registry::load(&env)
            .unwrap()
            .attach(
                &channel,
                EngineKind::Claude,
                &project,
                &[],
                &f.base,
                &f.launcher,
                || {
                    Credentials::new(
                        "ch_000000000001".into(),
                        project.clone(),
                        "fixture-secret-for-broker".into(),
                    )
                },
                |_: &Registry| Arc::new(ObserveOnlyCore(channel.clone())) as Arc<dyn ExternalCore>,
                &mut attached,
                &mut withheld,
            )
            .await
            .unwrap();
        assert!(withheld.is_empty(), "{:?}", withheld.iter().map(|w| w.reason).collect::<Vec<_>>());
        assert_eq!(attached.len(), usize::from(present));
        for a in attached {
            a.shutdown().await.unwrap();
        }
    }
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
async fn marketplace_npm_consent_plan_and_executable_checked_before_spawn() {
    let f = Fixture::new();
    let probes = Probes::default();
    let mut request = draft(&npm());
    request["isolation"] = json!("none");
    assert_eq!(
        probes
            .observe(
                serde_json::from_value(request.clone()).unwrap(),
                npm(),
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
                npm(),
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
                npm(),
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
}

fn stale_docker_draft(kind: &str) -> Value {
    json!({
        "id":{"name":"io.example/terraform","version":"1.4.1"},
        "packageIndex":0,
        "package":{"registryType":kind,"identifier":"docker.io/example/terraform:1.4.1","version":null},
        "planRevision":"a".repeat(64),
        "serverName":"terraform",
        "isolation":"none",
        "noneConfirmed":true,
        "environment":{"SERVICE_TOKEN":"fixture-only-value"}
    })
}

#[tokio::test]
async fn marketplace_machine_routes_refuse_docker_probe_and_install() {
    let f = Fixture::new();
    let mut existing: Value = serde_json::from_slice(&fs::read(&f.registry).unwrap()).unwrap();
    existing["servers"]["manual-docker"] =
        json!({"enabled":false,"command":"/usr/bin/docker","allowed_tools":["read"]});
    f.write_registry(&existing);
    let before = fs::read(&f.registry).unwrap();
    let service = crate::Service::bind(f.config.clone()).await.unwrap();
    for kind in ["oci", "docker"] {
        let draft = stale_docker_draft(kind);
        for (op, params) in [
            (workspace_protocol::mcp_marketplace::PROBE, json!({"draft":draft})),
            (
                "config.mcp.marketplace.install",
                install(draft, &json!("b".repeat(64)), "absent"),
            ),
        ] {
            let reply = service
                .machine(serde_json::from_value(json!({"op":op,"params":params})).unwrap())
                .await
                .unwrap();
            assert_eq!(reply["ok"], false);
            assert_eq!(reply["code"], "mcp_marketplace_plan_changed");
            assert!(!reply.to_string().contains("fixture-only-value"));
            assert!(!reply.to_string().contains("docker.io"));
        }
    }
    assert_eq!(fs::read(&f.registry).unwrap(), before);
    service.stop().await.unwrap();
}

#[test]
fn marketplace_docker_draft_is_refused_even_with_a_current_cached_proof() {
    let f = Fixture::new();
    let before = fs::read(&f.registry).unwrap();
    let probes = Probes::default();
    let draft = stale_docker_draft("oci");
    let request = install(draft, &json!("b".repeat(64)), "absent");
    let request: InstallRequest = serde_json::from_value(request).unwrap();
    let id = request.probe_id.clone();
    // Model a matching receipt; the current Plan type cannot hold a Docker
    // launcher. Cache membership and an exact draft digest aren't authority.
    probes.0.lock().unwrap().insert(
        id.clone(),
        Arc::new(Proof {
            created: Instant::now(),
            draft_digest: request.draft.digest(),
            resolved_digest: String::new(),
            plan: npm(),
            tools: BTreeSet::from(["read".into(), "write".into()]),
        }),
    );
    let error = probes
        .commit(
            &f.config,
            request,
            &f.cache,
            &|_| panic!("Docker draft reached executable lookup"),
            f.deadline(),
        )
        .unwrap_err();
    assert_eq!(error.code, "mcp_marketplace_plan_changed");
    assert!(probes.0.lock().unwrap().contains_key(&id));
    assert!(!f.cache.exists());
    assert_eq!(fs::read(&f.registry).unwrap(), before);
}

#[tokio::test]
async fn marketplace_time_uvx_can_probe_and_install_with_explicit_grants() {
    let f = Fixture::new();
    f.peer(r#"[{"name":"read","inputSchema":{"type":"object"}},{"name":"write","inputSchema":{"type":"object"}}]"#);
    let plan = Plan::from_package(&json!({
        "registryType":"pypi","identifier":"mcp-server-time","version":"2026.11.27",
        "transport":{"type":"stdio"},"runtimeHint":"uvx"
    }))
    .unwrap();
    let cache = plan.cache_path(&f.cache).unwrap();
    let mut draft = draft(&plan);
    draft["environment"] = json!({});
    let locate = |name: &str| {
        assert!(matches!(name, "uvx" | "python3"));
        f.locate(name)
    };
    let probes = Probes::default();
    let observed = probes
        .observe(
            serde_json::from_value(draft.clone()).unwrap(),
            plan,
            &f.cache,
            &locate,
            f.deadline(),
        )
        .await
        .unwrap();
    assert_eq!(observed["tools"].as_array().unwrap().len(), 2);
    let revision = crate::machine::project_config_save::token(Some(&fs::read(&f.registry).unwrap()));
    let request = install(draft, &observed["probeId"], &revision);
    let installed = probes
        .commit(
            &f.config,
            serde_json::from_value(request).unwrap(),
            &f.cache,
            &locate,
            f.deadline(),
        )
        .unwrap();
    assert_eq!(installed["name"], "fixture");
    let saved: Value = serde_json::from_slice(&fs::read(&f.registry).unwrap()).unwrap();
    let entry = &saved["servers"]["fixture"];
    assert_eq!(entry["env"]["UV_CACHE_DIR"], json!(cache));
    assert_eq!(entry["env"]["UV_LINK_MODE"], "copy");
    assert_eq!(entry["allowed_tools"], json!(["read", "write"]));
    assert_eq!(entry["read_only_tools"], json!(["read"]));
    assert_eq!(saved["servers"]["retained"]["custom"], "retained");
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
