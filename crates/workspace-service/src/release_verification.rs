//! Host-owned release checks. No command or report from an engine is consumed.
use cortex_core::lifecycle::release_qualification::{GateDiagnostic, GateOutcome};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::process::Command;

const SOURCE_GATES: [(&str, &[&str]); 4] = [
    ("package_stamp", &["package", "check"]),
    ("generated_contracts", &["check-generated"]),
    ("pinned_dependencies", &["check-pins"]),
    ("no_paid_suite", &["test-fast"]),
];
const INSTALLED: &str = "installed_desktop";
const BUILD: &str = "archive_build";
const MAX_ARCHIVE: u64 = 2 * 1024 * 1024 * 1024;
const MAX_EXECUTABLE: u64 = 256 * 1024 * 1024;
const MAX_RESULT: u64 = 16 * 1024;
const INSTALLED_CASES: [&str; 4] = [
    "x11-clean",
    "x11-upgrade",
    "wayland-clean",
    "wayland-upgrade",
];

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PinnedPath {
    pub path: PathBuf,
    pub sha256: String,
}

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ReleaseRun {
    pub source_digest: String,
    pub channel: String,
    pub runner: PinnedPath,
    pub fake_peer: PinnedPath,
    pub prior_archive: PinnedPath,
}

pub(crate) struct ObservedRelease {
    pub source_digest: String,
    pub archive_sha256: Option<String>,
    pub archive_path: Option<PathBuf>,
    pub prior_sha256: String,
    pub runner_sha256: String,
    pub fake_peer_sha256: String,
    pub installed_cases: Vec<String>,
    pub gates: BTreeMap<String, GateOutcome>,
    pub gate_diagnostics: BTreeMap<String, GateDiagnostic>,
    pub failure_log: Option<crate::release_failure_log::PendingLog>,
}

struct Scratch(PathBuf);

impl Scratch {
    fn create(root: &Path) -> Result<Self, &'static str> {
        let temp = std::env::temp_dir()
            .canonicalize()
            .map_err(|_| "release_scratch_unavailable")?;
        if temp.starts_with(root) {
            return Err("release_scratch_unavailable");
        }
        let path = temp.join(format!(
            "cortex-release-{}",
            crate::identity().map_err(|_| "release_scratch_unavailable")?
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|_| "release_scratch_unavailable")?;
        Ok(Self(path))
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Copy and hash each input once. The actual subprocesses use only the verified
/// copies, so replacing the originally selected path cannot swap their bytes.
fn copy_input(
    root: &Path,
    path: &Path,
    expected_sha256: Option<&str>,
    dest: &Path,
    executable: bool,
) -> Result<String, &'static str> {
    let bad = "release_input_identity_invalid";
    if !path.is_absolute() || expected_sha256.is_some_and(|s| !sha256(s)) {
        return Err(bad);
    }
    let canonical = path.canonicalize().map_err(|_| bad)?;
    if canonical != path || (executable && path.starts_with(root)) {
        return Err(bad);
    }
    let mut source = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| bad)?;
    let metadata = source.metadata().map_err(|_| bad)?;
    let max = if executable {
        MAX_EXECUTABLE
    } else {
        MAX_ARCHIVE
    };
    if !metadata.is_file()
        || metadata.len() == 0
        || metadata.len() > max
        || (executable && metadata.permissions().mode() & 0o111 == 0)
    {
        return Err(bad);
    }
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(if executable { 0o700 } else { 0o600 })
        .open(dest)
        .map_err(|_| "release_scratch_unavailable")?;
    let mut digest = Sha256::new();
    let mut buffer = vec![0; 128 * 1024];
    let mut total = 0;
    loop {
        let count = source.read(&mut buffer).map_err(|_| bad)?;
        if count == 0 {
            break;
        }
        total += count as u64;
        if total > max {
            return Err(bad);
        }
        digest.update(&buffer[..count]);
        output
            .write_all(&buffer[..count])
            .map_err(|_| "release_scratch_unavailable")?;
    }
    let actual = format!("{:x}", digest.finalize());
    if total != metadata.len() || expected_sha256.is_some_and(|expected| actual != expected) {
        return Err(bad);
    }
    Ok(actual)
}

fn pinned(
    root: &Path,
    input: &PinnedPath,
    dest: &Path,
    executable: bool,
) -> Result<(), &'static str> {
    copy_input(root, &input.path, Some(&input.sha256), dest, executable).map(|_| ())
}

/// Only a sole new archive from the invoked builder is eligible. Nothing is
/// selected from a preexisting build directory or a checkout manifest.
fn produced_archive(out: &Path) -> Result<PathBuf, &'static str> {
    let bad = "release_archive_unavailable";
    let build = only_entry(out, |path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("build-"))
            && path.symlink_metadata().is_ok_and(|meta| meta.is_dir())
    })
    .ok_or(bad)?;
    let artifacts = build.join("artifacts");
    if !artifacts.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
        return Err(bad);
    }
    only_entry(&artifacts, |path| {
        path.extension().is_some_and(|extension| extension == "deb")
    })
    .filter(|path| path.symlink_metadata().is_ok_and(|meta| meta.is_file()))
    .ok_or(bad)
}

fn only_entry(dir: &Path, select: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let mut selected = None;
    for entry in fs::read_dir(dir).ok()? {
        let path = entry.ok()?.path();
        if select(&path) && selected.replace(path).is_some() {
            return None;
        }
    }
    selected
}

fn retain_archive(
    root: &Path,
    state: &Path,
    candidate: &Path,
    sha: &str,
) -> Result<PathBuf, &'static str> {
    let error = "release_artifact_retention_failed";
    let parent = state.join("release-qualifications");
    crate::local::private_tree(&parent).map_err(|_| error)?;
    let parent = parent.canonicalize().map_err(|_| error)?;
    if parent.starts_with(root) {
        return Err(error);
    }
    let path = parent.join(crate::identity().map_err(|_| error)?);
    let pending = Scratch(path);
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&pending.0)
        .map_err(|_| error)?;
    let target = pending.file("candidate.deb");
    copy_input(root, candidate, Some(sha), &target, false).map_err(|_| error)?;
    std::mem::forget(pending); // Only the retained, verified archive leaves scratch.
    Ok(target)
}

fn installed_acceptance(path: &Path, input: &ReleaseRun, archive_sha256: &str) -> bool {
    let Ok(file) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    else {
        return false;
    };
    if !file
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= MAX_RESULT)
    {
        return false;
    }
    let mut bytes = Vec::new();
    if file.take(MAX_RESULT + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > MAX_RESULT
    {
        return false;
    }
    let Ok(report) = serde_json::from_slice::<Value>(&bytes) else {
        return false;
    };
    let package = if input.channel == "dev" {
        "cortex-workspace-dev"
    } else {
        "cortex-workspace"
    };
    if report["accepted"] != true
        || report["channel"] != input.channel
        || report["package"] != package
        || report["archive_sha256"] != archive_sha256
        || report["prior_sha256"] != input.prior_archive.sha256
        || report["native_engine_sha256"] != input.fake_peer.sha256
        || report["harness_sha256"]["cortex-xtask"] != input.runner.sha256
    {
        return false;
    }
    let Some(scenarios) = report["scenarios"].as_array() else {
        return false;
    };
    scenarios.len() == 4
        && scenarios
            .iter()
            .filter_map(|row| {
                (row["exit_code"] == 0).then_some((row["backend"].as_str()?, row["mode"].as_str()?))
            })
            .collect::<BTreeSet<_>>()
            == BTreeSet::from([
                ("x11", "clean"),
                ("x11", "upgrade"),
                ("wayland", "clean"),
                ("wayland", "upgrade"),
            ])
}

fn with_environment(command: &mut Command, scratch: &Scratch) {
    // Never carry model routing, loader or shell startup overrides into an
    // owner qualification run. System binaries and the owner's pinned rustup
    // shims are the only ambient executable search locations.
    command
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("LC_ALL", "C.UTF-8")
        .env("TMPDIR", scratch.0.as_os_str());
    for key in ["HOME", "CARGO_HOME", "RUSTUP_HOME", "XDG_RUNTIME_DIR"] {
        if let Some(value) = std::env::var_os(key).filter(|v| Path::new(v).is_absolute()) {
            command.env(key, value);
        }
    }
    // The checks and builders depend on ordinary package file modes. Restrict
    // the umask change to the child, never the service's other threads.
    unsafe {
        command.pre_exec(|| {
            libc::umask(0o022);
            Ok(())
        });
    }
}

async fn outcome(
    command: Command,
    timeout: Duration,
    gate: &str,
    diagnostics: &mut BTreeMap<String, GateDiagnostic>,
) -> GateOutcome {
    let (_sender, cancel) = tokio::sync::watch::channel(false);
    let Ok(observed) = crate::native_effects::capture_limited(
        command,
        timeout,
        cancel,
        16 * 1024 * 1024,
        gate == "no_paid_suite",
    )
    .await
    else {
        diagnostics.insert(
            gate.to_owned(),
            GateDiagnostic {
                exit_code: None,
                test_fast_failures: Vec::new(),
                rust_failures: Vec::new(),
                log_ref: None,
            },
        );
        return GateOutcome::Incomplete;
    };
    let outcome = match (observed.complete, observed.code) {
        (true, Some(0)) => GateOutcome::Passed,
        (true, Some(code)) if code != 124 && code != 137 => GateOutcome::Failed,
        _ => GateOutcome::Incomplete,
    };
    if outcome != GateOutcome::Passed {
        diagnostics.insert(
            gate.to_owned(),
            GateDiagnostic {
                exit_code: observed.code,
                test_fast_failures: observed
                    .test_fast_failure_lines()
                    .map(str::to_owned)
                    .collect(),
                rust_failures: observed.rust_test_failures,
                log_ref: None,
            },
        );
    }
    outcome
}

async fn exact_source(root: &Path, expected: &str) -> bool {
    crate::native_effects::observe_result_checkout(root.to_owned())
        .await
        .is_ok_and(|(digest, _)| digest == expected)
}

async fn source_sandbox(root: &Path) -> Option<crate::native_command_sandbox::Sandbox> {
    use crate::native_command_live::ignored_directories;
    use crate::native_command_sandbox::{Profile, Sandbox};
    let root = root.to_owned();
    tokio::task::spawn_blocking(move || {
        let writable = ignored_directories(&root)?;
        let env = crate::tool_path::environment()
            .into_iter()
            .filter(|(key, _)| {
                matches!(
                    key.to_str(),
                    Some(
                        "HOME"
                            | "CARGO_HOME"
                            | "RUSTUP_HOME"
                            | "PATH"
                            | "XDG_CONFIG_HOME"
                            | "XDG_STATE_HOME"
                            | "XDG_DATA_HOME"
                            | "XDG_CACHE_HOME"
                    )
                )
            })
            .collect();
        let mut sandbox =
            Sandbox::with_environment(&root, Profile::ReadOnly, &writable, &[], false, env)?;
        let target = sandbox.scratch().join("target");
        sandbox.set_environment("CARGO_TARGET_DIR", target.into_os_string());
        Ok::<_, std::io::Error>(sandbox)
    })
    .await
    .ok()?
    .ok()
}

pub(crate) async fn run(
    root: PathBuf,
    state_root: PathBuf,
    request: ReleaseRun,
) -> Result<ObservedRelease, &'static str> {
    if !matches!(request.channel.as_str(), "dev" | "release") || !sha256(&request.source_digest) {
        return Err("release_input_identity_invalid");
    }
    let root = root
        .canonicalize()
        .map_err(|_| "release_source_unavailable")?;
    let scratch = Scratch::create(&root)?;
    let runner = scratch.file("cortex-xtask");
    let peer = scratch.file("native-fake-engine");
    let candidate = scratch.file("candidate.deb");
    let prior = scratch.file("prior.deb");
    pinned(&root, &request.runner, &runner, true)?;
    pinned(&root, &request.fake_peer, &peer, true)?;
    pinned(&root, &request.prior_archive, &prior, false)?;
    let evidence = scratch.file("installed");
    let mut gates = BTreeMap::new();
    let mut gate_diagnostics = BTreeMap::new();
    let mut source_valid = exact_source(&root, &request.source_digest).await;
    let sandbox = if source_valid {
        source_sandbox(&root).await
    } else {
        None
    };
    for (name, args) in SOURCE_GATES {
        let result = if let Some(sandbox) = sandbox.as_ref().filter(|_| source_valid) {
            let argv = std::iter::once(runner.to_string_lossy().into_owned())
                .chain(args.iter().map(|word| (*word).to_owned()))
                .collect::<Vec<_>>();
            let result = match sandbox.command(&argv) {
                Ok(command) => {
                    outcome(
                        Command::from(command),
                        Duration::from_secs(if name == "no_paid_suite" { 14_400 } else { 180 }),
                        name,
                        &mut gate_diagnostics,
                    )
                    .await
                }
                Err(_) => GateOutcome::Incomplete,
            };
            source_valid = exact_source(&root, &request.source_digest).await;
            if source_valid {
                result
            } else {
                gate_diagnostics.remove(name);
                GateOutcome::Incomplete
            }
        } else if source_valid {
            GateOutcome::Incomplete
        } else {
            GateOutcome::NotRun
        };
        gates.insert(name.to_owned(), result);
    }
    let mut archive_sha256 = None;
    let mut archive_path = None;
    let build = if source_valid
        && gates
            .values()
            .all(|gate| matches!(gate, GateOutcome::Passed))
    {
        let build_root = scratch.file("build");
        let manifest = scratch.file("verified-source.json");
        let verified = crate::native_effects::observe_release_inputs(root.clone())
            .await
            .ok()
            .filter(|(digest, _)| digest == &request.source_digest)
            .and_then(|(_, files)| serde_json::to_vec(&files).ok())
            .is_some_and(|bytes| {
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&manifest)
                    .and_then(|mut file| file.write_all(&bytes))
                    .is_ok()
            });
        let mut command = Command::new(&runner);
        with_environment(&mut command, &scratch);
        command
            .current_dir(&root)
            .arg("build-deb")
            .args(["--engine", "docker", "--jobs", "2", "--keep-builds", "0"])
            .arg("--root")
            .arg(&root)
            .arg("--output-root")
            .arg(&build_root)
            .arg("--verified-source-inputs")
            .arg(&manifest);
        if request.channel == "release" {
            command.arg("--local-release");
        }
        let result = if verified {
            outcome(
                command,
                Duration::from_secs(20 * 3600),
                BUILD,
                &mut gate_diagnostics,
            )
            .await
        } else {
            GateOutcome::Incomplete
        };
        if matches!(result, GateOutcome::Passed)
            && exact_source(&root, &request.source_digest).await
        {
            archive_sha256 = produced_archive(&build_root)
                .and_then(|path| copy_input(&root, &path, None, &candidate, false))
                .ok()
                .filter(|sha| *sha != request.prior_archive.sha256);
        }
        match result {
            GateOutcome::Passed if archive_sha256.is_none() => GateOutcome::Incomplete,
            result => result,
        }
    } else {
        GateOutcome::NotRun
    };
    gates.insert(BUILD.to_owned(), build);
    let installed = if let Some(sha) = &archive_sha256 {
        let mut command = Command::new(&runner);
        with_environment(&mut command, &scratch);
        command
            .current_dir(&scratch.0)
            .arg("installed-gate")
            .args(["--display", "both", "--channel"])
            .arg(&request.channel)
            .arg("--root")
            .arg(&root)
            .arg("--archive")
            .arg(&candidate)
            .arg("--prior-archive")
            .arg(prior)
            .arg("--native-engine")
            .arg(peer)
            .arg("--evidence")
            .arg(&evidence);
        let result = outcome(
            command,
            Duration::from_secs(7200),
            INSTALLED,
            &mut gate_diagnostics,
        )
        .await;
        match result {
            GateOutcome::Passed
                if installed_acceptance(&evidence.join("result.json"), &request, sha)
                    && exact_source(&root, &request.source_digest).await =>
            {
                archive_path = retain_archive(&root, &state_root, &candidate, sha).ok();
                if archive_path.is_some() {
                    GateOutcome::Passed
                } else {
                    GateOutcome::Incomplete
                }
            }
            GateOutcome::Passed => GateOutcome::Incomplete,
            result => result,
        }
    } else {
        GateOutcome::NotRun
    };
    gates.insert(INSTALLED.to_owned(), installed);
    let installed_cases = if archive_path.is_some() {
        INSTALLED_CASES.map(str::to_owned).to_vec()
    } else {
        Vec::new()
    };
    let failure_log = if state_root.starts_with(&root) {
        None
    } else {
        gate_diagnostics.get_mut("no_paid_suite")
            .and_then(|diagnostic| crate::release_failure_log::retain(&state_root, diagnostic).ok())
    };
    Ok(ObservedRelease {
        source_digest: request.source_digest,
        archive_sha256,
        archive_path,
        prior_sha256: request.prior_archive.sha256,
        runner_sha256: request.runner.sha256,
        fake_peer_sha256: request.fake_peer.sha256,
        installed_cases,
        gates,
        gate_diagnostics,
        failure_log,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    #[ignore = "requires an already stamped disposable source with installed test dependencies and a pinned xtask"]
    async fn real_xtask_source_boundary_preflight() {
        let root = PathBuf::from(std::env::var_os("CORTEX_RELEASE_PREFLIGHT_ROOT").unwrap());
        let tool = PathBuf::from(std::env::var_os("CORTEX_RELEASE_PREFLIGHT_XTASK").unwrap());
        let sandbox = source_sandbox(&root).await.unwrap();
        for arguments in [
            &["package", "check"][..],
            &["test-fast", "--only", "paseo-activation"][..],
        ] {
            let argv = std::iter::once(tool.to_string_lossy().into_owned())
                .chain(arguments.iter().map(|arg| (*arg).to_owned()))
                .collect::<Vec<_>>();
            let command = Command::from(sandbox.command(&argv).unwrap());
            let (_stop, cancel) = tokio::sync::watch::channel(false);
            let output = crate::native_effects::capture_limited(
                command,
                Duration::from_secs(190),
                cancel,
                1024 * 1024,
                false,
            )
            .await
            .unwrap();
            assert!(
                output.complete && output.code == Some(0),
                "{arguments:?}: exit {:?}\n{}\n{}",
                output.code,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    #[tokio::test]
    async fn command_failure_retains_only_bounded_stage_records() {
        let mut command = Command::new("/bin/sh");
        command.args([
            "-c",
            "printf 'private fixture text\ntest-fast: step=7 stage=ui exit=2\n' >&2; exit 2",
        ]);
        let mut diagnostics = BTreeMap::new();
        assert_eq!(
            outcome(
                command,
                Duration::from_secs(10),
                "no_paid_suite",
                &mut diagnostics
            )
            .await,
            GateOutcome::Failed,
        );
        let observed = &diagnostics["no_paid_suite"];
        assert_eq!(observed.exit_code, Some(2));
        assert_eq!(
            observed.test_fast_failures,
            ["test-fast: step=7 stage=ui exit=2"]
        );
    }

    fn write_executable(path: &Path, data: &str) -> PinnedPath {
        fs::write(path, data).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        PinnedPath {
            path: path.to_owned(),
            sha256: format!("{:x}", Sha256::digest(data.as_bytes())),
        }
    }

    /// The fake pinned developer tool is only a no-Docker subprocess fixture.
    /// It exercises actual launch and output handling for every fixed command.
    fn fixture_runner() -> &'static str {
        r#"#!/bin/sh
set -eu
case "$*" in
  'package check'|'check-generated'|'check-pins'|'test-fast') exit 0 ;;
esac
action=$1
shift
while [ "$#" -gt 0 ]; do
  case "$1" in
    --local-release) local=yes; shift ;;
    --output-root) out=$2; shift 2 ;;
    --archive) archive=$2; shift 2 ;;
    --prior-archive) prior=$2; shift 2 ;;
    --native-engine) peer=$2; shift 2 ;;
    --evidence) evidence=$2; shift 2 ;;
    --channel) channel=$2; shift 2 ;;
    --display) [ "$2" = both ]; shift 2 ;;
    --verified-source-inputs) test -s "$2"; shift 2 ;;
    --root|--keep-builds|--jobs|--engine) shift 2 ;;
    *) exit 10 ;;
  esac
done
if [ "$action" = build-deb ]; then
    [ "${local:-}" = yes ]
    mkdir -p "$out/build-12345678/artifacts"
    printf 'fresh candidate' > "$out/build-12345678/artifacts/test.deb"
    exit 0
fi
[ "$action" = installed-gate ] && [ "$channel" = release ]
mkdir "$evidence"
hash() { sha256sum "$1" | cut -f1 -d' '; }
cat > "$evidence/result.json" <<JSON
{"accepted":true,"channel":"release","package":"cortex-workspace","archive_sha256":"$(hash "$archive")",
"prior_sha256":"$(hash "$prior")","native_engine_sha256":"$(hash "$peer")","harness_sha256":{"cortex-xtask":"$(hash "$0")"},
"scenarios":[{"backend":"x11","mode":"clean","exit_code":0},{"backend":"x11","mode":"upgrade","exit_code":0},
{"backend":"wayland","mode":"clean","exit_code":0},{"backend":"wayland","mode":"upgrade","exit_code":0}]}
JSON
"#
    }

    #[tokio::test]
    async fn exact_source_launch_builds_and_binds_the_retained_archive() {
        use std::process::Command;
        let fixture = Scratch::create(Path::new("/nonexistent")).unwrap();
        let root = fixture.file("repo");
        let state = fixture.file("state");
        fs::create_dir(&root).unwrap();
        let status = Command::new("/usr/bin/git")
            .args(["init", "--quiet"])
            .current_dir(&root)
            .status()
            .unwrap();
        assert!(status.success());
        fs::write(root.join("source.txt"), "exact source").unwrap();
        let (digest, _) = crate::native_effects::observe_result_checkout(root.clone())
            .await
            .unwrap();
        let request = ReleaseRun {
            source_digest: digest,
            channel: "release".into(),
            runner: write_executable(&fixture.file("fixture-runner"), fixture_runner()),
            fake_peer: write_executable(&fixture.file("fixture-peer"), "#!/bin/sh\nexit 0\n"),
            prior_archive: write_executable(&fixture.file("exact-prior"), "prior"),
        };
        let outcome = run(root.clone(), state.clone(), request.clone())
            .await
            .unwrap();
        if crate::native_sandbox::abi() == 0 {
            assert_eq!(outcome.gates["package_stamp"], GateOutcome::Incomplete);
            assert!(outcome.archive_path.is_none());
            return;
        }
        assert_eq!(outcome.gates.len(), 6);
        assert!(
            outcome
                .gates
                .values()
                .all(|gate| *gate == GateOutcome::Passed),
            "{:?}",
            outcome.gates
        );
        assert_eq!(outcome.installed_cases, INSTALLED_CASES);
        assert_eq!(
            outcome.archive_sha256.as_deref(),
            Some(format!("{:x}", Sha256::digest(b"fresh candidate")).as_str())
        );
        let artifact = outcome.archive_path.unwrap();
        assert!(artifact.starts_with(&state));
        assert_eq!(fs::read(artifact).unwrap(), b"fresh candidate");

        fs::write(root.join("source.txt"), "different source").unwrap();
        let stale = run(root, state, request).await.unwrap();
        assert!(stale.archive_path.is_none());
        assert!(
            stale
                .gates
                .values()
                .all(|gate| *gate == GateOutcome::NotRun)
        );
    }

    #[test]
    fn archived_evidence_must_have_all_four_unique_cases_on_exact_identity() {
        use serde_json::json;
        let scratch = Scratch::create(Path::new("/nonexistent")).unwrap();
        let report = scratch.file("result.json");
        let request = ReleaseRun {
            source_digest: "a".repeat(64),
            channel: "dev".into(),
            runner: PinnedPath {
                path: PathBuf::new(),
                sha256: "b".repeat(64),
            },
            fake_peer: PinnedPath {
                path: PathBuf::new(),
                sha256: "c".repeat(64),
            },
            prior_archive: PinnedPath {
                path: PathBuf::new(),
                sha256: "d".repeat(64),
            },
        };
        let archive = "e".repeat(64);
        let good = json!({"accepted":true,"channel":"dev","package":"cortex-workspace-dev",
        "archive_sha256":archive,"prior_sha256":request.prior_archive.sha256,
        "native_engine_sha256":request.fake_peer.sha256,"harness_sha256":{"cortex-xtask":request.runner.sha256},
        "scenarios":INSTALLED_CASES.map(|case| {
            let (backend, mode) = case.split_once('-').unwrap();
            json!({"backend":backend,"mode":mode,"exit_code":0})
        })});
        let check = |val: &Value| {
            fs::write(&report, val.to_string()).unwrap();
            installed_acceptance(&report, &request, &archive)
        };
        assert!(check(&good));
        let mut bad = good.clone();
        bad["scenarios"][0] = bad["scenarios"][1].clone();
        assert!(!check(&bad));
        let mut bad = good.clone();
        bad["archive_sha256"] = json!("f".repeat(64));
        assert!(!check(&bad));
        let mut bad = good.clone();
        bad["scenarios"].as_array_mut().unwrap().pop();
        assert!(!check(&bad));
        bad = good.clone();
        bad["scenarios"][0]["exit_code"] = json!(1);
        assert!(!check(&bad));
    }
}
