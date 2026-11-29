//! The fixed Official MCP Registry v0.1 read boundary. Catalog documents are
//! untrusted display data; neither a read nor a plan starts a package.
use super::native::{refuse, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncReadExt, process::Command, time::Instant};

pub(super) mod local;
pub(super) mod plan;
#[cfg(test)]
mod tests;

/// Write fixture executables from a short-lived child. A concurrent test fork
/// in this process must not inherit a writing descriptor to a fixture being
/// executed (Linux can fail its exec with ETXTBSY).
#[cfg(test)]
fn write_fixture_program(path: &Path, script: &str) {
    use std::{io::Write, os::unix::fs::PermissionsExt};
    let mut writer = std::process::Command::new("/usr/bin/tee")
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .expect("fixture writer");
    writer
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    assert!(writer.wait().unwrap().success());
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

const SERVERS: &str = "https://registry.modelcontextprotocol.io/v0.1/servers";
const CURL: &str = "/usr/bin/curl";
const MAX_BODY: usize = 2 * 1024 * 1024;
const MAX_CURSOR: usize = 2048;
const CURL_TIME: Duration = Duration::from_secs(10);
const CLEANUP: Duration = Duration::from_millis(250);

fn invalid_request() -> super::native::Refused {
    refuse(
        "mcp_marketplace_invalid_request",
        "Invalid catalog query, cursor, limit or card identity.",
    )
}

fn invalid_response() -> super::native::Refused {
    refuse(
        "mcp_marketplace_invalid_response",
        "The Official MCP Registry returned an invalid response.",
    )
}

fn timed_out() -> super::native::Refused {
    refuse(
        "mcp_marketplace_timeout",
        "The Official MCP Registry read timed out.",
    )
}

fn unavailable() -> super::native::Refused {
    refuse(
        "mcp_marketplace_unavailable",
        "The Official MCP Registry read failed.",
    )
}

fn too_large() -> super::native::Refused {
    refuse(
        "mcp_marketplace_response_limit",
        "The Official MCP Registry response exceeded the size limit.",
    )
}

fn field(s: &str, max_bytes: usize) -> bool {
    !s.is_empty() && s.len() <= max_bytes && !s.chars().any(char::is_control)
}

fn component(s: &str) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            write!(&mut out, "%{b:02X}").expect("writing to String");
        }
    }
    out
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    query: Option<String>,
    cursor: Option<String>,
    limit: Option<u16>,
}

impl Search {
    fn url(&self) -> Result<(String, usize)> {
        let limit = self.limit.unwrap_or(30) as usize;
        if !(1..=100).contains(&limit)
            || self
                .query
                .as_deref()
                .is_some_and(|s| !field(s, 256) || s.trim().chars().count() < 3)
            || self
                .cursor
                .as_deref()
                .is_some_and(|s| !field(s, MAX_CURSOR))
        {
            return Err(invalid_request());
        }
        let mut url = format!("{SERVERS}?version=latest&limit={limit}");
        for (key, val) in [("search", &self.query), ("cursor", &self.cursor)] {
            if let Some(val) = val {
                url.push_str(&format!("&{key}={}", component(val)));
            }
        }
        Ok((url, limit))
    }
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CardId {
    name: String,
    version: String,
}

impl CardId {
    fn valid(&self) -> bool {
        field(&self.name, 255)
            && self.name.split_once('/').is_some_and(|(namespace, name)| {
                [namespace, name].iter().all(|part| {
                    part.as_bytes()
                        .first()
                        .is_some_and(u8::is_ascii_alphanumeric)
                        && part
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
                })
            })
            && field(&self.version, 128)
            && !matches!(self.version.as_str(), "." | ".." | "latest")
    }

    fn url(&self) -> Result<String> {
        if !self.valid() {
            return Err(invalid_request());
        }
        Ok(format!(
            "{SERVERS}/{}/versions/{}",
            component(&self.name),
            component(&self.version)
        ))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CardRequest {
    id: CardId,
}

#[derive(Deserialize)]
struct Page {
    servers: Vec<Record>,
    metadata: Metadata,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    next_cursor: Option<String>,
}

#[derive(Deserialize)]
struct Record {
    server: Server,
}

#[derive(Deserialize)]
struct Server {
    name: String,
    version: String,
    title: Option<String>,
    description: String,
    #[serde(default)]
    packages: Vec<Value>,
    #[serde(default)]
    remotes: Vec<Value>,
}

fn display(s: &str, max: usize) -> String {
    s.chars()
        .filter(|c| {
            !c.is_control() && !matches!(*c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(max)
        .collect()
}

impl Server {
    fn summary(&self) -> Result<Value> {
        let id = CardId {
            name: self.name.clone(),
            version: self.version.clone(),
        };
        if !id.valid() {
            return Err(invalid_response());
        }
        Ok(serde_json::json!({
            "id": id,
            "title": self.title.as_deref().map(|s| display(s, 128)),
            "description": display(&self.description, 1024),
        }))
    }

    fn card(&self) -> Result<Value> {
        let mut card = self.summary()?;
        card["packages"] = serde_json::json!(self
            .packages
            .iter()
            .enumerate()
            .map(|(index, package)| {
                match plan::Plan::from_package(package) {
                    Ok(plan) => serde_json::json!({"index": index, "plan": plan.preview()}),
                    Err(reason) => serde_json::json!({"index": index, "unavailableReason": reason}),
                }
            })
            .collect::<Vec<_>>());
        card["unavailableReason"] = if self.packages.is_empty() && !self.remotes.is_empty() {
            "remote_only".into()
        } else if self.packages.is_empty() {
            "no_packages".into()
        } else if card["packages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["plan"].is_null())
        {
            "no_supported_package".into()
        } else {
            Value::Null
        };
        Ok(card)
    }
}

fn curl_command(program: &Path, url: &str) -> Command {
    let mut command = Command::new(program);
    command.env_clear().current_dir("/").args([
        "--disable", // Must be the first option; never read curlrc.
        "--silent",
        "--globoff",
        "--proto",
        "=https",
        "--max-redirs",
        "0",
        "--connect-timeout",
        "4",
        "--max-time",
        "10",
        "--header",
        "Accept: application/json",
        "--user-agent",
        "Cortex-Workspace/1.0.6",
        "--write-out",
        "\n%{http_code}",
        "--",
        url,
    ]);
    command
}

async fn capture(mut command: Command, deadline: Instant, limit: usize) -> Result<Vec<u8>> {
    let work = (Instant::now() + CURL_TIME).min(deadline.checked_sub(CLEANUP).unwrap_or(deadline));
    if work <= Instant::now() {
        return Err(timed_out());
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = command.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            refuse(
                "mcp_marketplace_curl_missing",
                "The Official MCP Registry requires /usr/bin/curl.",
            )
        } else {
            unavailable()
        }
    })?;
    let mut stdout = child
        .stdout
        .take()
        .expect("piped stdout")
        .take(limit as u64 + 1);
    let captured = tokio::time::timeout_at(work, async {
        let mut bytes = Vec::new();
        stdout
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| unavailable())?;
        if bytes.len() > limit {
            return Err(too_large());
        }
        let status = child.wait().await.map_err(|_| unavailable())?;
        match status.code() {
            Some(0) => Ok(bytes),
            Some(28) => Err(timed_out()),
            _ => Err(unavailable()),
        }
    })
    .await
    .unwrap_or_else(|_| Err(timed_out()));
    if captured.is_err() && child.id().is_some() {
        // The production child is the system curl binary, not a shell or a
        // launcher. Also arm kill-on-drop for outer machine cancellation.
        let _ = child.start_kill();
        let _ = tokio::time::timeout_at(deadline.min(Instant::now() + CLEANUP), child.wait()).await;
    }
    captured
}

async fn read<T: serde::de::DeserializeOwned>(
    program: &Path,
    url: &str,
    deadline: Instant,
) -> Result<T> {
    let bytes = capture(curl_command(program, url), deadline, MAX_BODY + 4).await?;
    let (body, status) = bytes.split_last_chunk::<4>().ok_or_else(invalid_response)?;
    match status {
        b"\n200" => serde_json::from_slice(body).map_err(|_| invalid_response()),
        b"\n404" => Err(refuse(
            "mcp_marketplace_not_found",
            "The catalog record was not found.",
        )),
        b"\n429" => Err(refuse(
            "mcp_marketplace_rate_limited",
            "The Official MCP Registry rate limited the read. Try later.",
        )),
        _ => Err(unavailable()),
    }
}

async fn search_with(program: &Path, params: &Value, deadline: Instant) -> Result<Value> {
    let query: Search = serde_json::from_value(params.clone()).map_err(|_| invalid_request())?;
    let (url, limit) = query.url()?;
    let page: Page = read(program, &url, deadline).await?;
    if page.servers.len() > limit
        || page
            .metadata
            .next_cursor
            .as_deref()
            .is_some_and(|s| !field(s, MAX_CURSOR) || query.cursor.as_deref() == Some(s))
    {
        return Err(invalid_response());
    }
    let cards = page
        .servers
        .iter()
        .map(|r| r.server.summary())
        .collect::<Result<Vec<_>>>()?;
    Ok(serde_json::json!({"cards": cards, "nextCursor": page.metadata.next_cursor}))
}

async fn read_card(program: &Path, id: &CardId, deadline: Instant) -> Result<Server> {
    let record: Record = read(program, &id.url()?, deadline).await?;
    if record.server.name != id.name
        || record.server.version != id.version
        || record.server.packages.len() > 32
    {
        return Err(invalid_response());
    }
    Ok(record.server)
}

async fn card_with(program: &Path, params: &Value, deadline: Instant) -> Result<Value> {
    let request: CardRequest =
        serde_json::from_value(params.clone()).map_err(|_| invalid_request())?;
    read_card(program, &request.id, deadline).await?.card()
}

async fn plan_with(
    program: &Path,
    id: CardId,
    index: usize,
    expected_package: &Value,
    deadline: Instant,
) -> Result<plan::Plan> {
    if index >= 32 {
        return Err(invalid_request());
    }
    let mismatch = || {
        refuse(
            "mcp_marketplace_plan_changed",
            "The selected catalog package changed. Read the card again.",
        )
    };
    let server = read_card(program, &id, deadline).await?;
    let package = server.packages.get(index).ok_or_else(mismatch)?;
    let plan = plan::Plan::from_package(package).map_err(|_| mismatch())?;
    if plan.identity() != *expected_package {
        return Err(mismatch());
    }
    Ok(plan)
}

/// Optional local reconstruction from an exact card ID and package selected
/// from the preview. The local caller must bind the resolved draft to the probe.
pub(super) async fn selected_plan(
    id: &Value,
    index: usize,
    expected_package: &Value,
    deadline: std::time::Instant,
) -> Result<plan::Plan> {
    let id: CardId = serde_json::from_value(id.clone()).map_err(|_| invalid_request())?;
    plan_with(
        Path::new(CURL),
        id,
        index,
        expected_package,
        deadline.into(),
    )
    .await
}

pub(super) async fn search(params: &Value, deadline: std::time::Instant) -> Result<Value> {
    search_with(Path::new(CURL), params, deadline.into()).await
}

pub(super) async fn card(params: &Value, deadline: std::time::Instant) -> Result<Value> {
    card_with(Path::new(CURL), params, deadline.into()).await
}
