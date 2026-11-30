//! Offline Workspace MCP assets: checksum before extracting either upstream archive.
use crate::fsutil::{file_digest, read_text};
use crate::json::{parse, Res, Value};
use crate::proc::{run, TempDir};
use std::{fs, path::Path, process::Command, time::Duration};

pub(crate) const PINS: &str = "packaging/engines/mcp-pins.json";
const FILES: &[&str] = &[
    "mcp/codebase-memory-mcp",
    "mcp/LICENSE",
    "mcp/THIRD_PARTY_NOTICES.md",
    "mcp/chromium/chrome-headless-shell",
    "mcp/chromium/LICENSE.headless_shell",
    "node_modules/@playwright/mcp/cli.js",
];
pub(crate) const DEPS: &str = "ca-certificates, fonts-liberation, libasound2t64 | libasound2, libatspi2.0-0t64 | libatspi2.0-0, libcups2t64 | libcups2, libexpat1, libgbm1, libnspr4, libnss3, libudev1, libvulkan1, libx11-6, libxcb1, libxcomposite1, libxdamage1, libxext6, libxfixes3, libxkbcommon0, libxrandr2";

pub(super) fn pins(root: &Path) -> Res<Value> {
    let data = parse(&read_text(&root.join(PINS))?)?;
    let version = |value: &Value, components| {
        value.as_str().is_some_and(|v| v.split('.').count() == components
            && v.split('.').all(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit())))
    };
    if !version(data.req("playwright_mcp")?, 3) {
        return Err("invalid Playwright MCP version pin".into());
    }
    for (name, components) in [("codebase_memory", 3), ("chromium", 4)] {
        let spec = data.req(name)?;
        if !version(spec.req("version")?, components) {
            return Err(format!("invalid {name} version pin"));
        }
        for arch in ["x64", "arm64"] {
            let digest = spec.req("sha256")?.req(arch)?.as_str().unwrap_or("");
            if digest.len() != 64 || !digest.bytes().all(|c| c.is_ascii_hexdigit()) {
                return Err(format!("invalid {name} {arch} checksum"));
            }
        }
    }
    Ok(data)
}

fn download(path: &Path, url: &str, expected: &Value) -> Res<()> {
    run(Command::new("curl").args(["-fsSL", "--proto", "=https", "--tlsv1.2", "--retry", "2", "-o"])
        .arg(path).arg(url), Duration::from_secs(600))?;
    if Some(file_digest(path)?.as_str()) != expected.as_str() {
        return Err(format!("MCP asset checksum mismatch: {url}"));
    }
    Ok(())
}

pub(super) fn stage(root: &Path, output: &Path, arch: &str) -> Res<Vec<String>> {
    let data = pins(root)?;
    let (cbm_arch, chrome_arch) = match arch {
        "x64" => ("amd64", "linux64"),
        "arm64" => ("arm64", "linux-arm64"),
        _ => return Err(format!("unsupported MCP asset architecture: {arch}")),
    };
    let scratch = TempDir::new("workspace-mcp-")?;
    let cbm = data.req("codebase_memory")?;
    let version = cbm.req("version")?.as_str().unwrap();
    let tar = scratch.0.join("cbm.tar.gz");
    download(&tar, &format!("https://github.com/DeusData/codebase-memory-mcp/releases/download/v{version}/codebase-memory-mcp-linux-{cbm_arch}-portable.tar.gz"), cbm.req("sha256")?.req(arch)?)?;
    let mcp = output.join("mcp");
    fs::create_dir(&mcp).map_err(|e| e.to_string())?;
    run(Command::new("tar").arg("-xzf").arg(&tar).arg("-C").arg(&mcp)
        .args(["codebase-memory-mcp", "LICENSE", "THIRD_PARTY_NOTICES.md"]), Duration::from_secs(120))?;

    let chrome = data.req("chromium")?;
    let version = chrome.req("version")?.as_str().unwrap();
    let browsers = parse(&read_text(&output.join("node_modules/playwright-core/browsers.json"))?)?;
    let shipped = browsers.req("browsers")?.as_arr().ok_or("invalid Playwright browser metadata")?;
    if !shipped.iter().any(|entry| {
        entry.get("name").and_then(Value::as_str) == Some("chromium-headless-shell")
            && entry.get("browserVersion").and_then(Value::as_str) == Some(version)
    }) {
        return Err("Chromium pin does not match Playwright's headless shell".into());
    }
    let name = format!("chrome-headless-shell-{chrome_arch}");
    let zip = scratch.0.join("chromium.zip");
    download(&zip, &format!("https://cdn.playwright.dev/builds/cft/{version}/{chrome_arch}/{name}.zip"),
        chrome.req("sha256")?.req(arch)?)?;
    run(Command::new("unzip").arg("-q").arg(&zip).arg("-d").arg(&scratch.0),
        Duration::from_secs(120))?;
    // The output and temp directory may be on different filesystems.
    crate::proc::copy_tree(&scratch.0.join(name), &mcp.join("chromium"), false)?;
    Ok(FILES.iter().map(|s| s.to_string()).collect())
}

pub(crate) fn validate(root: &Path, tree: &Path, manifest: &Value) -> Res<()> {
    if manifest.get("mcp_pins_sha256").and_then(Value::as_str)
        != Some(file_digest(&root.join(PINS))?.as_str())
    {
        return Err("MCP bundle pin digest drift".into());
    }
    for path in FILES {
        if !tree.join(path).is_file() || manifest.req("files")?.get(path).is_none() {
            return Err(format!("missing bundled MCP asset: {path}"));
        }
    }
    for path in [FILES[0], FILES[3]] {
        if crate::proc::mode(&tree.join(path)) & 0o111 == 0 {
            return Err(format!("bundled MCP asset is not executable: {path}"));
        }
    }
    Ok(())
}
