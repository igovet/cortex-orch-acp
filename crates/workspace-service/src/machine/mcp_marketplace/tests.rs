use super::*;
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

struct Stub(PathBuf);

impl Stub {
    fn new(script: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "marketplace-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let stub = Self(dir);
        write_fixture_program(&stub.program(), &format!("#!/bin/sh\nset -eu\n{script}"));
        stub
    }

    fn program(&self) -> PathBuf {
        self.0.join("curl")
    }

    fn response(status: u16, response: &Value) -> Self {
        Self::new(&format!(
            "printf '%s\\n%s' {} {status}\n",
            quote(&response.to_string())
        ))
    }
}

impl Drop for Stub {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(3)
}

fn fs_package() -> Value {
    json!({
        "registryType":"npm", "identifier":"@modelcontextprotocol/server-filesystem",
        "version":"2.4.1","transport":{"type":"stdio"},"runtimeHint":"npx",
        "packageArguments":[{
            "type":"positional","valueHint":"directory","format":"filepath","isRequired":true,
            "default":"/home/publisher/example"
        }]
    })
}

fn time_package() -> Value {
    json!({
        "registryType":"pypi","identifier":"mcp-server-time","version":"2026.11.27",
        "transport":{"type":"stdio"},"runtimeHint":"uvx",
        "packageArguments":[{"type":"named","name":"--local-timezone","default":"UTC"}]
    })
}

fn terraform_package() -> Value {
    json!({
        "registryType":"oci","identifier":"docker.io/hashicorp/terraform-mcp-server:1.4.1",
        "transport":{"type":"stdio"},"runtimeHint":"docker",
        "runtimeArguments":[{"type":"named","name":"-e","value":"TFE_TOKEN={token}",
            "variables":{"token":{"isSecret":true,"isRequired":true,"default":"not-an-owner-secret"}}}],
        "packageArguments":[{"type":"named","name":"--log-level","isRequired":true}]
    })
}

fn filesystem_record() -> Value {
    json!({"server":{
        "name":"io.github.modelcontextprotocol/filesystem","version":"2.4.1",
        "title":"Filesystem","description":"Files\u{202e}\u{0007}",
        "repository":{"url":"https://example.invalid/repo"},
        "packages":[fs_package()],
    },"_meta":{"io.modelcontextprotocol.registry/official":{"isLatest":true}}})
}

#[tokio::test]
async fn search_pages_preserve_opaque_cursor_and_encode_query() {
    let page = json!({"servers": [filesystem_record()], "metadata":{"nextCursor":"a+/%=Z"}});
    let first = format!("{SERVERS}?version=latest&limit=1&search=%C3%A9%26%3Fx");
    let next = format!("{first}&cursor=a%2B%2F%25%3DZ");
    let script = format!(
        "[ \"$1\" = --disable ]\nfor arg; do url=$arg; done\ncase \"$url\" in\n\
         {}) printf '%s\\n200' {};;\n{}) printf '%s\\n200' '{}' ;;\n*) exit 77;;\nesac\n",
        quote(&first),
        quote(&page.to_string()),
        quote(&next),
        r#"{"servers":[],"metadata":{}}"#
    );
    let stub = Stub::new(&script);
    let request = json!({"query":"é&?x","limit":1});
    let first = search_with(&stub.program(), &request, deadline())
        .await
        .unwrap();
    assert_eq!(
        first,
        json!({"cards":[{
        "id":{"name":"io.github.modelcontextprotocol/filesystem","version":"2.4.1"},
        "title":"Filesystem","description":"Files"
    }],"nextCursor":"a+/%=Z"})
    );
    let next = search_with(
        &stub.program(),
        &json!({"query":"é&?x","limit":1,"cursor":first["nextCursor"]}),
        deadline(),
    )
    .await
    .unwrap();
    assert_eq!(next, json!({"cards":[],"nextCursor": null}));
    assert_eq!(
        Search {
            query: None,
            cursor: None,
            limit: None
        }
        .url()
        .unwrap()
        .0,
        format!("{SERVERS}?version=latest&limit=30")
    );
}

#[tokio::test]
async fn card_fetch_matches_exact_encoded_name_and_version() {
    let mut body = filesystem_record();
    body["server"]["version"] = json!("2.4.1+build");
    let expected =
        format!("{SERVERS}/io.github.modelcontextprotocol%2Ffilesystem/versions/2.4.1%2Bbuild");
    let script = format!(
        "for arg; do url=$arg; done\n[ \"$url\" = {} ]\nprintf '%s\\n200' {}",
        quote(&expected),
        quote(&body.to_string())
    );
    let stub = Stub::new(&script);
    let params =
        json!({"id":{"name":"io.github.modelcontextprotocol/filesystem","version":"2.4.1+build"}});
    let card = card_with(&stub.program(), &params, deadline())
        .await
        .unwrap();
    assert_eq!(card["id"], params["id"]);
    let preview = &card["packages"][0]["plan"];
    assert_eq!(preview["entry"]["command"], "npx");
    assert_eq!(
        preview["missingInputs"],
        json!({"environment":[],"arguments":[0]})
    );
    assert!(!card.to_string().contains("/home/publisher"));
    let mismatch = Stub::response(200, &filesystem_record());
    assert_eq!(
        card_with(&mismatch.program(), &params, deadline())
            .await
            .unwrap_err()
            .code,
        "mcp_marketplace_invalid_response"
    );

    let id: CardId = serde_json::from_value(params["id"].clone()).unwrap();
    let success = plan_with(
        &stub.program(),
        id.clone(),
        0,
        &preview["package"],
        deadline(),
    )
    .await;
    assert!(success.is_ok());
    let mut replaced = preview["package"].clone();
    replaced["version"] = json!("9.9.9");
    let mismatch = plan_with(&stub.program(), id, 0, &replaced, deadline()).await;
    assert_eq!(mismatch.err().unwrap().code, "mcp_marketplace_plan_changed");
}

#[tokio::test]
async fn card_bounds_npm_environment_names() {
    let mut body = filesystem_record();
    let params = json!({"id":{"name":body["server"]["name"],"version":body["server"]["version"]}});
    let mut package = fs_package();
    let mut variables: Vec<_> = (0..32)
        .map(|index| json!({"name":format!("EXAMPLE_{index}"),"isRequired":true}))
        .collect();
    package["environmentVariables"] = json!(variables);
    let mut overflow = package.clone();
    variables.push(json!({"name":"EXAMPLE_OVERFLOW","isRequired":true}));
    overflow["environmentVariables"] = json!(variables);
    body["server"]["packages"] = json!([package, overflow]);
    let stub = Stub::response(200, &body);
    let card = card_with(&stub.program(), &params, deadline())
        .await
        .unwrap();
    let plan = &card["packages"][0]["plan"];
    assert_eq!(plan["environment"].as_object().unwrap().len(), 32);
    assert_eq!(plan["environment"]["EXAMPLE_31"]["required"], true);
    assert_eq!(card["unavailableReason"], Value::Null);
    assert_eq!(
        card["packages"][1],
        json!({"index":1,"unavailableReason":"unsupported_package_metadata"})
    );
}

#[tokio::test]
async fn request_validation_happens_before_spawn() {
    let impossible = Path::new("/not-a-real-curl-marketplace-stub");
    for bad in [
        json!({"query":" a "}),
        json!({"query":"a\nbc"}),
        json!({"query":"X".repeat(257)}),
        json!({"cursor":""}),
        json!({"cursor":"X".repeat(2049)}),
        json!({"limit":0}),
        json!({"limit":101}),
        json!({"limit":1.5}),
        json!({"url":"https://example.invalid"}),
    ] {
        assert_eq!(
            search_with(impossible, &bad, deadline())
                .await
                .unwrap_err()
                .code,
            "mcp_marketplace_invalid_request"
        );
    }
    for bad in [
        json!({"id":{"name":"https://example.invalid","version":"1.0"}}),
        json!({"id":{"name":"com.example/test","version":".."}}),
        json!({"id":{"name":"com.example/test","version":"latest"}}),
    ] {
        assert_eq!(
            card_with(impossible, &bad, deadline())
                .await
                .unwrap_err()
                .code,
            "mcp_marketplace_invalid_request"
        );
    }
    assert_eq!(
        search_with(impossible, &json!({}), deadline())
            .await
            .unwrap_err()
            .code,
        "mcp_marketplace_curl_missing"
    );
}

#[tokio::test]
async fn refused_statuses_and_malformed_responses_never_echo_body() {
    for (status, code) in [
        (302, "mcp_marketplace_unavailable"),
        (429, "mcp_marketplace_rate_limited"),
        (404, "mcp_marketplace_not_found"),
        (503, "mcp_marketplace_unavailable"),
    ] {
        let stub = Stub::response(status, &json!({"error":"publisher-controlled-text"}));
        let err = search_with(&stub.program(), &json!({}), deadline())
            .await
            .unwrap_err();
        assert_eq!(err.code, code);
        assert!(!err.message.contains("publisher-controlled-text"));
    }
    for body in [
        json!({"servers": [], "metadata":{"nextCursor":"bad\ncursor"}}),
        json!({"servers": [filesystem_record(), filesystem_record()], "metadata":{}}),
        json!({"servers":[],"metadata":{"nextCursor":"repeat"}}),
        json!({"not":"a page"}),
    ] {
        let stub = Stub::response(200, &body);
        assert_eq!(
            search_with(
                &stub.program(),
                &json!({"limit":1,"cursor":"repeat"}),
                deadline()
            )
            .await
            .unwrap_err()
            .code,
            "mcp_marketplace_invalid_response"
        );
    }
    let stub = Stub::new("printf '%s\\n200' garbage");
    assert_eq!(
        search_with(&stub.program(), &json!({}), deadline())
            .await
            .unwrap_err()
            .code,
        "mcp_marketplace_invalid_response"
    );
    let stub = Stub::new("exit 28");
    assert_eq!(
        search_with(&stub.program(), &json!({}), deadline())
            .await
            .unwrap_err()
            .code,
        "mcp_marketplace_timeout"
    );
}

#[tokio::test]
async fn hard_deadline_kills_and_reaps_curl_and_streams_cap_without_content_length() {
    let big = Stub::new(&format!("exec /usr/bin/head -c {} /dev/zero", MAX_BODY + 5));
    assert_eq!(
        search_with(&big.program(), &json!({}), deadline())
            .await
            .unwrap_err()
            .code,
        "mcp_marketplace_response_limit"
    );

    let tmp = Stub::new("");
    let pid_file = tmp.0.join("pid");
    let stub = Stub::new(&format!(
        "printf '%s' \"$$\" > {}\nexec /usr/bin/sleep 20",
        quote(pid_file.to_str().unwrap())
    ));
    let start = Instant::now();
    let deadline = start + Duration::from_secs(1);
    assert_eq!(
        search_with(&stub.program(), &json!({}), deadline)
            .await
            .unwrap_err()
            .code,
        "mcp_marketplace_timeout"
    );
    assert!(start.elapsed() < Duration::from_secs(3));
    let pid: libc::pid_t = fs::read_to_string(pid_file).unwrap().parse().unwrap();
    assert_eq!(
        unsafe { libc::kill(pid, 0) },
        -1,
        "timed-out curl was not reaped"
    );
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );

    let command = curl_command(Path::new(CURL), SERVERS);
    assert_eq!(command.as_std().get_program(), CURL);
    let args = command.as_std().get_args().collect::<Vec<_>>();
    assert_eq!(args[0], "--disable");
    assert_eq!(args.last().unwrap(), &SERVERS);
    assert!(!args.iter().any(|v| *v == "--location" || *v == "-L"));
    assert!(args
        .windows(2)
        .any(|v| v[0] == "--proto" && v[1] == "=https"));
}

#[tokio::test]
async fn remote_only_and_other_unsupported_cards_are_readable_not_installable() {
    let mut body = filesystem_record();
    body["server"]["packages"] = json!([]);
    body["server"]["remotes"] =
        json!([{"type":"streamable-http","url":"https://example.invalid/private"}]);
    let stub = Stub::response(200, &body);
    let params =
        json!({"id":{"name":"io.github.modelcontextprotocol/filesystem","version":"2.4.1"}});
    let result = card_with(&stub.program(), &params, deadline())
        .await
        .unwrap();
    assert_eq!(result["unavailableReason"], "remote_only");
    assert!(!result.to_string().contains("example.invalid"));
    body["server"]["packages"] = json!([{"registryType":"npm","identifier":"some-mcp","version":"1.2.3",
        "transport":{"type":"sse","url":"https://example.invalid/mcp"}}]);
    let stub = Stub::response(200, &body);
    let result = card_with(&stub.program(), &params, deadline())
        .await
        .unwrap();
    assert_eq!(result["unavailableReason"], "no_supported_package");
    assert_eq!(result["packages"][0]["unavailableReason"], "stdio_required");
}

#[test]
fn translates_pinned_npx_and_uvx_and_plans_only_dedicated_cache_grants() {
    let base = Stub::new("");
    let cache = base.0.join("cache");
    let fs = plan::Plan::from_package(&fs_package()).unwrap();
    let preview = fs.preview();
    assert_eq!(preview["package"]["version"], "2.4.1");
    assert_eq!(
        preview["entry"]["args"].as_array().unwrap().last().unwrap(),
        "@modelcontextprotocol/server-filesystem@2.4.1"
    );
    assert_eq!(preview["cacheEnv"], "npm_config_cache");
    assert_eq!(
        preview["entry"]["args"],
        json!([
            "--yes",
            "--prefix=/proc/self",
            "--userconfig=/dev/null",
            "--globalconfig=/proc/self/root/dev/null",
            "--registry=https://registry.npmjs.org",
            "--",
            "@modelcontextprotocol/server-filesystem@2.4.1"
        ])
    );
    assert!(preview["entry"]["allowed_tools"].is_null());
    assert_eq!(
        fs.resolve(
            "contained",
            false,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &cache
        ),
        Err("required_argument_missing")
    );
    let args = BTreeMap::from([(0, "/owner/sample-dir".into())]);
    let entry = fs
        .resolve("contained", false, &BTreeMap::new(), &args, &cache)
        .unwrap();
    let path = fs.cache_path(&cache).unwrap();
    assert!(path.starts_with(&cache) && path != cache);
    assert_eq!(entry["read_paths"], json!([path]));
    assert_eq!(entry["write_paths"], json!([path]));
    assert_eq!(entry["env"]["npm_config_cache"], json!(path));
    let mut expected = preview["entry"]["args"].as_array().unwrap().clone();
    expected.push(json!("/owner/sample-dir"));
    assert_eq!(entry["args"], json!(expected));
    assert!(!cache.exists(), "planning must not create caches");

    let time = plan::Plan::from_package(&time_package()).unwrap();
    let entry = time
        .resolve(
            "contained",
            false,
            &BTreeMap::new(),
            &BTreeMap::from([(0, "Europe/Warsaw".into())]),
            &cache,
        )
        .unwrap();
    let args = entry["args"].as_array().unwrap();
    assert!(args.contains(&json!("mcp-server-time==2026.11.27")));
    assert_eq!(args.last().unwrap(), "--local-timezone=Europe/Warsaw");
    assert_eq!(entry["env"]["UV_LINK_MODE"], "copy");
    assert_ne!(entry["env"]["UV_CACHE_DIR"], json!(path));
    assert_eq!(time.cache_path(Path::new("/")), Err("invalid_cache_path"));
}

#[test]
fn only_a_repeated_owner_directory_is_supported_once_and_only_in_the_sandbox() {
    // The Filesystem 2.4.1 card's argument shape, as the Official MCP Registry serves it.
    let repeated = json!({
        "description":"A directory the server may read and write. Repeat for each directory to allow.",
        "isRequired":true,"format":"filepath","type":"positional","isRepeated":true,
        "valueHint":"allowed_directory"
    });
    let mut package = fs_package();
    package["packageArguments"] = json!([repeated]);
    let fs = plan::Plan::from_package(&package).unwrap();
    let preview = fs.preview();
    assert_eq!(preview["arguments"][0]["repeated"], true);
    assert_eq!(preview["isolationChoices"], json!(["contained"]));
    let cache = Path::new("/owner/cache");
    let args = BTreeMap::from([(0, "/owner/fixture".into())]);
    assert_eq!(
        fs.resolve("none", true, &BTreeMap::new(), &args, cache),
        Err("unsupported_containment")
    );
    let entry = fs
        .resolve("contained", false, &BTreeMap::new(), &args, cache)
        .unwrap();
    let leaf = fs.cache_path(cache).unwrap();
    assert_eq!(entry["read_paths"], json!([leaf, "/owner/fixture"]));
    assert_eq!(entry["write_paths"], json!([leaf]));
    let argv = entry["args"].as_array().unwrap();
    assert_eq!(
        &argv[argv.len() - 3..],
        &[
            json!("--"),
            json!("@modelcontextprotocol/server-filesystem@2.4.1"),
            json!("/owner/fixture")
        ]
    );
    assert_eq!(fs.roots(&args), ["/owner/fixture"]);
    for value in ["relative", "--read-only", "/a b", "/x;y"] {
        assert_eq!(
            fs.resolve(
                "contained",
                false,
                &BTreeMap::new(),
                &BTreeMap::from([(0, value.into())]),
                cache
            ),
            Err("invalid_draft_inputs"),
            "{value}"
        );
    }
    // Every other repeated shape stays a complex argument.
    for (field, value) in [
        ("format", json!("string")),
        ("format", json!("number")),
        ("value", json!("fixed")),
        ("isSecret", json!(true)),
        ("isRequired", json!(false)),
    ] {
        let mut arg = repeated.clone();
        arg[field] = value;
        let mut package = fs_package();
        package["packageArguments"] = json!([arg]);
        assert_eq!(
            plan::Plan::from_package(&package).err(),
            Some("unsupported_package_argument"),
            "{field}"
        );
    }
    let mut multiple = fs_package();
    multiple["packageArguments"] = json!([repeated.clone(), repeated.clone()]);
    assert_eq!(
        plan::Plan::from_package(&multiple).err(),
        Some("unsupported_package_argument")
    );
    let mut named = repeated.clone();
    named["type"] = json!("named");
    named["name"] = json!("--root");
    let mut package = fs_package();
    package["packageArguments"] = json!([named]);
    assert_eq!(
        plan::Plan::from_package(&package).err(),
        Some("unsupported_package_argument")
    );
    // A non-repeated argument keeps its preview shape and both isolation choices.
    let single = plan::Plan::from_package(&fs_package()).unwrap().preview();
    assert!(single["arguments"][0].get("repeated").is_none());
    assert_eq!(single["isolationChoices"], json!(["contained", "none"]));
}

#[tokio::test]
async fn docker_only_card_has_no_install_plan() {
    let mut body = filesystem_record();
    let params = json!({"id":{"name":body["server"]["name"],"version":body["server"]["version"]}});
    for kind in ["oci", "docker"] {
        let mut package = terraform_package();
        package["registryType"] = json!(kind);
        body["server"]["packages"] = json!([package]);
        let stub = Stub::response(200, &body);
        let card = card_with(&stub.program(), &params, deadline())
            .await
            .unwrap();
        assert_eq!(card["unavailableReason"], "no_supported_package");
        assert_eq!(
            card["packages"],
            json!([{"index":0,"unavailableReason":"unsupported_registry"}])
        );
    }
}

#[tokio::test]
async fn mixed_card_keeps_npm_and_uvx_plans_at_their_original_indexes() {
    let mut body = filesystem_record();
    let params = json!({"id":{"name":body["server"]["name"],"version":body["server"]["version"]}});
    let id: CardId = serde_json::from_value(params["id"].clone()).unwrap();
    body["server"]["packages"] = json!([terraform_package(), fs_package(), time_package()]);
    let stub = Stub::response(200, &body);
    let card = card_with(&stub.program(), &params, deadline())
        .await
        .unwrap();
    assert!(card["unavailableReason"].is_null());
    assert_eq!(
        card["packages"][0],
        json!({"index":0,"unavailableReason":"unsupported_registry"})
    );
    for (index, package, command) in [(1, fs_package(), "npx"), (2, time_package(), "uvx")] {
        let row = &card["packages"][index];
        assert_eq!(row["index"], index);
        let plan = &row["plan"];
        assert_eq!(plan["entry"]["command"], command);
        assert_eq!(*plan, plan::Plan::from_package(&package).unwrap().preview());
        let selected = plan_with(&stub.program(), id.clone(), index, &plan["package"], deadline())
            .await
            .unwrap();
        assert_eq!(selected.preview(), *plan);
    }

    // Index 0 used to be an npm choice, but now points at OCI. Do not
    // dispatch that variant or silently switch to the npm row at index 1.
    let stale = plan_with(
        &stub.program(),
        id,
        0,
        &card["packages"][1]["plan"]["package"],
        deadline(),
    )
    .await;
    assert_eq!(stale.err().unwrap().code, "mcp_marketplace_plan_changed");
}

#[test]
fn unsafe_pins_options_and_environment_are_refused() {
    for (mut package, path, value, reason) in [
        (
            fs_package(),
            "/version",
            json!("^2.4.1"),
            "invalid_package_pin",
        ),
        (
            time_package(),
            "/identifier",
            json!("git+https://example.invalid"),
            "invalid_package_pin",
        ),
        (
            fs_package(),
            "/runtimeHint",
            json!("docker"),
            "unsupported_package_metadata",
        ),
    ] {
        *package.pointer_mut(path).unwrap() = value;
        assert_eq!(plan::Plan::from_package(&package).err(), Some(reason));
    }
    let mut package = fs_package();
    package["environmentVariables"] =
        json!([{"name":"NODE_OPTIONS","value":"--require=/somewhere"}]);
    assert_eq!(
        plan::Plan::from_package(&package).err(),
        Some("unsupported_environment")
    );

    let time = plan::Plan::from_package(&time_package()).unwrap();
    let cache = Path::new("/not-used");
    for invalid in ["--directory=/etc", "x;echo", "x\nuname", "$(uname)"] {
        assert_eq!(
            time.resolve(
                "contained",
                false,
                &BTreeMap::new(),
                &BTreeMap::from([(0, invalid.into())]),
                cache
            ),
            Err("invalid_draft_inputs")
        );
    }
}
