//! Owner pre-save observation only: initialize/tools-list, never tools/call or persistence.
//! One native operation, with the retained nested result envelope and refusal phases.
#[cfg(test)]
#[path = "mcp_discovery_tests.rs"]
mod tests;
use super::{mcp_redact, native::*, project_config, workers::truthy};
use crate::config_read_model::mcp as model;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    time::Instant,
};
type Fallible<T> = std::result::Result<T, &'static str>;
struct Spec {
    name: String,
    command: String,
    args: Vec<String>,
    env: BTreeMap<String, String>,
    reads: Vec<PathBuf>,
    writes: Vec<PathBuf>,
    runtime_env: Vec<String>,
    /// Accepted for compatibility; every server shares the host network.
    #[allow(dead_code)]
    network: bool,
    env_order: Vec<String>,
    /// The owner's explicit opt-out: no Landlock policy and no grant checks.
    uncontained: bool,
}
fn get<'a>(v: &'a Value, key: &str) -> Fallible<&'a Value> {
    if !v.is_object() {
        return Err("AttributeError");
    }
    Ok(v.get(key).unwrap_or(&Value::Null))
}
fn required<'a>(v: &'a Value, key: &str) -> Fallible<&'a Value> {
    if !v.is_object() {
        return Err("TypeError");
    }
    v.get(key).ok_or("KeyError")
}
fn text(v: &Value) -> Fallible<String> {
    v.as_str().map(str::to_owned).ok_or("PortableError")
}
fn strings(v: &Value) -> Fallible<Vec<String>> {
    v.as_array()
        .ok_or("PortableError")?
        .iter()
        .map(|v| {
            text(v).and_then(|s| {
                if s.contains('\0') {
                    Err("PortableError")
                } else {
                    Ok(s)
                }
            })
        })
        .collect()
}
fn configuration(
    server: &Value,
    config: &crate::Config,
    registry: Option<&std::path::Path>,
) -> Fallible<Spec> {
    let folder = project_config::owner_folder(config).map_err(|_| "PortableError")?;
    let file = registry.map_or_else(|| folder.join("mcp-servers.json"), std::path::Path::to_path_buf);
    let saved = project_config::read_plain(&file, true)
        .map_err(|_| "PortableError")?
        .map(|b| serde_json::from_slice::<Value>(&b).map_err(|_| "PortableError"))
        .transpose()?
        .unwrap_or(json!({}));
    let name = required(server, "name")?;
    let registry = if truthy(&saved) {
        get(&saved, "servers")?.clone()
    } else {
        json!({})
    };
    let record = if truthy(&registry) {
        get(&registry, name.as_str().ok_or("TypeError")?)?.clone()
    } else {
        json!({})
    };
    let old = if truthy(&record) {
        get(&record, "env")?.clone()
    } else {
        json!({})
    };
    let mut old_env = BTreeMap::new();
    if let Some(a) = old.as_array() {
        for item in a {
            old_env.insert(
                text(required(item, "name")?)?,
                text(required(item, "value")?)?,
            );
        }
    } else if let Some(m) = old.as_object() {
        for (k, v) in m {
            old_env.insert(k.clone(), text(v)?);
        }
    } else if truthy(&old) {
        return Err("TypeError");
    }
    let mut env = BTreeMap::new();
    let mut env_order = vec![];
    let e = get(server, "env")?;
    if truthy(e) {
        for item in e.as_array().ok_or("AttributeError")? {
            if get(item, "action")? == "remove" {
                continue;
            }
            let key = text(required(item, "name")?)?;
            let value = if get(item, "action")? == "keep" && truthy(get(item, "stored")?) {
                old_env.get(&key).ok_or("KeyError")?.clone()
            } else {
                text(item.get("value").unwrap_or(&json!("")))?
            };
            if key.is_empty() || key.contains('\0') || value.contains('\0') {
                return Err("PortableError");
            }
            if !env.contains_key(&key) {
                env_order.push(key.clone());
            }
            env.insert(key, value);
        }
    }
    // The editor's value, else the saved entry's, else the saved registry default.
    let uncontained = match server.get("containment").filter(|v| !v.is_null()) {
        Some(v) if model::containment_valid(v) => v == "none",
        Some(_) => return Err("PortableError"),
        None => model::uncontained(
            if record.is_object() {
                &record
            } else {
                &Value::Null
            },
            saved.get("containment").unwrap_or(&Value::Null),
        ),
    };
    let command = text(required(server, "command")?)?;
    let name = text(name)?;
    if name.is_empty() || name == "cortex" || command.is_empty() || command.contains('\0') {
        return Err("PortableError");
    }
    let args = strings(server.get("args").unwrap_or(&json!([])))?;
    let paths = |key| -> Fallible<Vec<PathBuf>> {
        strings(server.get(key).unwrap_or(&json!([])))?
            .into_iter()
            .map(|s| {
                let p = PathBuf::from(s);
                if !p.is_absolute() {
                    Err("PortableError")
                } else {
                    Ok(p)
                }
            })
            .collect()
    };
    let reads = paths("readPaths")?;
    let writes = paths("writePaths")?;
    let network = server
        .get("network")
        .unwrap_or(&Value::Bool(false))
        .as_bool()
        .ok_or("PortableError")?;
    let runtime_env = strings(server.get("runtimeDirEnv").unwrap_or(&json!([])))?;
    let re = regex::Regex::new(r"^[A-Z_][A-Z0-9_]*$").unwrap();
    let mut seen = std::collections::BTreeSet::new();
    if runtime_env.iter().any(|s| {
        !re.is_match(s)
            || ["PATH", "HOME", "TMPDIR", "XDG_RUNTIME_DIR"].contains(&s.as_str())
            || !seen.insert(s)
    }) {
        return Err("PortableError");
    }
    Ok(Spec {
        name,
        command,
        args,
        env,
        reads,
        writes,
        runtime_env,
        network,
        env_order,
        uncontained,
    })
}
fn unsupported(phase: &str, error: &str) -> Value {
    json!({"ok":false,"code":"not_supported","message":"Could not list tools in the MCP sandbox. Check the executable, grants and environment, then retry.","manual":true,"diagnostic":format!("{phase}:{error}")})
}
fn timeout_reply() -> Value {
    json!({"ok":false,"code":"timeout","message":"The server did not list its tools before the deadline. Its processes were stopped. Retry or edit the connection."})
}
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> std::io::Result<Self> {
        let p = std::env::temp_dir().join(format!(
            "cw-mcp-{}",
            crate::native_effects::identity().map_err(|_| std::io::Error::other("identity"))?
        ));
        fs::DirBuilder::new().mode(0o700).create(&p)?;
        Ok(Self(p))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
struct Process {
    child: Child,
    pid: i32,
}
impl Drop for Process {
    fn drop(&mut self) {
        // The process group includes descendants even if the server closes stdio.
        if self.pid > 0 {
            unsafe {
                libc::kill(-self.pid, libc::SIGKILL);
            }
        }
        let _ = self.child.start_kill();
    }
}
fn grant(path: &Path, root: &Path) -> bool {
    if !path.is_absolute()
        || !path.exists()
        || path.starts_with(root)
        || root.starts_with(path)
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        || path.ancestors().any(|p| {
            p.symlink_metadata()
                .is_ok_and(|m| m.file_type().is_symlink())
        })
    {
        return false;
    }
    let private = [
        ".git",
        ".cortex",
        ".cortex-dev",
        ".codex",
        ".claude",
        ".ssh",
        ".gnupg",
        ".cortex-dev-owner.json",
        ".cortex-workspace-dev.json",
    ];
    if path
        .components()
        .any(|c| private.iter().any(|s| c.as_os_str() == *s))
    {
        return false;
    }
    // Refuse protected descendants, links and unbounded grant trees rather than
    // granting their parent recursively to Landlock.
    let mut pending = vec![path.to_path_buf()];
    let mut count = 0;
    while let Some(p) = pending.pop() {
        count += 1;
        if count > 50000 {
            return false;
        }
        let Ok(m) = p.symlink_metadata() else {
            return false;
        };
        if m.file_type().is_symlink()
            || p.file_name()
                .is_some_and(|n| private.iter().any(|s| n == *s))
        {
            return false;
        }
        if m.is_dir() {
            let Ok(entries) = fs::read_dir(&p) else {
                return false;
            };
            for e in entries {
                let Ok(e) = e else {
                    return false;
                };
                pending.push(e.path());
            }
        } else if !m.is_file() {
            return false;
        }
    }
    true
}
struct Peer<'a> {
    process: &'a mut Process,
    buffer: Vec<u8>,
}
impl Peer<'_> {
    async fn send(&mut self, method: &str, id: Option<u64>, params: Option<Value>) -> Fallible<()> {
        let mut m = json!({"jsonrpc":"2.0","method":method});
        if let Some(id) = id {
            m["id"] = json!(id);
        }
        if let Some(p) = params {
            m["params"] = p;
        }
        let mut b = serde_json::to_vec(&m).map_err(|_| "ValueError")?;
        b.push(b'\n');
        self.process
            .child
            .stdin
            .as_mut()
            .ok_or("ValueError")?
            .write_all(&b)
            .await
            .map_err(|_| "BrokenPipeError")
    }
    async fn receive(&mut self, id: u64) -> Fallible<Value> {
        // The read buffer survives an await. Keep it out of the bounded
        // machine helper thread's nested operation futures.
        let mut chunk = vec![0; 65536];
        for _ in 0..32 {
            while !self.buffer.contains(&b'\n') {
                let n = self
                    .process
                    .child
                    .stdout
                    .as_mut()
                    .ok_or("ValueError")?
                    .read(&mut chunk)
                    .await
                    .map_err(|_| "OSError")?;
                if n == 0 {
                    return Err("ValueError");
                }
                self.buffer.extend_from_slice(&chunk[..n]);
                if self.buffer.len() > 262144 {
                    return Err("ValueError");
                }
            }
            let end = self.buffer.iter().position(|b| *b == b'\n').unwrap();
            let row = self.buffer.drain(..=end).collect::<Vec<_>>();
            let m: Value = serde_json::from_slice(&row).map_err(|_| "JSONDecodeError")?;
            let o = m.as_object().ok_or("TypeError")?;
            let Some(received) = o.get("id") else {
                continue;
            };
            if !(received.as_u64() == Some(id)
                || received.as_f64() == Some(id as f64)
                || id == 1 && *received == Value::Bool(true))
                || o.contains_key("error")
            {
                return Err("ValueError");
            }
            return o.get("result").cloned().ok_or("KeyError");
        }
        Err("ValueError")
    }
    async fn listing(&mut self) -> Fallible<Vec<Value>> {
        self.send("initialize",Some(1),Some(json!({"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"cortex-workspace","version":"1.0.6"}}))).await?;
        let init = self.receive(1).await?;
        if !["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"]
            .contains(&get(&init, "protocolVersion")?.as_str().unwrap_or(""))
        {
            return Err("ValueError");
        }
        self.send("notifications/initialized", None, None).await?;
        let mut tools = vec![];
        let mut cursor = Value::Null;
        let mut seen = std::collections::BTreeSet::new();
        for page in 0..20 {
            self.send(
                "tools/list",
                Some(2 + page),
                Some(if truthy(&cursor) {
                    json!({"cursor":cursor})
                } else {
                    json!({})
                }),
            )
            .await?;
            let reply = self.receive(2 + page).await?;
            let batch = get(&reply, "tools")?.as_array().ok_or("ValueError")?;
            if tools.len() + batch.len() > 1000 {
                return Err("ValueError");
            }
            tools.extend(batch.iter().cloned());
            cursor = get(&reply, "nextCursor")?.clone();
            if !truthy(&cursor) {
                return Ok(tools);
            }
            let c = cursor.as_str().ok_or("ValueError")?;
            if !seen.insert(c.to_owned()) {
                return Err("ValueError");
            }
        }
        Err("ValueError")
    }
}
fn project(spec: &Spec, tools: Vec<Value>) -> Fallible<Value> {
    let name = regex::Regex::new(r"^[A-Za-z0-9_.:-]{1,128}$").unwrap();
    let mut rows = vec![];
    for tool in tools {
        let raw = get(&tool, "name")?;
        let Some(n) = raw.as_str().filter(|s| name.is_match(s)) else {
            return Err("ValueError");
        };
        let raw = get(&tool, "description")?;
        let mut description = if truthy(raw) {
            mcp_redact::pystr(raw)
        } else {
            String::new()
        }
        .chars()
        .take(1000)
        .collect::<String>();
        let mut n = n.to_owned();
        for value in spec
            .env_order
            .iter()
            .map(|k| &spec.env[k])
            .filter(|s| !s.is_empty())
        {
            n = n.replace(value, "[redacted]");
            description = description.replace(value, "[redacted]");
        }
        let a = get(&tool, "annotations")?;
        let a = if truthy(a) { a.clone() } else { json!({}) };
        let hint = if get(&a, "readOnlyHint")? == true {
            json!("read")
        } else if get(&a, "destructiveHint")? == true {
            json!("destructive")
        } else {
            Value::Null
        };
        rows.push(json!({"name":n,"description":mcp_redact::scrub(&description),"hint":hint}));
    }
    Ok(
        json!({"ok":true,"observation":{"at":now_ms(),"name":spec.name,"version":"reported","tools":rows}}),
    )
}
pub(super) async fn discover(server: &Value, config: &crate::Config) -> Value {
    discover_with_timeout(server, config, Duration::from_secs(15)).await
}
/// Discovery for a server drafted in one project's editor: a `keep` environment value comes
/// from that project's own registry, never from the machine registry.
pub(super) async fn discover_in_project(
    server: &Value,
    config: &crate::Config,
    root: &std::path::Path,
) -> Value {
    let file = match super::project_config_save::user_mcp::project_path(root, config) {
        Ok(file) => file,
        Err(_) => return unsupported("configuration", "PortableError"),
    };
    discover_with_registry(server, config, Duration::from_secs(15), Some(&file)).await
}
async fn discover_with_timeout(server: &Value, config: &crate::Config, timeout: Duration) -> Value {
    discover_with_registry(server, config, timeout, None).await
}
async fn discover_with_registry(
    server: &Value,
    config: &crate::Config,
    timeout: Duration,
    registry: Option<&std::path::Path>,
) -> Value {
    let spec = match configuration(server, config, registry) {
        Ok(s) => s,
        Err(e) => return unsupported("configuration", e),
    };
    match observe(&spec, timeout, None, false).await {
        Ok(tools) => project(&spec, tools).unwrap_or_else(|e| unsupported("projection", e)),
        Err(error) => error,
    }
}

/// Marketplace uses only a resolved and loader-validated entry. In particular,
/// it never reads or inherits stored env values or the registry's default mode.
pub(super) async fn marketplace(
    entry: &Value,
    docker: bool,
    deadline: std::time::Instant,
) -> Result<Vec<Value>> {
    let spec = Spec {
        name: String::new(),
        command: text(&entry["command"]).map_err(|_| marketplace_failed())?,
        args: strings(&entry["args"]).map_err(|_| marketplace_failed())?,
        env: serde_json::from_value(entry["env"].clone()).map_err(|_| marketplace_failed())?,
        reads: serde_json::from_value(entry["read_paths"].clone()).map_err(|_| marketplace_failed())?,
        writes: serde_json::from_value(entry["write_paths"].clone()).map_err(|_| marketplace_failed())?,
        runtime_env: vec![],
        network: false,
        env_order: vec![],
        uncontained: entry["containment"] == "none",
    };
    let rows = observe(&spec, Duration::ZERO, Some(deadline.into()), docker)
        .await
        .map_err(|error| match error["code"].as_str() {
            Some("timeout") => refuse(
                "mcp_marketplace_probe_timeout",
                "The server did not finish listing its tools before the probe deadline.",
            ),
            Some("cleanup_unconfirmed") => {
                let message = match error["container"].as_str() {
                    Some(name) => format!("Probe cleanup could not be confirmed for Docker container '{name}'. Check it before retrying."),
                    None => "Probe process cleanup could not be confirmed. Check for remaining processes before retrying.".into(),
                };
                refuse("mcp_marketplace_probe_cleanup_unconfirmed", message)
            }
            _ => marketplace_failed(),
        })?;
    if rows.is_empty() {
        return Err(refuse("mcp_marketplace_probe_empty", "The server listed no tools."));
    }

    let name = regex::Regex::new(r"^[A-Za-z0-9_.:-]{1,128}$").unwrap();
    let mut seen = std::collections::BTreeSet::new();
    rows.iter()
        .map(|row| {
            let n = row["name"].as_str().filter(|n| name.is_match(n)).ok_or_else(marketplace_failed)?;
            // The installed relay rejects listed tools without object schemas.
            if !row["inputSchema"].is_object() {
                return Err(marketplace_failed());
            }
            // Never return or grant a redacted placeholder. A peer that echoes
            // an environment value in a name cannot produce a usable probe.
            if !seen.insert(n)
                || spec.env.values().any(|value| !value.is_empty() && n.contains(value))
            {
                return Err(marketplace_failed());
            }
            let annotations = &row["annotations"];
            let hint = if annotations["readOnlyHint"] == true {
                json!("read")
            } else if annotations["destructiveHint"] == true {
                json!("destructive")
            } else {
                Value::Null
            };
            Ok(json!({"name":n,"hint":hint}))
        })
        .collect()
}

fn marketplace_failed() -> Refused {
    refuse("mcp_marketplace_probe_failed", "Could not list tools for the validated draft.")
}

async fn observe(
    spec: &Spec,
    timeout: Duration,
    marketplace_deadline: Option<Instant>,
    docker: bool,
) -> std::result::Result<Vec<Value>, Value> {
    // Leave the helper enough time to publish the teardown outcome.
    let marketplace_deadline = marketplace_deadline.map(|end| end - Duration::from_millis(250));
    let scratch = match Scratch::new() {
        Ok(s) => s,
        Err(_) => return Err(unsupported("configuration", "OSError")),
    };
    let root = scratch.0.join("project");
    let runtime = scratch.0.join("runtime");
    if fs::create_dir(&root)
        .and_then(|_| fs::DirBuilder::new().mode(0o700).create(&runtime))
        .is_err()
    {
        return Err(unsupported("configuration", "OSError"));
    }
    // An uncontained server's grants are not enforced, so they are not checked
    // and no Landlock policy (or its per-file walk) is prepared.
    let home = std::env::var_os("HOME").unwrap_or_default();
    let sandbox = if spec.uncontained {
        None
    } else {
        if spec
            .reads
            .iter()
            .chain(&spec.writes)
            .any(|p| {
                if marketplace_deadline.is_some() {
                    // Cache contents may contain legitimate package symlinks.
                    // Use the attachment runner's grant checks on the leaf.
                    !p.is_dir() || crate::native_mcp::guard_grant(p, Path::new(&home)).is_err()
                } else {
                    !grant(p, &root)
                }
            })
        {
            return Err(json!({"ok":false,"code":"path_refused","message":"A sandbox grant is private, missing or a symlink. Correct it before retrying."}));
        }
        match crate::native_sandbox::Sandbox::external(&root, Path::new(&home), &runtime, &spec.writes) {
            Ok(s) => Some(s),
            Err(_) => return Err(unsupported("sandbox", "OSError")),
        }
    };
    // Contained or not, the server finds its tools as the owner's terminal does.
    let path = crate::native_mcp::owner_path(Path::new(&spec.command), Path::new(&home));
    let owner_runtime = std::env::var_os("XDG_RUNTIME_DIR").filter(|r| Path::new(r).is_absolute());
    // Use the same CLI, working directory and Docker endpoint inputs for run,
    // removal and absence confirmation. Publisher env cannot set the reserved
    // Docker selectors, HOME, PATH or XDG variables.
    let base_command = || {
        let mut command = Command::new(&spec.command);
        command
            .current_dir(&root)
            .env_clear()
            .env("PATH", &path)
            .env("HOME", &home)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if marketplace_deadline.is_some() {
            command.env("LANG", "C.UTF-8");
        }
        command
    };
    let mut command = base_command();
    // Docker's daemon is outside this process group. Give this exact probe a
    // random, probe-only container name so cleanup never targets an attachment
    // or another owner's container. The stored command has no lifecycle name.
    let container = if docker {
        let nonce = crate::native_effects::identity()
            .map_err(|_| unsupported("configuration", "OSError"))?;
        let name = format!("cortex-mcp-probe-{}", &nonce[..32]);
        command.args(["run", "-i", "--rm", "--name", &name]);
        command.args(&spec.args[3..]);
        Some(name)
    } else {
        command.args(&spec.args);
        None
    };
    command
        .envs(&spec.env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    if spec.uncontained {
        // As at session start: the owner's runtime directory, no private ones.
        if let Some(r) = &owner_runtime {
            command.env("XDG_RUNTIME_DIR", r);
        }
    } else {
        command
            .env("TMPDIR", &runtime)
            .env("XDG_RUNTIME_DIR", &runtime);
        for k in &spec.runtime_env {
            command.env(k, &runtime);
        }
    }
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            match &sandbox {
                Some(sandbox) => sandbox.enter(),
                None => Ok(()),
            }
        });
    }
    let deadline = if let Some(end) = marketplace_deadline {
        let reserve = Duration::from_secs(if docker { 6 } else { 1 });
        end.checked_sub(reserve)
            .filter(|t| *t > Instant::now())
            .ok_or_else(timeout_reply)?
    } else {
        Instant::now() + timeout
    };
    let child = match command.spawn() {
        Ok(c) => c,
        Err(e) => {
            return Err(unsupported(
                "spawn",
                match e.kind() {
                    std::io::ErrorKind::NotFound => "FileNotFoundError",
                    std::io::ErrorKind::PermissionDenied => "PermissionError",
                    _ => "OSError",
                },
            ))
        }
    };
    let pid = child.id().unwrap() as i32;
    let mut process = Process { child, pid };
    let result = tokio::time::timeout_at(
        deadline,
        Peer {
            process: &mut process,
            buffer: vec![],
        }
        .listing(),
    )
    .await;
    // Stop the local launcher group, then address the named container through
    // Docker. No successful proof until both cleanup operations are confirmed.
    unsafe {
        libc::kill(-process.pid, libc::SIGKILL);
    }
    let _ = process.child.start_kill();
    if let Some(end) = marketplace_deadline {
        let cleanup_deadline = if docker { end - Duration::from_secs(4) } else { end };
        let reaped = matches!(
            tokio::time::timeout_at(cleanup_deadline, process.child.wait()).await,
            Ok(Ok(_))
        );
        if reaped {
            process.pid = 0;
        }
        let removed = if let Some(name) = &container {
            // An empty query is not evidence against an in-flight create.
            // Only a reaped launcher and a completed, nonempty listing qualify.
            let can_confirm_absence =
                reaped && matches!(&result, Ok(Ok(tools)) if !tools.is_empty());
            let cleanup_command = || {
                let mut command = base_command();
                if let Some(r) = &owner_runtime {
                    command.env("XDG_RUNTIME_DIR", r);
                }
                command
            };
            remove_probe_container(cleanup_command, name, end, can_confirm_absence).await
        } else {
            true
        };
        if !reaped || !removed {
            return Err(json!({"code":"cleanup_unconfirmed","container":container}));
        }
    } else {
        let _ = process.child.wait().await;
        process.pid = 0;
    }
    match result {
        Err(_) => Err(timeout_reply()),
        Ok(Err(e)) => Err(unsupported("listing", e)),
        Ok(Ok(tools)) => Ok(tools),
    }
}

/// Longest time absence is re-checked after a failed forced removal, while
/// Docker's own `--rm` removal of the exited container may be in progress.
const ABSENCE_WINDOW: Duration = Duration::from_secs(5);
/// Pause between two exact-name absence queries.
const ABSENCE_PAUSE: Duration = Duration::from_millis(150);

#[derive(Debug, PartialEq, Eq)]
enum ContainerListing {
    Absent,
    Present,
    Unconfirmed,
}

/// Only pass stdout after EOF and successful exit, both within the cutoff.
/// Empty => absent; one exact NAME followed by LF => present (retry).
/// Other bytes, overflow, read/wait failure, nonzero exit or timeout => refuse.
/// Reaping a killed query supplies no evidence.
fn classify_listing(name: &str, completed: Option<&[u8]>) -> ContainerListing {
    match completed {
        Some([]) => ContainerListing::Absent,
        Some(line) if line.strip_suffix(b"\n") == Some(name.as_bytes()) => ContainerListing::Present,
        _ => ContainerListing::Unconfirmed,
    }
}

#[cfg(test)]
#[test]
fn cleanup_listing_oracle() {
    use ContainerListing::*;
    for (completed, expected) in [
        (Some(&b""[..]), Absent),
        (Some(&b"name\n"[..]), Present),
        (Some(&b"name"[..]), Unconfirmed),
        (Some(&b"other\n"[..]), Unconfirmed),
        (Some(&b"name\n\n"[..]), Unconfirmed),
        (Some(&b"name\r\n"[..]), Unconfirmed),
        (Some(&b"\xff"[..]), Unconfirmed),
        (None, Unconfirmed),
    ] {
        assert_eq!(classify_listing("name", completed), expected);
    }
}

async fn remove_probe_container(
    command: impl Fn() -> Command,
    name: &str,
    end: Instant,
    can_confirm_absence: bool,
) -> bool {
    let cutoff = end - Duration::from_millis(250);
    // Keep at least two seconds for several absence queries.
    let rm_cutoff = if can_confirm_absence {
        cutoff - Duration::from_secs(2)
    } else {
        cutoff
    };
    if Instant::now() >= rm_cutoff {
        return false;
    }
    let Ok(mut child) = command().args(["container", "rm", "--force", name]).spawn() else {
        return false;
    };
    match tokio::time::timeout_at(rm_cutoff, child.wait()).await {
        Ok(Ok(status)) if status.success() => return true,
        Ok(Ok(_)) if can_confirm_absence => {}
        Ok(Ok(_)) => return false,
        _ => {
            let _ = child.start_kill();
            let _ = tokio::time::timeout_at(end, child.wait()).await;
            return false;
        }
    }

    // A successful exact-name query including stopped containers proves
    // absence; an error message from rm alone does not. Docker still lists a
    // container whose automatic removal is in progress, so a listed name is
    // queried again after a short pause until the bounded window closes.
    let cutoff = cutoff.min(Instant::now() + ABSENCE_WINDOW);
    let filter = format!("name=^/?{name}$");
    loop {
        if Instant::now() >= cutoff {
            return false;
        }
        let Ok(mut child) = command()
            .args(["container", "ls", "--all", "--filter", &filter, "--format", "{{.Names}}"])
            .stdout(Stdio::piped())
            .spawn()
        else {
            return false;
        };
        let completed = tokio::time::timeout_at(cutoff, async {
            // One byte past NAME + LF detects excess without buffering the stream.
            let limit = name.len() + 2;
            let mut stdout = child.stdout.take()?.take(limit as u64);
            let mut bytes = Vec::with_capacity(limit);
            stdout.read_to_end(&mut bytes).await.ok()?;
            if bytes.len() == limit || !child.wait().await.ok()?.success() {
                return None;
            }
            Some(bytes)
        })
        .await
        .ok()
        .flatten()
        .filter(|_| Instant::now() < cutoff);
        match classify_listing(name, completed.as_deref()) {
            ContainerListing::Absent => return true,
            ContainerListing::Present => {}
            ContainerListing::Unconfirmed => {
                let _ = child.start_kill();
                let _ = tokio::time::timeout_at(end, child.wait()).await;
                return false;
            }
        }
        tokio::time::sleep_until((Instant::now() + ABSENCE_PAUSE).min(cutoff)).await;
    }
}
