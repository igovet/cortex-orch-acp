//! Installed Git argv only. Inspection overrides filters per command; writes retain hooks.
use super::{
    files::revision,
    integration::GitHubRepository,
    native::*,
    settings::{self, Lock},
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};
fn accepted_commit_source<'a>(record: &'a Value, workspace: Option<&str>) -> Option<&'a Value> {
    let source = &record["acceptance"]["commitSource"];
    (record["status"] == "ready_to_merge"
        && match workspace {
            Some(id) => source["checkoutId"] == id,
            None => source["checkoutId"].is_null() && record["checkout"]["kind"].as_str().unwrap_or("main") == "main",
        }
        && record["archive"].is_null()
        && record["purged"] != true
        && record["acceptance"]["committedDigest"].is_null()
        && source.is_object())
    .then_some(source)
}

pub(super) mod listing;
#[cfg(test)]
mod pull_tests;
mod snapshot_reuse;
const MAX_DIFF: usize = 400000;
const MAX_TREE: usize = 20000;
const MAX_UNTRACKED: usize = 2000;
#[derive(Clone)]
pub struct Git {
    configs: BTreeMap<PathBuf, Vec<String>>,
    runtime_config: Option<crate::Config>,
    local_only: bool,
    /// An owner read's Git: each command runs until it completes, never `git_timeout`.
    owner_read: bool,
    background_fetch: bool,
}

/// Cancel Git's transport helpers as well as Git itself when a background read of
/// the remote times out, overflows or loses its caller.
struct FetchGroup(Option<i32>);
impl Drop for FetchGroup {
    fn drop(&mut self) {
        if let Some(pid) = self.0.take() {
            unsafe { libc::kill(-pid, libc::SIGKILL) };
        }
    }
}

struct Output {
    bytes: Vec<u8>,
    ok: bool,
    text: String,
    error: String,
}
/// Git configuration (including remote URL rewrites) must agree between
/// inspection and mutation. Do not substitute Dev's Cortex config for Git's
/// user config. Only explicit network commands get desktop auth endpoints.
async fn git_user_environment(
    cmd: &mut Command,
    remote_operation: bool,
    read: impl Fn(&str) -> Option<std::ffi::OsString>,
) {
    let mut keep = |key| match read(key) {
        Some(value) => {
            cmd.env(key, value);
        }
        None => {
            cmd.env_remove(key);
        }
    };
    keep("HOME");
    keep("XDG_CONFIG_HOME");
    if !remote_operation {
        return;
    }
    for key in [
        "XDG_CACHE_HOME",
        "XDG_DATA_HOME",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
        "GH_CONFIG_DIR",
    ] {
        keep(key);
    }
    let uid = unsafe { libc::geteuid() };
    let runtime = read("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{uid}")));
    if let Some(socket) = git_ssh_socket(read("SSH_AUTH_SOCK").map(PathBuf::from), &runtime, uid).await {
        cmd.env("SSH_AUTH_SOCK", socket);
    } else {
        cmd.env_remove("SSH_AUTH_SOCK");
    }
}

async fn git_ssh_socket(inherited: Option<PathBuf>, runtime: &Path, uid: u32) -> Option<PathBuf> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let candidates = inherited
        .into_iter()
        .chain(
            ["ssh-agent.socket", "openssh_agent", "keyring/ssh", "gcr/ssh", "gnupg/S.gpg-agent.ssh"]
                .map(|name| runtime.join(name)),
        );
    for path in candidates {
        if !path.is_absolute()
            || !fs::metadata(&path).is_ok_and(|m| m.file_type().is_socket() && m.uid() == uid)
        {
            continue;
        }
        // A stopped agent can leave a valid-looking socket inode. Check the
        // endpoint before launching Git, without sending it any agent request.
        if tokio::time::timeout(Duration::from_millis(100), tokio::net::UnixStream::connect(&path))
            .await
            .is_ok_and(|result| result.is_ok())
        {
            return Some(path);
        }
    }
    None
}

fn too_large() -> Refused {
    refuse(
        "git_output_too_large",
        "Git output exceeds the bounded inspection limit.",
    )
}
const REFUSED: &str = "Git refused this operation. Inspect the checkout in Git; no automatic retry was made.";

/// Remote and hook output is untrusted. Only disclose selected diagnostic lines,
// after removing terminal controls and common credential forms.
pub(super) fn sanitize_git_reason(stderr: &str, stdout: &str) -> Option<String> {
    use regex::Regex;
    let ansi = Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07]*(?:\x07|\x1b\\)").unwrap();
    let userinfo = Regex::new(r"([A-Za-z][A-Za-z0-9+.-]*://)[^\s/@]+@").unwrap();
    let secrets = Regex::new(r"(?i)gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|glpat-[A-Za-z0-9_-]{20,}|bearer\s+\S+|(?:token|password|secret|key)=\S+|[A-Za-z0-9+/=_-]{32,}").unwrap();
    let input = format!("{stderr}\n{stdout}");
    let clean = ansi.replace_all(&input, "");
    let clean: String = clean.chars().filter(|c| !c.is_control() || *c == '\n' || *c == '\t').collect();
    let mut lines = Vec::new();
    let mut omitted = false;
    for line in clean.lines() {
        let line = line.trim_start();
        if !["error:", "fatal:", "hint:", "remote:", "!"].iter().any(|prefix| line.starts_with(prefix)) {
            continue;
        }
        if lines.len() == 12 { omitted = true; break; }
        let line = userinfo.replace_all(line, "${1}***@");
        lines.push(secrets.replace_all(&line, "[redacted]").into_owned());
    }
    if lines.is_empty() { return None; }
    let joined = lines.join("\n");
    let mut result: String = joined.chars().take(799).collect();
    if omitted || joined.chars().count() > 800 {
        result.push('…');
    } else if joined.chars().count() == 800 {
        result = joined;
    }
    Some(result)
}
#[cfg(test)]
#[test]
fn git_reason_redacts_and_bounds_output() {
    let token = format!("ghp_{}", "a".repeat(25));
    let input = format!("remote: rejected {token} https://user:pass@example.com/repo\n{}", "hint: more\n".repeat(20));
    let reason = sanitize_git_reason(&input, "").unwrap();
    assert!(!reason.contains(&token));
    assert!(!reason.contains("user:pass"));
    assert!(reason.contains("https://***@example.com"));
    assert!(reason.ends_with('…'));
    assert!(reason.chars().count() <= 800);
    let long = sanitize_git_reason(&format!("error: {}", "short ".repeat(300)), "").unwrap();
    assert_eq!(long.chars().count(), 800);
    assert!(long.ends_with('…'));
    assert_eq!(sanitize_git_reason("untrusted arbitrary line", ""), None);
}

/// The generic refusal plus, for commands that cannot run hooks or reach a remote, a secret-free
/// summary of Git's own first error line (`git <verb>: <line>`). Commands that run hooks or talk
/// to a remote keep the bare text, because their output is not Git's alone.
pub(super) fn refused_message(verb: &str, stderr: &str) -> String {
    if matches!(
        verb,
        "commit" | "merge" | "rebase" | "revert" | "cherry-pick" | "am" | "push" | "pull" | "fetch" | "clone" | "checkout" | "switch" | "reset" | "stash"
    ) {
        return REFUSED.to_owned();
    }
    let line = stderr
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("hint:"))
        .unwrap_or("");
    let cleaned = line
        .split_whitespace()
        .map(|w| {
            if w.contains("://") || w.contains('@') || w.to_ascii_lowercase().contains("token") {
                "<redacted>"
            } else {
                w
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let cleaned: String = cleaned.chars().filter(|c| !c.is_control()).take(200).collect();
    if cleaned.is_empty() {
        REFUSED.to_owned()
    } else {
        format!("{REFUSED} (git {verb}: {cleaned})")
    }
}
/// Why Git refused a command, from its own (C locale) error text, as a code and what to do next. Only the
/// classification leaves this function: stderr can name remote URLs, hook output or credentials.
pub(super) fn failure(verb: &str, stderr: &str) -> Refused {
    // Only the network commands are classified. Every other command keeps `git_failed`, which
    // callers such as the squash integration rely on to restore the index after a refused merge
    // or commit, and whose output (a hook's, say) can contain any of the words below.
    if !matches!(verb, "push" | "pull" | "fetch") {
        return refuse("git_failed", refused_message(verb, stderr));
    }
    let e = stderr.to_ascii_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| e.contains(n));
    let nothing = match verb {
        "push" => " Nothing was pushed.",
        "pull" => " Nothing was pulled.",
        "fetch" => " Nothing was fetched.",
        _ => " Nothing changed.",
    };
    let next = |why: &str, todo: &str| format!("{why}{nothing} {todo}");
    if has(&[
        "protected branch",
        "gh006",
        "not allowed to push code to protected",
        "not allowed to force push code to a protected",
    ]) {
        return refuse(
            "push_protected_branch",
            format!("The remote protects this branch and refused the push.{nothing} Push to another branch and open a pull request, or ask the repository owner to allow it."),
        );
    }
    if has(&[
        "hook declined",
        "pre-receive hook",
        "pre-push hook",
        "hook rejected",
    ]) {
        return refuse(
            "git_hook_rejected",
            format!("A Git hook rejected this operation.{nothing} Read the hook's message by running the same command in the terminal (Ctrl+J), fix what it reports, then try again."),
        );
    }
    if verb == "push"
        && has(&[
            "(fetch first)",
            "(non-fast-forward)",
            "non-fast-forward",
            "tip of your current branch is behind",
        ])
    {
        return refuse(
            "push_not_fast_forward",
            next("The remote branch has commits this checkout does not have, so the push would not be a fast-forward.", "Fetch, then choose Pull… to merge the remote commits (or do it in the terminal, Ctrl+J), and push again. Cortex never force-pushes."),
        );
    }
    if verb == "pull"
        && has(&[
            "you have unstaged changes",
            "your index contains uncommitted changes",
            "would be overwritten by merge",
            "would be overwritten by checkout",
            "untracked working tree files would be",
        ])
    {
        return refuse(
            "dirty_checkout",
            next(
                "Pulling would overwrite files in this checkout that are not committed.",
                "Commit them, or move them out of the way, then pull again. Cortex does not stash.",
            ),
        );
    }
    if has(&[
        "not possible to fast-forward",
        "diverging branches",
        "have diverged",
        "need to specify how to reconcile",
    ]) {
        return refuse(
            "pull_not_fast_forward",
            next(
                "The local and remote histories diverged, so Git cannot fast-forward this branch.",
                "Choose Pull… to merge the remote commits, then push.",
            ),
        );
    }
    if has(&[
        "no tracking information",
        "has no upstream branch",
        "no upstream configured",
        "no such ref was fetched",
    ]) {
        return refuse(
            "upstream_required",
            next("This branch has no upstream.", "Set one in the terminal (git push -u <remote> <branch> or git branch --set-upstream-to), then try again."),
        );
    }
    if !has(&["does not appear to be a git repository"]) && has(&[
        "permission denied",
        "publickey",
        "could not read from remote repository",
        "authentication failed",
        "permission denied (publickey",
        "could not read username",
        "could not read password",
        "terminal prompts disabled",
        "invalid username or password",
        "the requested url returned error: 403",
        "the requested url returned error: 401",
        "permission to ",
    ]) {
        return refuse(
            "git_auth_failed",
            next("The remote did not accept this machine's credentials.", "Check your Git login or SSH key for this remote in the terminal (Ctrl+J), then try again."),
        );
    }
    if has(&[
        "could not resolve host",
        "connection refused",
        "connection timed out",
        "network is unreachable",
        "unable to access",
        "does not appear to be a git repository",
        "repository not found",
        "failed to connect",
    ]) {
        return refuse(
            "remote_unreachable",
            next(
                "The remote could not be reached or does not exist.",
                "Check the network and the remote's address in Git settings, then try again.",
            ),
        );
    }
    refuse(
        "git_failed",
        refused_message(verb, stderr),
    )
}
/// A pull or another merge or rebase is stopped in the checkout.
const OPERATION_OPEN: &str = "A merge or rebase is stopped in this checkout. Continue or abort it first; nothing was pulled.";
const NO_OPERATION: &str =
    "No merge or rebase is in progress in this checkout. Refresh Git status.";
/// A merge or rebase that stopped at conflicts, as the owner reads it.
fn stopped_at(operation: &Value) -> Refused {
    let n = operation["conflicts"].as_array().map_or(0, Vec::len);
    let kind = if operation["kind"] == "rebase" {
        "rebase"
    } else {
        "merge"
    };
    refuse(
        "pull_conflict",
        format!("The {kind} stopped at {n} conflicting file{}. Nothing was stashed or reset. Resolve {}, mark {} resolved and Continue, or Abort to return to where the checkout was before the pull.", if n == 1 { "" } else { "s" }, if n == 1 { "it" } else { "them" }, if n == 1 { "it" } else { "them" }),
    )
}
fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| v.to_string()).collect()
}
/// The `git` executable, resolved once from this process's `PATH`. Every Git command
/// clears its environment and sets `PATH` again; with a bare program name Rust's
/// standard library then cannot use `posix_spawn` and forks the whole service instead.
/// A multi-gigabyte service with dozens of threads took ~70 ms per fork, one at a time,
/// so a task's file inspection outran its deadline. An absolute path keeps the fast
/// spawn. When no `git` is found the bare name is kept and the spawn reports it missing.
pub(crate) fn git_program() -> &'static std::ffi::OsStr {
    static GIT: std::sync::OnceLock<std::ffi::OsString> = std::sync::OnceLock::new();
    GIT.get_or_init(|| {
        use std::os::unix::fs::PermissionsExt;
        std::env::var_os("PATH")
            .iter()
            .flat_map(std::env::split_paths)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join("git"))
            .find(|candidate| {
                fs::metadata(candidate)
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            })
            .map(std::ffi::OsString::from)
            .unwrap_or_else(|| "git".into())
    })
}
impl Git {
    pub fn new() -> Self {
        Self {
            configs: BTreeMap::new(),
            runtime_config: None,
            local_only: false,
            owner_read: false,
            background_fetch: false,
        }
    }
    pub fn for_service(config: &crate::Config) -> Self {
        Self {
            configs: BTreeMap::new(),
            runtime_config: Some(config.clone()),
            local_only: false,
            owner_read: false,
            background_fetch: false,
        }
    }
    /// The Git of an owner read (`machine::owner_read`): a slow repository is waited for,
    /// so its commands have no time limit. Their output bounds still apply.
    pub(crate) fn owner_read(mut self) -> Self {
        self.owner_read = true;
        self
    }
    /// Drafts inspect only local objects. In a partial clone a missing object
    /// must not trigger an implicit fetch (including a configured helper).
    pub(super) fn local_draft(mut self) -> Self {
        self.local_only = true;
        self
    }
    /// `None` when stdout exceeds `limit`; the child is killed as soon as that is known.
    async fn raw_bounded(
        &self,
        path: &Path,
        argv: &[String],
        input: Option<Vec<u8>>,
        limit: usize,
    ) -> Result<Option<Output>> {
        let mut cmd = Command::new(git_program());
        cmd.env_clear();
        for key in [
            "HOME",
            "PATH",
            "LANG",
            "LC_ALL",
            "XDG_CONFIG_HOME",
            "XDG_STATE_HOME",
            "XDG_CACHE_HOME",
            "XDG_RUNTIME_DIR",
        ] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        if let Some(config) = &self.runtime_config {
            crate::launch::runtime_environment(&mut cmd, config)?;
        }
        git_user_environment(
            &mut cmd,
            !self.local_only
                && argv.first().is_some_and(|verb| matches!(verb.as_str(), "push" | "pull" | "fetch")),
            |key| std::env::var_os(key),
        ).await;
        if self.local_only {
            cmd.env("GIT_NO_LAZY_FETCH", "1").env("GIT_ALLOW_PROTOCOL", "");
        }
        if self.background_fetch {
            cmd.process_group(0)
                .env("GIT_ASKPASS", "/bin/false")
                .env("SSH_ASKPASS", "/bin/false")
                .env("SSH_ASKPASS_REQUIRE", "never")
                .env("GCM_INTERACTIVE", "never")
                .env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes")
                .env("GIT_ALLOW_PROTOCOL", "file:http:https:ssh")
                .args(["-c", "core.hooksPath=/dev/null", "-c", "credential.interactive=false"]);
        }
        cmd.args(["-c", "core.quotepath=false", "-c", "color.ui=false"])
            .args(argv)
            .current_dir(path)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("LC_ALL", "C")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_COMMON_DIR")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|e| {
            // A missing working directory fails the spawn with the same NotFound as a missing
            // `git`; only the latter means Git is not installed.
            if e.kind() == std::io::ErrorKind::NotFound && !path.is_dir() {
                refuse(
                    "checkout_missing",
                    "This checkout folder no longer exists. Prune it in Git (git worktree prune).",
                )
            } else if e.kind() == std::io::ErrorKind::NotFound {
                refuse("git_unavailable", "Git is not installed on this machine.")
            } else {
                e.into()
            }
        })?;
        let mut group = FetchGroup(if self.background_fetch {
            child.id().and_then(|id| i32::try_from(id).ok())
        } else {
            None
        });
        let mut stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        // Each stream stops at its own bound and the first overflow ends the read at once:
        // waiting on a child that is blocked writing into a pipe nobody drains any more
        // only ends in the timeout below.
        async fn bounded<R: tokio::io::AsyncRead + Unpin>(
            reader: R,
            limit: usize,
        ) -> std::result::Result<Vec<u8>, Option<std::io::Error>> {
            let mut data = Vec::new();
            reader
                .take(limit as u64 + 1)
                .read_to_end(&mut data)
                .await
                .map_err(Some)?;
            if data.len() > limit {
                return Err(None);
            }
            Ok(data)
        }
        let writer = tokio::spawn(async move {
            if let Some(bytes) = input {
                stdin.write_all(&bytes).await?;
            }
            stdin.shutdown().await
        });
        let run = async {
            let read = tokio::try_join!(bounded(stdout, limit), bounded(stderr, 65536));
            #[cfg(test)]
            snapshot_reuse::record(path, argv, read.as_ref().map_or(limit + 1, |r| r.0.len()));
            let (out, err) = match read {
                Ok(read) => read,
                Err(problem) => {
                    drop(group);
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                    writer.abort();
                    return match problem {
                        Some(error) => Err(error.into()),
                        None => Ok(None),
                    };
                }
            };
            let status = child.wait().await?;
            let _ = group.0.take();
            writer
                .await
                .map_err(|_| refuse("git_failed", "Git input could not be written."))??;
            Ok(Some(Output {
                ok: status.success(),
                text: String::from_utf8_lossy(&out).into_owned(),
                bytes: out,
                error: String::from_utf8_lossy(&err).into_owned(),
            }))
        };
        if self.owner_read {
            return run.await;
        }
        tokio::time::timeout(Duration::from_secs(25),run).await.map_err(|_| {
            let message = if argv.iter().any(|arg| matches!(arg.as_str(), "push" | "pull" | "fetch")) {
                "Network timed out. A write may have completed; inspect before retrying."
            } else {
                "Git did not answer in time; a write may have completed. Inspect before retrying."
            };
            refuse("git_timeout", message)
        })?
    }
    async fn raw(&self, path: &Path, argv: &[String], input: Option<Vec<u8>>) -> Result<Output> {
        self.raw_bounded(path, argv, input, workspace_protocol::FRAME_BYTES)
            .await?
            .ok_or_else(too_large)
    }
    async fn run(
        &mut self,
        path: &Path,
        argv: Vec<String>,
        check: bool,
        input: Option<Vec<u8>>,
    ) -> Result<Output> {
        self.run_bounded(path, argv, check, input, workspace_protocol::FRAME_BYTES)
            .await?
            .ok_or_else(too_large)
    }
    async fn run_bounded(
        &mut self,
        path: &Path,
        argv: Vec<String>,
        check: bool,
        input: Option<Vec<u8>>,
        limit: usize,
    ) -> Result<Option<Output>> {
        let changes = snapshot_reuse::mutating(&argv);
        let porcelain_push = argv.first().is_some_and(|s| s == "push")
            && argv.iter().any(|s| s == "--porcelain");
        let verb = argv.first().cloned().unwrap_or_default();
        let full = self.prepared(path, argv).await?;
        let found = self.raw_bounded(path, &full, input, limit).await;
        if changes {
            // Whatever the outcome, a Git-changing command ends every reused snapshot.
            snapshot_reuse::invalidate();
        }
        let Some(out) = found? else {
            return Ok(None);
        };
        if check && !out.ok {
            // Porcelain push puts the per-ref rejection reason on stdout, not stderr.
            // Neither stream is returned: both can contain remote or hook secrets.
            let diagnostic = if porcelain_push {
                format!("{}\n{}", out.error, out.text)
            } else {
                out.error.clone()
            };
            let mut refused = failure(&verb, &diagnostic);
            if verb == "push" {
                let reason = sanitize_git_reason(&out.error, &out.text)
                    .unwrap_or_else(|| "Git returned no disclosable diagnostic.".to_owned());
                refused.message = format!("{}\nReason: {}", refused.message, reason);
            }
            return Err(refused);
        }
        Ok(Some(out))
    }
    /// The complete argv of one command: inspection commands carry the per-repository
    /// overrides that disable hooks, file monitors and every configured filter driver.
    async fn prepared(&mut self, path: &Path, argv: Vec<String>) -> Result<Vec<String>> {
        let verb = argv.first().map(String::as_str).unwrap_or("");
        let read = matches!(
            verb,
            "status"
                | "diff"
                | "log"
                | "show"
                | "ls-files"
                | "check-attr"
                | "check-ignore"
                | "rev-list"
        );
        let mut full = Vec::new();
        if read {
            if !self.configs.contains_key(path) {
                let found = self
                    .raw(
                        path,
                        &args(&[
                            "config",
                            "--null",
                            "--name-only",
                            "--get-regexp",
                            r"^filter\.",
                        ]),
                        None,
                    )
                    .await?;
                if !found.ok && !found.error.is_empty() {
                    return Err(refuse(
                        "git_failed",
                        "Git filter settings could not be inspected.",
                    ));
                }
                let drivers: BTreeSet<_> = found
                    .text
                    .split('\0')
                    .filter_map(|s| s.rsplit_once('.').map(|(k, _)| k))
                    .collect();
                let mut config = args(&[
                    "-c",
                    "core.hooksPath=/dev/null",
                    "-c",
                    "core.fsmonitor=false",
                    "-c",
                    "core.untrackedCache=false",
                ]);
                for driver in drivers {
                    for (key, value) in [
                        ("clean", ""),
                        ("smudge", ""),
                        ("process", ""),
                        ("required", "false"),
                    ] {
                        config.extend(["-c".to_owned(), format!("{driver}.{key}={value}")]);
                    }
                }
                self.configs.insert(path.to_path_buf(), config);
            }
            full.extend(self.configs[path].clone());
        }
        if verb == "push" && argv.get(1).is_some_and(|arg| arg == "--porcelain") {
            // The receipt names the URL Git selected, not an HTTP redirect target.
            full.extend(args(&["-c", "http.followRedirects=false"]));
        }
        full.push(verb.to_owned());
        if matches!(verb, "diff" | "log" | "show") {
            full.extend(args(&["--no-ext-diff", "--no-textconv"]));
        }
        full.extend(argv.into_iter().skip(1));
        Ok(full)
    }
    pub(super) async fn out(&mut self, path: &Path, a: &[&str]) -> Result<String> {
        Ok(self.run(path, args(a), true, None).await?.text)
    }
    /// Bound each draft read before decoding it. `None` means it was too large.
    pub(super) async fn draft_output(&mut self, path: &Path, a: &[&str]) -> Result<Option<String>> {
        Ok(self.run_bounded(path, args(a), true, None, 256 * 1024).await?.map(|out| out.text))
    }
    pub(super) async fn bytes(&mut self, path: &Path, a: &[&str]) -> Result<Vec<u8>> {
        Ok(self.run(path, args(a), true, None).await?.bytes)
    }
    async fn checked(&mut self, path: &Path, a: Vec<String>) -> Result<()> {
        self.run(path, a, true, None).await?;
        Ok(())
    }
    pub(super) async fn success(&mut self, path: &Path, a: &[&str]) -> Result<bool> {
        Ok(self.run(path, args(a), false, None).await?.ok)
    }
    pub async fn is_repo(&mut self, path: &Path) -> Result<bool> {
        let out = match self
            .run(
                path,
                args(&["rev-parse", "--is-inside-work-tree"]),
                false,
                None,
            )
            .await
        {
            Err(e)
                if e.code == "git_unavailable"
                    && crate::native_effects::no_checkout_marker(path) =>
            {
                return Ok(false);
            }
            result => result?,
        };
        if out.ok {
            return Ok(out.text.trim() == "true");
        }
        if out.error.contains("not a git repository")
            && fs::symlink_metadata(path.join(".git"))
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            Ok(false)
        } else {
            Err(refuse(
                "git_failed",
                "Repository availability could not be confirmed.",
            ))
        }
    }
    /// Whether a repository has any commit to integrate into. A freshly
    /// initialized repository has no branch at all (`HEAD` names an unborn
    /// branch), so no target branch can exist until its first commit.
    pub(super) async fn has_history(&mut self, path: &Path) -> Result<bool> {
        if self
            .success(path, &["rev-parse", "--verify", "--quiet", "HEAD"])
            .await?
        {
            return Ok(true);
        }
        Ok(!self
            .out(
                path,
                &[
                    "for-each-ref",
                    "--count=1",
                    "--format=%(refname)",
                    "refs/heads",
                ],
            )
            .await?
            .trim()
            .is_empty())
    }
    pub(super) async fn trees(&mut self, root: &Path) -> Result<Vec<Value>> {
        let text = self.out(root, &["worktree", "list", "--porcelain", "-z"]).await?;
        Ok(parse_worktrees(&text))
    }

    async fn live_worktree(&mut self, path: &Path, tree: &Value) -> Result<bool> {
        if tree["prunable"] == true || !path.join(".git").exists() {
            return Ok(false);
        }
        let probe = self.run(path, args(&["rev-parse", "--show-toplevel"]), false, None).await;
        match probe {
            Ok(probe) => Ok(probe.ok && probe.text.strip_suffix('\n').map(Path::new) == Some(path)),
            Err(error) if error.code == "checkout_missing" => Ok(false),
            Err(error) => Err(error),
        }
    }
    /// Git lists the primary worktree first, even when the registered project is a linked
    /// worktree. The project's own checkout must have the same identity in reads and actions.
    async fn project_trees(&mut self, root: &Path) -> Result<Vec<Value>> {
        let mut trees = self.trees(root).await?;
        if let Some(position) = trees.iter().position(|tree| {
            tree["path"].as_str().is_some_and(|path| Path::new(path) == root)
        }) {
            trees[..=position].rotate_right(1);
        }
        Ok(trees)
    }
    pub async fn resolve(&mut self, root: &Path, project: &str, wanted: &str) -> Result<PathBuf> {
        use cortex_core::workspace::worktrees;
        if wanted != format!("{project}:main") {
            if let Some(store) = super::context::open(root, cortex_core::OpenMode::LiveReadOnly)? {
                let owned = store.read(|db| {
                    let Some(task) = worktrees::desktop_draft_for_checkout(db, project, wanted)? else { return Ok(None); };
                    let checkout = worktrees::desktop_checkout_on(db, store.key(), project, Some(&task), None)?
                        .and_then(|c| c.worktree).ok_or(cortex_core::CoreError::Refused("worktree_missing"))?;
                    Ok(Some(checkout.path))
                }).map_err(super::context::checkout_unavailable)?;
                if let Some(path) = owned { return Ok(path); }
            }
        }
        if !self.is_repo(root).await? {
            return if wanted == format!("{project}:main") {
                Ok(root.to_path_buf())
            } else {
                Err(refuse(
                    "unknown_checkout",
                    "This folder has no separate Git worktrees.",
                ))
            };
        }
        for (i, t) in self.project_trees(root).await?.iter().enumerate() {
            let path = t["path"].as_str().unwrap_or("");
            if checkout_id(project, path, i == 0) == wanted {
                if i != 0 && !self.live_worktree(Path::new(path), t).await? {
                    return Err(refuse("checkout_missing", "This Git worktree is no longer available."));
                }
                return Ok(PathBuf::from(path));
            }
        }
        Err(refuse(
            "unknown_checkout",
            "That checkout is not part of this project.",
        ))
    }
    pub async fn filters(
        &mut self,
        path: &Path,
        names: &[String],
    ) -> Result<BTreeMap<String, String>> {
        if names.is_empty() {
            return Ok(BTreeMap::new());
        }
        let input = format!("{}\0", names.join("\0")).into_bytes();
        let out = self
            .run(
                path,
                args(&["check-attr", "-z", "--stdin", "filter"]),
                true,
                Some(input),
            )
            .await?;
        Ok(out
            .text
            .split('\0')
            .collect::<Vec<_>>()
            .chunks_exact(3)
            .filter(|p| p[2] != "unspecified" && p[2] != "unset")
            .map(|p| (p[0].to_owned(), p[2].to_owned()))
            .collect())
    }
    /// Which of `paths` (relative to `path`) Git ignores, from one `check-ignore` read.
    /// A tracked file is never reported ignored.
    pub(super) async fn ignored(
        &mut self,
        path: &Path,
        paths: &[String],
    ) -> Result<BTreeSet<String>> {
        if paths.is_empty() {
            return Ok(BTreeSet::new());
        }
        let input = format!("{}\0", paths.join("\0")).into_bytes();
        let out = self
            .run(
                path,
                args(&["check-ignore", "-z", "--stdin"]),
                false,
                Some(input),
            )
            .await?;
        // Exit 1 with nothing on stderr only means that none is ignored.
        if !out.ok && !out.error.is_empty() {
            return Err(refuse(
                "git_failed",
                "Git could not say which files it ignores.",
            ));
        }
        Ok(out
            .text
            .split('\0')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect())
    }
    /// What the snapshot's tree leaves out, without descending into it: every ignored file and
    /// top-most ignored folder, and every untracked folder (also empty ones), as `(path, folder,
    /// ignored)`. `None` when Git's answer is larger than `limit` bytes.
    pub(super) async fn outside_tree(
        &mut self,
        path: &Path,
        limit: usize,
    ) -> Result<Option<Vec<(String, bool, bool)>>> {
        let mut found = Vec::new();
        for ignored in [true, false] {
            let mut a = args(&[
                "ls-files",
                "-z",
                "--others",
                "--exclude-standard",
                "--directory",
            ]);
            if ignored {
                a.push("--ignored".into());
            }
            let Some(out) = self.run_bounded(path, a, true, None, limit).await? else {
                return Ok(None);
            };
            for name in out.text.split('\0').filter(|s| !s.is_empty()) {
                let (name, folder) = match name.strip_suffix('/') {
                    Some(n) => (n, true),
                    None => (name, false),
                };
                // Untracked files are in the tree already; only their folders are added.
                if (ignored || folder) && !name.split('/').any(|p| RESERVED.contains(&p)) {
                    found.push((name.to_owned(), folder, ignored));
                }
            }
        }
        Ok(Some(found))
    }
    async fn listed(&mut self, path: &Path, directories: bool) -> Result<Vec<String>> {
        let mut a = args(&["ls-files", "-z", "--others", "--exclude-standard"]);
        if directories {
            a.extend(args(&["--directory", "--no-empty-directory"]));
        }
        for n in RESERVED {
            a.push(format!("--exclude={n}/"));
        }
        Ok(self
            .run(path, a, true, None)
            .await?
            .text
            .split('\0')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect())
    }
    async fn untracked(&mut self, path: &Path) -> Result<(Vec<String>, BTreeSet<String>)> {
        let names = self.listed(path, false).await?;
        if names.len() <= MAX_UNTRACKED {
            return Ok((names, BTreeSet::new()));
        }
        let folders: BTreeSet<_> = self
            .listed(path, true)
            .await?
            .into_iter()
            .filter_map(|n| n.strip_suffix('/').map(str::to_owned))
            .collect();
        let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut loose = Vec::new();
        for name in names {
            let mut at = 0;
            let owner = name
                .split('/')
                .take(name.split('/').count().saturating_sub(1))
                .find_map(|p| {
                    at += p.len();
                    let prefix = &name[..at];
                    at += 1;
                    if folders.contains(prefix) {
                        Some(prefix.to_owned())
                    } else {
                        None
                    }
                });
            if let Some(owner) = owner {
                groups.entry(owner).or_default().push(name);
            } else {
                loose.push(name);
            }
        }
        let mut collapsed: BTreeSet<_> = groups.keys().cloned().collect();
        let mut room = MAX_UNTRACKED as isize - loose.len() as isize - groups.len() as isize;
        let mut groups = groups.into_iter().collect::<Vec<_>>();
        groups.sort_by(|a, b| (a.1.len(), &a.0).cmp(&(b.1.len(), &b.0)));
        for (folder, members) in groups {
            if members.len() as isize - 1 > room {
                break;
            }
            room -= members.len() as isize - 1;
            loose.extend(members);
            collapsed.remove(&folder);
        }
        loose.extend(collapsed.iter().cloned());
        if loose.len() > MAX_UNTRACKED {
            return Err(refuse("repo_too_large", "More than 2,000 untracked entries remain after directory collapsing. Inspect Git before selecting files."));
        }
        loose.sort();
        Ok((loose, collapsed))
    }
    /// Tracked changes as `(stage, letter, path)`, without diffs and without untracked files.
    async fn tracked_changes(
        &mut self,
        path: &Path,
    ) -> Result<Vec<(&'static str, &'static str, String)>> {
        let raw = self
            .out(
                path,
                &["status", "--porcelain=v2", "-z", "--untracked-files=no"],
            )
            .await?;
        let entries = raw.split('\0').collect::<Vec<_>>();
        let mut items = Vec::new();
        let mut i = 0;
        while i < entries.len() {
            let line = entries[i];
            i += 1;
            if line.is_empty() {
                continue;
            }
            let kind = line.as_bytes()[0];
            if kind == b'u' {
                items.push((
                    "unstaged",
                    "M",
                    line.splitn(11, ' ').last().unwrap_or("").to_owned(),
                ));
            } else if kind == b'1' || kind == b'2' {
                let parts = line
                    .splitn(if kind == b'2' { 10 } else { 9 }, ' ')
                    .collect::<Vec<_>>();
                if parts.len() < 3 {
                    continue;
                }
                if kind == b'2' {
                    i += 1;
                }
                let xy = parts[1].as_bytes();
                let name = parts.last().unwrap().to_string();
                for (n, stage) in [(0, "staged"), (1, "unstaged")] {
                    if xy.get(n).is_some_and(|v| *v != b'.') {
                        let letter = match xy[n] {
                            b'A' => "A",
                            b'D' => "D",
                            _ => "M",
                        };
                        items.push((stage, letter, name.clone()));
                    }
                }
            }
        }
        items.retain(|(_, _, n)| !RESERVED.contains(&n.split('/').next().unwrap_or("")));
        Ok(items)
    }
    /// True when `status` would list nothing. Never builds a diff, so a working tree with a
    /// large diff answers as fast as `git status` does.
    pub async fn clean(&mut self, path: &Path) -> Result<bool> {
        if !self.tracked_changes(path).await?.is_empty() {
            return Ok(false);
        }
        match self.untracked(path).await {
            Ok((mut names, _)) => {
                names.retain(|n| !RESERVED.contains(&n.split('/').next().unwrap_or("")));
                Ok(names.is_empty())
            }
            // More untracked entries than can be listed: certainly not clean.
            Err(refused) if refused.code == "repo_too_large" => Ok(false),
            Err(refused) => Err(refused),
        }
    }
    /// True when tracked files differ from HEAD, staged or not. Untracked files do not
    /// count: Git itself refuses a merge or rebase that would overwrite one.
    pub(super) async fn tracked_dirty(&mut self, path: &Path) -> Result<bool> {
        Ok(!self.tracked_changes(path).await?.is_empty())
    }
    /// A merge or rebase stopped in this checkout, read from Git's own state files: its
    /// kind, the files still in conflict and, for a rebase, the commit and branch it
    /// started from. `null` when neither is in progress. Reads only.
    /// Read the merge marker location and whether a different Git operation is
    /// present, without enumerating or decoding the unmerged index.
    pub(super) async fn merge_marker(&mut self, path: &Path) -> Result<(PathBuf, bool)> {
        let found = self.out(path, &[
            "rev-parse", "--path-format=absolute",
            "--git-path", "MERGE_HEAD", "--git-path", "rebase-apply",
            "--git-path", "rebase-merge", "--git-path", "CHERRY_PICK_HEAD",
            "--git-path", "REVERT_HEAD", "--git-path", "sequencer",
        ]).await?;
        let mut paths = found.lines().map(PathBuf::from);
        let marker = paths.next().ok_or_else(|| refuse("unsafe_conflict", "Git did not identify the merge markers."))?;
        let other = paths.collect::<Vec<_>>();
        if !marker.is_absolute() || other.len() != 5 || other.iter().any(|p| !p.is_absolute()) {
            return Err(refuse("unsafe_conflict", "Git did not identify the merge markers."));
        }
        for path in other {
            if path.try_exists()? {
                return Ok((marker, true));
            }
        }
        Ok((marker, false))
    }

    pub(super) async fn operation(&mut self, path: &Path) -> Result<Value> {
        let found = self
            .run(
                path,
                args(&[
                    "rev-parse",
                    "--path-format=absolute",
                    "--git-path",
                    "MERGE_HEAD",
                    "--git-path",
                    "rebase-merge",
                    "--git-path",
                    "rebase-apply",
                ]),
                false,
                None,
            )
            .await?;
        let places: Vec<PathBuf> = found.text.lines().map(PathBuf::from).collect();
        if !found.ok || places.len() != 3 {
            return Ok(Value::Null);
        }
        // `rebase-apply` without `rebasing` is `git am`, which is not a pull.
        let rebase = if places[1].is_dir() {
            Some(&places[1])
        } else if places[2].join("rebasing").exists() {
            Some(&places[2])
        } else {
            None
        };
        let kind = match (rebase, places[0].is_file()) {
            (Some(_), _) => "rebase",
            (None, true) => "merge",
            (None, false) => return Ok(Value::Null),
        };
        let listed = self
            .out(path, &["diff", "--name-only", "--diff-filter=U", "-z"])
            .await?;
        let conflicts: Vec<&str> = listed.split('\0').filter(|n| !n.is_empty()).collect();
        let mut found = json!({"kind":kind,"conflicts":conflicts});
        if let Some(dir) = rebase {
            let read = |name: &str| {
                fs::read_to_string(dir.join(name))
                    .ok()
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
            };
            found["origHead"] = json!(read("orig-head"));
            found["branch"] = json!(read("head-name").map(|h| h
                .strip_prefix("refs/heads/")
                .map(str::to_owned)
                .unwrap_or(h)));
            found["onto"] = json!(read("onto"));
        }
        Ok(found)
    }
    pub async fn status(&mut self, path: &Path) -> Result<Vec<Value>> {
        let mut items = self.tracked_changes(path).await?;
        items.extend(
            self.untracked(path)
                .await?
                .0
                .into_iter()
                .map(|name| ("untracked", "U", name)),
        );
        items.retain(|(_, _, n)| !RESERVED.contains(&n.split('/').next().unwrap_or("")));
        let filters = self
            .filters(
                path,
                &items.iter().map(|(_, _, n)| n.clone()).collect::<Vec<_>>(),
            )
            .await?;
        let mut scope = args(&["--", "."]);
        scope.extend(filters.keys().map(|n| format!(":(literal,exclude){n}")));
        let mut plain_args = args(&["diff", "--unified=3"]);
        plain_args.extend(scope.clone());
        let mut cached_args = args(&["diff", "--cached", "--unified=3"]);
        cached_args.extend(scope.clone());
        // Hunks are shown only within MAX_DIFF; a larger diff is stopped at that bound and
        // the files keep their numstat counts without hunks.
        let plain = self
            .run_bounded(path, plain_args, true, None, MAX_DIFF)
            .await?
            .map(|o| o.text);
        let cached = match plain {
            Some(_) => self
                .run_bounded(path, cached_args, true, None, MAX_DIFF)
                .await?
                .map(|o| o.text),
            None => None,
        };
        let (plain, cached, keep) = match (plain, cached) {
            (Some(p), Some(c)) if p.len() + c.len() <= MAX_DIFF => (p, c, true),
            _ => (String::new(), String::new(), false),
        };
        let mut budget = MAX_DIFF.saturating_sub(plain.len() + cached.len());
        let unstaged = if keep {
            parse_diff(&plain, false)
        } else {
            BTreeMap::new()
        };
        let staged = if keep {
            parse_diff(&cached, true)
        } else {
            BTreeMap::new()
        };
        let mut counts = BTreeMap::new();
        for (prefix, stage) in [
            (args(&["diff", "--numstat", "-z"]), "unstaged"),
            (args(&["diff", "--cached", "--numstat", "-z"]), "staged"),
        ] {
            let mut a = prefix;
            a.extend(scope.clone());
            let text = self.run(path, a, true, None).await?.text;
            for row in text.split('\0') {
                let parts = row.split('\t').collect::<Vec<_>>();
                if parts.len() == 3 {
                    counts.insert(
                        (stage, parts[2].to_owned()),
                        (
                            parts[0].parse::<u64>().unwrap_or(0),
                            parts[1].parse::<u64>().unwrap_or(0),
                        ),
                    );
                }
            }
        }
        let mut result = Vec::new();
        for (stage, letter, name) in items {
            let mut record = if stage == "staged" {
                staged.get(&name)
            } else {
                unstaged.get(&name)
            }
            .cloned()
            .unwrap_or_else(|| json!({"add":0,"del":0,"hunks":[]}));
            if stage == "untracked" && !filters.contains_key(&name) {
                let file = path.join(&name);
                if fs::symlink_metadata(&file).is_ok_and(|m| {
                    m.is_file() && !m.file_type().is_symlink() && m.len() <= MAX_DIFF as u64
                }) {
                    let data = fs::read(&file)?;
                    if let Ok(text) = std::str::from_utf8(&data) {
                        if !text.contains('\0') && !text.is_empty() {
                            let lines = text.lines().collect::<Vec<_>>();
                            record["add"] = json!(lines.len());
                            if keep && data.len() <= budget {
                                budget -= data.len();
                                record["hunks"] = json!([{"header":format!("@@ -0,0 +1,{} @@",lines.len()),"staged":false,
                                    "lines":lines.iter().enumerate().map(|(i,l)|json!({"kind":"add","old":null,"new":i+1,"text":l})).collect::<Vec<_>>()}]);
                            }
                        }
                    }
                }
            }
            if let Some((add, del)) = counts.get(&(stage, name.clone())) {
                record["add"] = json!(add);
                record["del"] = json!(del);
            }
            record["path"] = json!(name);
            record["status"] = json!(letter);
            record["stage"] = json!(stage);
            if let Some(filter) = filters.get(&name) {
                record["filter"] = json!(filter);
            }
            result.push(record);
        }
        Ok(result)
    }
    pub(super) async fn default_branch(&mut self, root: &Path) -> Result<String> {
        let head = self
            .run(
                root,
                args(&["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]),
                false,
                None,
            )
            .await?
            .text;
        if !head.trim().is_empty() {
            return Ok(head
                .trim()
                .split_once('/')
                .map_or(head.trim(), |(_, b)| b)
                .to_owned());
        }
        let branches = self
            .out(
                root,
                &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
            )
            .await?;
        let names = branches.lines().collect::<Vec<_>>();
        Ok(["main", "master"]
            .into_iter()
            .find(|n| names.contains(n))
            .or_else(|| names.first().copied())
            .unwrap_or("")
            .to_owned())
    }
    async fn commits(&mut self, root: &Path) -> Result<Vec<Value>> {
        if !self
            .success(root, &["rev-parse", "--verify", "--quiet", "HEAD"])
            .await?
        {
            return Ok(Vec::new());
        }
        let upstream = self
            .success(root, &["rev-parse", "--verify", "--quiet", "@{u}"])
            .await?;
        let unpushed = if upstream {
            self.out(root, &["rev-list", "@{u}..HEAD"]).await?
        } else {
            String::new()
        };
        let text = self
            .out(
                root,
                &[
                    "log",
                    "-n",
                    "100",
                    "--date=relative",
                    "--format=%x1e%H%x00%h%x00%s%x00%an%x00%ar%x00%D",
                ],
            )
            .await?;
        // Commits are immutable: their `--shortstat` is computed once per repository and
        // commit, never again for each snapshot (it diffs every listed commit).
        let hashes = text
            .split('\x1e')
            .filter_map(|b| b.split('\0').next())
            .filter(|h| !h.trim().is_empty())
            .map(|h| h.trim().to_owned())
            .collect::<Vec<_>>();
        let stats = self.commit_stats(root, &hashes).await?;
        let mut rows = Vec::new();
        for block in text.split('\x1e').filter(|b| !b.trim().is_empty()) {
            let (head, _) = block.split_once('\n').unwrap_or((block, ""));
            let f = head.split('\0').collect::<Vec<_>>();
            if f.len() != 6 {
                continue;
            }
            let (files, add, del) = stats.get(f[0]).copied().unwrap_or_default();
            let tags = f[5]
                .split(", ")
                .filter_map(|r| r.strip_prefix("tag: "))
                .collect::<Vec<_>>();
            let branch = f[5]
                .split(", ")
                .find(|r| !r.is_empty() && !r.starts_with("tag: ") && !r.starts_with("origin/"))
                .unwrap_or("")
                .rsplit(" -> ")
                .next()
                .unwrap_or("");
            rows.push(json!({"sha":f[1],"message":f[2],"author":f[3],"when":f[4],"branch":branch,"taskId":null,"tags":tags,
                "files":files,"add":add,"del":del,"pushed":upstream&&!unpushed.lines().any(|l|l==f[0]),
                "graph":{"paths":[{"cls":"g1","d":"M 12 0 V 34"}],"dot":{"cls":"d1","x":12}}}));
        }
        Ok(rows)
    }
    /// `(files, insertions, deletions)` of each commit as `git log --shortstat` reports
    /// it, from the bounded per-repository cache; only commits not seen before are
    /// diffed, split over a few parallel `git log --no-walk` reads.
    async fn commit_stats(
        &mut self,
        root: &Path,
        hashes: &[String],
    ) -> Result<BTreeMap<String, (u64, u64, u64)>> {
        let (mut found, missing) = snapshot_reuse::known_stats(root, hashes);
        if missing.is_empty() {
            return Ok(found);
        }
        let lanes = missing.len().min(8);
        let mut jobs = Vec::new();
        for lane in 0..lanes {
            let mut a = args(&[
                "log",
                "--no-walk=unsorted",
                "--format=%x1e%H",
                "--shortstat",
            ]);
            // Round robin: the newest (often largest) commits land in different reads.
            a.extend(missing.iter().skip(lane).step_by(lanes).cloned());
            a.push("--".into());
            let full = self.prepared(root, a).await?;
            let git = self.clone();
            let path = root.to_path_buf();
            jobs.push(tokio::spawn(async move {
                git.raw_bounded(&path, &full, None, workspace_protocol::FRAME_BYTES)
                    .await
            }));
        }
        let mut computed = BTreeMap::new();
        for job in jobs {
            let out = job
                .await
                .map_err(|_| refuse("git_failed", "Commit statistics could not be read."))??
                .ok_or_else(too_large)?;
            if !out.ok {
                return Err(failure("log", &out.error));
            }
            for block in out.text.split('\x1e').filter(|b| !b.trim().is_empty()) {
                let (hash, tail) = block.split_once('\n').unwrap_or((block, ""));
                computed.insert(hash.trim().to_owned(), shortstat(tail));
            }
        }
        // A requested commit absent from the reply is shown without counts and not kept.
        snapshot_reuse::keep_stats(root, &computed);
        for hash in missing {
            found.insert(
                hash.clone(),
                computed.get(&hash).copied().unwrap_or_default(),
            );
        }
        Ok(found)
    }
    /// True only when the `diff --unified=3 <revisions> -- .` of a task (filtered paths
    /// excluded) is certainly larger than `MAX_DIFF`, decided by a cheaper bounded read.
    /// Rename detection pairs only added and deleted paths, so the patch of each path
    /// modified on both sides appears unchanged in the full diff: those patches alone,
    /// read with `--no-renames` (no rename detection over a large history) and stopped at
    /// the same bound, already exceeding it settles the answer. False, so the full read
    /// decides, whenever they fit or cannot be read.
    async fn diff_certainly_over(&mut self, path: &Path, revisions: &[String]) -> Result<bool> {
        let mut a = args(&[
            "diff",
            "--name-only",
            "-z",
            "--no-renames",
            "--diff-filter=M",
        ]);
        a.extend(revisions.iter().cloned());
        a.extend(args(&["--", "."]));
        let Some(names) = self
            .run_bounded(path, a, false, None, workspace_protocol::FRAME_BYTES)
            .await?
            .filter(|o| o.ok)
        else {
            return Ok(false);
        };
        let names = names
            .text
            .split('\0')
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        if names.is_empty() {
            return Ok(false);
        }
        let filters = self.filters(path, &names).await?;
        let mut a = args(&["diff", "--unified=3", "--no-renames", "--diff-filter=M"]);
        a.extend(revisions.iter().cloned());
        a.extend(args(&["--", "."]));
        a.extend(filters.keys().map(|n| format!(":(literal,exclude){n}")));
        Ok(self
            .run_bounded(path, a, false, None, MAX_DIFF)
            .await?
            .is_none())
    }
    /// A repeated snapshot with unchanged task context and filesystem signals within
    /// `task_facts::RECENT` uses the bounded reuse slot. Git snapshots also key on
    /// refs, worktree list, fetch marker and origin; a Git-changing command ends reuse.
    pub async fn snapshot(
        &mut self,
        root: &Path,
        project: &str,
        state: &Path,
        context: Option<&Value>,
    ) -> Result<Value> {
        let product = match context {
            Some(value) => value.clone(),
            None => product(state, project)?,
        };
        let slot = snapshot_reuse::slot(root, project);
        let mut held = slot.lock().await;
        // The key is taken before the reads: a change during them moves the next key.
        let key = self.snapshot_key(root, project, &product).await?;
        if let (Some(key), Some(seen)) = (&key, held.as_ref()) {
            if seen.key == *key && seen.at.elapsed() < super::task_facts::RECENT {
                let mut value = seen.value.clone();
                drop(held);
                self.project_pull_status(root, project, state, &mut value).await;
                return Ok(value);
            }
        }
        *held = None;
        let at = std::time::Instant::now();
        let mut value = self.snapshot_fresh(root, project, &product).await?;
        if let Some(key) = key {
            *held = Some(snapshot_reuse::Seen {
                key,
                at,
                value: value.clone(),
            });
        }
        drop(held);
        self.project_pull_status(root, project, state, &mut value).await;
        Ok(value)
    }

    async fn project_pull_status(&mut self, root: &Path, project: &str, state: &Path, value: &mut Value) {
        if let Some(record) = value["checkouts"].as_array_mut()
            .and_then(|rows| rows.iter_mut().find(|row| row["id"] == format!("{project}:main")))
        {
            record["pullHandoffAvailable"] = json!(self.runtime_config.is_some());
            if let Ok(status) = super::pull_handoff::project(state, project, root, &record["operation"], self).await {
                record["pullResolution"] = status;
            }
        }
    }

    /// The cheap reuse key of a snapshot, or None when a filesystem signal is
    /// unavailable (for example, when a file changed just now).
    async fn snapshot_key(
        &mut self,
        root: &Path,
        project: &str,
        product: &Value,
    ) -> Result<Option<String>> {
        use super::task_facts::{plain_folder_signal, PlainSignal};
        use sha2::Digest;

        let generation = snapshot_reuse::generation();
        let is_repo = self.is_repo(root).await?;
        let mut h = sha2::Sha256::new();
        // Only what `snapshot_fresh` reads of the task context: a new message, comment
        // or task timestamp does not end reuse.
        let tasks = product["tasks"]
            .as_object()
            .into_iter()
            .flat_map(|m| m.iter())
            .map(|(task, r)| {
                let gone = r["checkout"]["path"]
                    .as_str()
                    .is_some_and(|p| !Path::new(p).exists());
                (
                    task.clone(),
                    json!([
                        r["checkout"],
                        r["baseRevision"],
                        r["changesBaseRevision"],
                        r["integration"]["worktreeCleanup"],
                        r["integration"]["sourceHead"],
                        gone
                    ]),
                )
            })
            .collect::<serde_json::Map<_, _>>();
        for part in [
            format!("{generation}\0{project}\0{}", root.display()),
            serde_json::to_string(&json!([tasks, product["drafts"]])).unwrap_or_default(),
        ] {
            h.update(part.as_bytes());
            h.update(b"\0\x1e");
        }
        if !is_repo {
            let root = root.to_owned();
            let signal = tokio::task::spawn_blocking(move || {
                plain_folder_signal(&root, PlainSignal::Snapshot)
            })
            .await
            .ok()
            .flatten();
            return Ok(signal.map(|signal| {
                h.update(b"plain-folder\0");
                h.update(signal.as_bytes());
                format!("{:x}", h.finalize())
            }));
        }
        let refs = self
            .out(
                root,
                &[
                    "for-each-ref",
                    "--format=%(refname)%00%(objectname)%00%(symref)%00%(upstream)",
                ],
            )
            .await?;
        let trees = self.out(root, &["worktree", "list", "--porcelain", "-z"]).await?;
        let remote = self
            .run(root, args(&["remote", "get-url", "origin"]), false, None)
            .await?
            .text;
        let marker = self
            .run(
                root,
                args(&["rev-parse", "--git-path", "FETCH_HEAD"]),
                false,
                None,
            )
            .await?
            .text;
        let fetched = fs::metadata(root.join(marker.trim()))
            .ok()
            .and_then(|m| m.modified().ok());
        for part in [refs, trees.clone(), remote, format!("{fetched:?}")] {
            h.update(part.as_bytes());
            h.update(b"\0\x1e");
        }
        // Every checkout is signalled at once: each costs a few listings and stats.
        let signals = parse_worktrees(&trees)
            .into_iter()
            .filter(|tree| tree["prunable"] != true)
            .filter_map(|tree| tree["path"].as_str().map(PathBuf::from))
            .map(|path| {
                let is_project = path == root;
                tokio::task::spawn_blocking(move || {
                    if path.join(".git").exists() || is_project {
                        super::task_facts::folder_signal(&path)
                    } else {
                        Some("absent".to_owned())
                    }
                })
            })
            .collect::<Vec<_>>();
        for signal in signals {
            let Some(signal) = signal.await.ok().flatten() else {
                return Ok(None);
            };
            h.update(signal.as_bytes());
            h.update(b"\0");
        }
        Ok(Some(format!("{:x}", h.finalize())))
    }
    async fn snapshot_fresh(
        &mut self,
        root: &Path,
        project: &str,
        product: &Value,
    ) -> Result<Value> {
        let main = format!("{project}:main");
        let mut snapshot = json!({"projectId":project,"hasGit":false,"remote":"","tree":[],"treeTruncated":false,"sources":{},
            "commits":[],"branches":[],"checkouts":[],"taskDiffs":{},"fetchedAt":null,"openBranch":"","defaultBranch":""});
        if !self.is_repo(root).await? {
            let tree = folder_tree(root)?;
            snapshot["treeTruncated"] = json!(tree.len() > MAX_TREE);
            snapshot["tree"] = json!(tree.into_iter().take(MAX_TREE).collect::<Vec<_>>());
            snapshot["checkouts"] = json!([checkout(
                &main,
                project,
                "main",
                "",
                root,
                None,
                "",
                "",
                0,
                0,
                vec![],
                ""
            )]);
            snapshot["checkouts"][0]["label"] = json!("Project folder");
            for task in product["tasks"]
                .as_object()
                .into_iter()
                .flat_map(|m| m.keys())
            {
                snapshot["taskDiffs"][task] = json!({"files":[],"reason":"This folder has no Git history. Review files in Code; result acceptance is still available."});
            }
            return Ok(snapshot);
        }
        snapshot["hasGit"] = json!(true);
        // The commit list (statistics of commits not seen before are its slow part) is
        // read alongside the checkouts; it only reads, and only from `root`.
        let commits = {
            let mut git = self.clone();
            let root = root.to_path_buf();
            tokio::spawn(async move { git.commits(&root).await })
        };
        let main_branch = self
            .out(root, &["branch", "--show-current"])
            .await?
            .trim()
            .to_owned();
        let target = self.default_branch(root).await?;
        snapshot["openBranch"] = json!(main_branch);
        snapshot["defaultBranch"] = json!(target);
        snapshot["remote"] = json!(clean_remote(
            &self
                .run(root, args(&["remote", "get-url", "origin"]), false, None)
                .await?
                .text
        ));
        let refs = self
            .out(
                root,
                &[
                    "for-each-ref",
                    "--format=%(refname:short)%00%(upstream:short)%00%(upstream:track,nobracket)",
                    "refs/heads",
                ],
            )
            .await?;
        let mut upstream = BTreeMap::new();
        let mut branches = Vec::new();
        for line in refs.lines() {
            let f = line.split('\0').collect::<Vec<_>>();
            if f.len() < 3 {
                continue;
            }
            let ahead = track(f[2], "ahead");
            let behind = track(f[2], "behind");
            upstream.insert(f[0].to_owned(), (f[1].to_owned(), ahead, behind));
            branches
                .push(json!({"name":f[0],"where":f[1],"task":null,"ahead":ahead,"behind":behind}));
        }
        snapshot["branches"] = json!(branches);
        let trees = self.project_trees(root).await?;
        let mut checkouts = Vec::new();
        // One snapshot inspects each checkout once and each task baseline once: tasks
        // of one folder, often several on the same base revision, share the reads.
        let mut statuses: BTreeMap<PathBuf, Vec<Value>> = BTreeMap::new();
        let mut task_diffs: BTreeMap<(PathBuf, Vec<String>, bool), Value> = BTreeMap::new();
        for (i, t) in trees.iter().enumerate() {
            let path = Path::new(t["path"].as_str().unwrap_or(""));
            let branch = t["branch"].as_str().unwrap_or("");
            let id = checkout_id(project, &path.to_string_lossy(), i == 0);
            let task = product["tasks"].as_object().and_then(|m| {
                m.iter()
                    .find(|(_, r)| r["checkout"]["path"] == t["path"])
                    .map(|(k, _)| k.as_str())
            });
            let (up, mut ahead, mut behind) = upstream.get(branch).cloned().unwrap_or_default();
            let bound_unavailable = i != 0 && task.is_some_and(|task| product["tasks"][task]["checkout"]["unavailable"] == true);
            let live = !bound_unavailable && (i == 0 || self.live_worktree(path, t).await?);
            let files = if live {
                let found = self.status(path).await?;
                statuses.insert(path.to_path_buf(), found.clone());
                found
            } else {
                Vec::new()
            };
            if up.is_empty() && !target.is_empty() && !branch.is_empty() && branch != target {
                let count = self
                    .run(
                        // Branch refs are shared by every worktree; a deleted (prunable) worktree
                        // folder must not stop the snapshot.
                        root,
                        vec![
                            "rev-list".into(),
                            "--left-right".into(),
                            "--count".into(),
                            format!("{target}...{branch}"),
                        ],
                        false,
                        None,
                    )
                    .await?;
                if count.ok {
                    let f = count.text.split_whitespace().collect::<Vec<_>>();
                    if f.len() == 2 {
                        behind = f[0].parse().unwrap_or(0);
                        ahead = f[1].parse().unwrap_or(0);
                    }
                }
            }
            // A merge or rebase stopped here (a pull's, a task update's or the owner's own in
            // the terminal), so every screen shows it and offers its way out.
            let operation = if live {
                self.operation(path).await?
            } else {
                Value::Null
            };
            let mut record = checkout(
                &id,
                project,
                if i == 0 { "main" } else { "worktree" },
                branch,
                path,
                task,
                if up.is_empty() { &target } else { &up },
                &up,
                ahead,
                behind,
                files,
                product["drafts"][&id].as_str().unwrap_or(""),
            );
            record["operation"] = operation;
            if !live {
                record["unavailable"] = json!(true);
            }
            if !up.is_empty() && behind > 0 && live {
                let incoming = self.run(
                    path, args(&["log", "--max-count=20", "--format=%h%x00%s", "HEAD..@{u}", "--"]),
                    false, None,
                ).await;
                // The count remains usable if an incoming subject or object cannot be read.
                if let Ok(incoming) = incoming {
                    if incoming.ok {
                        record["incoming"] = json!(incoming.text.lines().filter_map(|line| {
                            let (sha, subject) = line.split_once('\0')?;
                            Some(json!({"sha":sha,"subject":subject.chars()
                                .filter(|c| !c.is_control()).take(200).collect::<String>()}))
                        }).collect::<Vec<_>>());
                    }
                }
            }
            checkouts.push(record);
        }
        snapshot["checkouts"] = json!(checkouts);
        // Target updates move only the Changes baseline, not the original task base
        // used for attribution and integration ancestry.
        for (task, record) in product["tasks"]
            .as_object()
            .into_iter()
            .flat_map(|m| m.iter())
        {
            let Some(base) = record["changesBaseRevision"]
                .as_str()
                .filter(|s| valid_sha(s))
                .or_else(|| record["baseRevision"].as_str())
            else {
                continue;
            };
            let removed = record["integration"]["worktreeCleanup"] == "removed"
                && record["checkout"]["path"]
                    .as_str()
                    .is_some_and(|p| !Path::new(p).exists());
            if !removed && record["checkout"]["unavailable"] == true {
                snapshot["taskDiffs"][task] = json!({"files":[],"reason":"The task's original worktree is unavailable."});
                continue;
            }
            let mut path = root;
            if !removed && record["checkout"]["kind"] == "worktree" {
                let candidate = record["checkout"]["path"].as_str().unwrap_or("");
                if !trees
                    .iter()
                    .any(|t| t["path"] == candidate && t["branch"] == record["checkout"]["branch"])
                    || !statuses.contains_key(Path::new(candidate))
                {
                    snapshot["taskDiffs"][task] = json!({"files":[],"reason":"The task worktree is missing or its branch changed."});
                    continue;
                }
                path = Path::new(candidate);
            }
            let mut revisions = vec![base.to_owned()];
            if removed {
                let Some(source) = record["integration"]["sourceHead"]
                    .as_str()
                    .filter(|s| valid_sha(s))
                else {
                    snapshot["taskDiffs"][task] = json!({
                        "files": [],
                        "reason": "The removed worktree has no retained source revision."
                    });
                    continue;
                };
                revisions.push(source.to_owned());
            }
            let key = (path.to_path_buf(), revisions.clone(), removed);
            if let Some(seen) = task_diffs.get(&key) {
                snapshot["taskDiffs"][task] = seen.clone();
                continue;
            }
            // A recorded revision that Git no longer has (rewritten or pruned history) leaves this one
            // task without a diff; it must not stop the whole project's snapshot.
            let mut absent = false;
            for revision in &revisions {
                let probe = format!("{revision}^{{commit}}");
                if !self.success(path, &["cat-file", "-e", &probe]).await? {
                    absent = true;
                    break;
                }
            }
            if absent {
                let value = json!({"files":[],"reason":"The task's recorded base revision is no longer in this repository, so its diff cannot be shown. Review the checkout in Git."});
                snapshot["taskDiffs"][task] = value.clone();
                task_diffs.insert(key, value);
                continue;
            }
            if self.diff_certainly_over(path, &revisions).await? {
                let value = json!({"files":[],"reason":"The task diff exceeds the display limit; review it in Git."});
                snapshot["taskDiffs"][task] = value.clone();
                task_diffs.insert(key, value);
                continue;
            }
            let mut a = vec!["diff".into(), "--unified=3".into()];
            a.extend(revisions.clone());
            let mut names_args = args(&["diff", "--name-only", "-z"]);
            names_args.extend(revisions);
            let names = self.run(path, names_args, true, None).await?.text;
            let filters = self
                .filters(
                    path,
                    &names
                        .split('\0')
                        .filter(|n| !n.is_empty())
                        .map(str::to_owned)
                        .collect::<Vec<_>>(),
                )
                .await?;
            a.extend(args(&["--", "."]));
            a.extend(filters.keys().map(|n| format!(":(literal,exclude){n}")));
            let Some(diff) = self
                .run_bounded(path, a, true, None, MAX_DIFF)
                .await?
                .map(|o| o.text)
            else {
                let value = json!({"files":[],"reason":"The task diff exceeds the display limit; review it in Git."});
                snapshot["taskDiffs"][task] = value.clone();
                task_diffs.insert(key, value);
                continue;
            };
            let mut files = parse_diff(&diff, false)
                .into_iter()
                .map(|(name, mut data)| {
                    data["path"] = json!(name);
                    data["status"] = json!("M");
                    data
                })
                .collect::<Vec<_>>();
            let status = match statuses.get(path) {
                Some(seen) => seen.clone(),
                None => {
                    let found = self.status(path).await?;
                    statuses.insert(path.to_path_buf(), found.clone());
                    found
                }
            };
            for mut file in status {
                if !removed && file["stage"] == "untracked" {
                    file.as_object_mut().unwrap().remove("stage");
                    files.push(file);
                }
            }
            let value = json!({"files":files});
            snapshot["taskDiffs"][task] = value.clone();
            task_diffs.insert(key, value);
        }
        let (untracked, collapsed) = self.untracked(root).await?;
        let tracked = self.out(root, &["ls-files", "-z", "--cached"]).await?;
        let tree: BTreeSet<_> = tracked
            .split('\0')
            .map(str::to_owned)
            .chain(untracked)
            .filter(|n| {
                !n.is_empty()
                    && !collapsed.contains(n)
                    && !RESERVED.contains(&n.split('/').next().unwrap_or(""))
            })
            .collect();
        snapshot["treeTruncated"] = json!(tree.len() > MAX_TREE);
        snapshot["tree"] = json!(tree.into_iter().take(MAX_TREE).collect::<Vec<_>>());
        snapshot["commits"] = json!(commits
            .await
            .map_err(|_| refuse("git_failed", "The commit list could not be read."))??);
        let marker = self
            .run(
                root,
                args(&["rev-parse", "--git-path", "FETCH_HEAD"]),
                false,
                None,
            )
            .await?
            .text;
        if !marker.trim().is_empty() {
            if let Ok(m) = fs::metadata(root.join(marker.trim())) {
                if let Ok(t) = m.modified() {
                    snapshot["fetchedAt"] = json!(t
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis() as u64);
                }
            }
        }
        while serde_json::to_vec(&snapshot)
            .map_err(|_| refuse("repo_too_large", "Invalid repository snapshot."))?
            .len()
            > FRAME_BUDGET
        {
            let mut removed = false;
            for c in snapshot["checkouts"].as_array_mut().unwrap() {
                for f in c["files"].as_array_mut().unwrap() {
                    if f["hunks"].as_array().is_some_and(|h| !h.is_empty()) {
                        f["hunks"] = json!([]);
                        removed = true;
                    }
                }
            }
            for diff in snapshot["taskDiffs"].as_object_mut().unwrap().values_mut() {
                for file in diff["files"].as_array_mut().unwrap() {
                    if file["hunks"].as_array().is_some_and(|hunks| !hunks.is_empty()) {
                        file["hunks"] = json!([]);
                        removed = true;
                    }
                }
            }
            if removed {
                continue;
            }
            let tree = snapshot["tree"].as_array_mut().unwrap();
            if tree.len() < 100 {
                return Err(refuse(
                    "repo_too_large",
                    "This project is too large to read in one pass.",
                ));
            }
            tree.truncate(tree.len() / 2);
            snapshot["treeTruncated"] = json!(true);
        }
        Ok(snapshot)
    }
    pub async fn configured_remote(&mut self, path: &Path, selected: &str) -> Result<String> {
        let text = self.out(path, &["remote"]).await?;
        let names = text.lines().collect::<Vec<_>>();
        if !selected.starts_with('-') && names.contains(&selected) {
            return Ok(selected.to_owned());
        }
        let mut found = Vec::new();
        if !selected.is_empty() {
            for name in names {
                let url = self.out(path, &["remote", "get-url", "--", name]).await?;
                if clean_remote(&url) == selected {
                    found.push(name);
                }
            }
        }
        if found.len() > 1 {
            return Err(refuse(
                "ambiguous_remote",
                "More than one remote has that URL. Push by remote name in a terminal.",
            ));
        }
        if found.len() != 1 || found[0].starts_with('-') {
            return Err(refuse("unknown_remote", "That remote is not configured."));
        }
        Ok(found[0].to_owned())
    }
    async fn push_summary_key(&mut self, path: &Path, remote: &str, branch: &str) -> Result<String> {
        let urls = self.out(path, &["remote", "get-url", "--push", "--all", "--", remote]).await?;
        let location = path.canonicalize()?;
        Ok(revision(json!([location.as_os_str().as_encoded_bytes(), remote, branch, urls.trim()]).to_string().as_bytes()))
    }

    fn push_summary_path(state: &Path, project: &str, key: &str) -> Result<PathBuf> {
        // Apply the same project ID validation as the private product overlay.
        product_path(state, project)?;
        Ok(state.join("push-summaries").join(revision(project.as_bytes())).join(format!("{key}.json")))
    }

    pub(super) async fn saved_push_summary(&mut self, path: &Path, state: &Path, project: &str) -> Result<Option<String>> {
        let branch = self.out(path, &["branch", "--show-current"]).await?;
        let branch = branch.trim();
        if !valid_branch(branch) {
            return Ok(None);
        }
        let key = self.push_summary_key(path, "origin", branch).await?;
        let saved = settings::read_json(&Self::push_summary_path(state, project, &key)?, Value::Null)?;
        let Some(body) = saved["body"].as_str().filter(|s| !s.trim().is_empty()) else {
            return Ok(None);
        };
        let head = self.out(path, &["rev-parse", "--verify", "HEAD^{commit}"]).await?;
        Ok((saved["commit"] == head.trim()).then(|| body.to_owned()))
    }

    /// Owner-confirmed Push to a single GitHub-shaped origin can authorize
    /// Finish. Capture Git's actual porcelain destination and the pinned refspec,
    /// not a tracking ref or a remote URL read after the network effect.
    async fn push(
        &mut self,
        path: &Path,
        state: &Path,
        project: &str,
        remote: &str,
        branch: &str,
        summary: Option<String>,
    ) -> Result<()> {
        let key = self.push_summary_key(path, remote, branch).await;
        let body = summary.filter(|s| !s.trim().is_empty());
        let remote_ref = format!("refs/heads/{branch}");
        let repository = if remote == "origin" {
            self.out(path, &["remote", "get-url", "--push", "--all", "origin"])
                .await
                .ok()
                .and_then(|url| GitHubRepository::from_remote(&url))
        } else {
            None
        };
        let mut pushed_commit = None;
        let witness = if let Some(repository) = repository {
            let commit = self
                .out(
                    path,
                    &["rev-parse", "--verify", &format!("{remote_ref}^{{commit}}")],
                )
                .await?;
            let commit = commit.trim();
            if !full_commit_id(commit) {
                return Err(refuse(
                    "git_failed",
                    "Git did not identify the exact branch commit.",
                ));
            }
            pushed_commit = Some(commit.to_owned());
            let refspec = format!("{commit}:{remote_ref}");
            let receipt = self
                .out(
                    path,
                    &[
                        "push",
                        "--porcelain",
                        "--no-follow-tags",
                        "--",
                        remote,
                        &refspec,
                    ],
                )
                .await?;
            let mut lines = receipt.lines();
            let destination = lines
                .next()
                .and_then(|line| line.strip_prefix("To "))
                .and_then(GitHubRepository::from_remote);
            let ref_pushed = lines.next().is_some_and(|line| {
                let mut fields = line.splitn(3, '\t');
                matches!(fields.next(), Some(" " | "*" | "="))
                    && fields.next() == Some(refspec.as_str())
                    && fields.next().is_some()
            });
            (destination.as_ref() == Some(&repository)
                && ref_pushed
                && lines.next() == Some("Done")
                && lines.next().is_none())
            .then(|| json!({"repository":repository.qualified_name(), "commit":commit, "ref":remote_ref}))
        } else {
            if body.is_some() {
                pushed_commit = self.out(path, &["rev-parse", "--verify", &format!("{remote_ref}^{{commit}}")])
                    .await.ok().map(|s| s.trim().to_owned()).filter(|s| full_commit_id(s));
            }
            self.checked(path, args(&["push", "--", remote, branch]))
                .await?;
            None
        };
        if remote == "origin" {
            let save = || {
                let _state_lock = Lock::new(state, "machine.lock")?;
                let mut product = product(state, project)?;
                if let Some(witness) = witness {
                    let saved = &mut product["originPushWitnesses"];
                    if saved.is_null() {
                        *saved = json!({});
                    }
                    saved
                        .as_object_mut()
                        .ok_or_else(|| refuse("state_unreadable", "Invalid saved push evidence."))?
                        .insert(remote_ref, witness);
                } else if let Some(witnesses) = product["originPushWitnesses"].as_object_mut() {
                    if witnesses.remove(&remote_ref).is_none() {
                        return Ok(());
                    }
                } else {
                    return Ok(());
                }
                settings::write_json(&product_path(state, project)?, &product)
            };
            save().map_err(|_| refuse(
                "push_witness_unsaved",
                "Git completed the push, but Workspace could not save its evidence. Inspect the remote before pushing again.",
            ))?;
        }
        // The repo lock still serializes Push. The summary is not part of the
        // product projection or PR authorization; no Git arguments contain it.
        let save_summary = || -> Result<()> {
            if let Some(body) = body {
                let file = Self::push_summary_path(state, project, &key?)?;
                let commit = pushed_commit.ok_or_else(|| refuse("git_failed", "Git did not identify the branch commit."))?;
                settings::write_json(&file, &json!({"commit":commit,"body":body}))?;
            } else if let Ok(key) = key {
                let file = Self::push_summary_path(state, project, &key)?;
                match fs::remove_file(file) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
            Ok(())
        };
        save_summary().map_err(|_| refuse(
            "push_summary_unsaved",
            "Git completed the push, but Workspace could not save or clear its summary. Inspect the remote before pushing again.",
        ))
    }
    async fn hunk(
        &mut self,
        path: &Path,
        name: &str,
        index: usize,
        cached: bool,
    ) -> Result<Vec<u8>> {
        let mut a = args(&["diff", "--unified=3"]);
        if cached {
            a.push("--cached".into());
        }
        a.extend(args(&["--", name]));
        let diff = self.run(path, a, true, None).await?.text;
        let Some((header, body)) = diff.split_once("\n@@") else {
            return Err(refuse(
                "stale_hunk",
                "That change moved. Look again and retry.",
            ));
        };
        let body = format!("@@{body}");
        let hunks = body.split("\n@@").collect::<Vec<_>>();
        let hunk = hunks
            .get(index)
            .ok_or_else(|| refuse("stale_hunk", "That change moved. Look again and retry."))?;
        Ok(format!(
            "{header}\n{}{}\n",
            if index == 0 { "" } else { "@@" },
            hunk.trim_end_matches('\n')
        )
        .into_bytes())
    }
    /// Pull into the checkout: `ff` (the default) only fast-forwards; `merge` and
    /// `rebase` bring in remote commits the local branch lacks, as the owner chose. Never
    /// stashes, resets or force-pushes; a pull that stops at a conflict stays stopped for
    /// the owner, with Continue and an exact Abort.
    async fn fetch_background(&mut self, root: &Path, state: &Path, p: &Value) -> Result<Value> {
        if p.as_object().is_none_or(|fields| fields.len() != 1) {
            return Err(refuse("invalid_request", "Background fetch only takes a registered project."));
        }
        let skipped = |reason| Ok(json!({"fetched":false,"reason":reason}));
        let Some(_permit) = crate::native_resources::background_fetch() else {
            return skipped("host_busy");
        };
        let Some(_repo) = Lock::try_long(state, &repo_lock(root), "git_in_progress",
            "A background fetch of this repository is running. Try again when it finishes.")? else {
            return skipped("busy");
        };
        if !self.is_repo(root).await? {
            return skipped("no_repository");
        }
        let remotes = self.out(root, &["remote"]).await?;
        let head = self.run(root, args(&["symbolic-ref", "--quiet", "HEAD"]), false, None).await?;
        let upstream = if head.ok && head.text.trim().starts_with("refs/heads/") {
            self.out(root, &["for-each-ref", "--format=%(upstream:remotename)", head.text.trim()]).await?
        } else {
            String::new()
        };
        let tracked = upstream.lines().next().filter(|name| !name.is_empty());
        // A local branch upstream (.) is not a network destination.
        let remote = tracked.unwrap_or("origin");
        if !remotes.lines().any(|name| name == remote) {
            return skipped("no_remote");
        }
        // A repository can supply an executable credential helper. Do not start
        // a configured helper from the repository just because it was opened.
        for scope in ["--local", "--worktree"] {
            let helpers = self.run(root, args(&["config", scope, "--includes", "--get-regexp",
                r"^credential(\..*)?\.helper$"]), false, None).await?;
            if helpers.ok {
                return skipped("repository_credential_helper");
            }
        }
        // Unlike a manual fetch, this must only change tracking refs. Honor
        // configured mappings if they are tracking-only, not mirror refspecs.
        let key = format!("remote.{remote}.fetch");
        let specs = self.run(root, args(&["config", "--null", "--get-all", &key]), false, None).await?;
        if !specs.ok {
            return skipped("no_tracking_refspec");
        }
        let specs = specs.text.split_terminator('\0').collect::<Vec<_>>();
        let mut positive = false;
        for spec in &specs {
            if spec.starts_with('^') {
                continue;
            }
            if !spec.split_once(':').is_some_and(|(source, dest)| {
                source.trim_start_matches('+').starts_with("refs/heads/") && dest.starts_with("refs/remotes/")
            }) {
                return skipped("unsafe_tracking_refspec");
            }
            positive = true;
        }
        if !positive {
            return skipped("no_tracking_refspec");
        }
        let mut argv = args(&["fetch", "--quiet", "--no-write-fetch-head", "--no-tags",
            "--no-prune", "--no-prune-tags", "--no-recurse-submodules", "--no-auto-maintenance",
            "--upload-pack=git-upload-pack", "--refmap=", "--", remote]);
        argv.extend(specs.into_iter().map(str::to_owned));
        let mut git = self.clone();
        git.background_fetch = true;
        git.checked(root, argv).await?;
        Ok(json!({"fetched":true}))
    }

    async fn pull(&mut self, path: &Path, p: &Value) -> Result<()> {
        let mode = p["mode"].as_str().unwrap_or("ff");
        if !matches!(mode, "ff" | "merge") {
            return Err(refuse("unsupported_action", "Workspace pulls fast-forward or merge; they do not rebase."));
        }
        if !self.operation(path).await?.is_null() {
            return Err(refuse("operation_in_progress", OPERATION_OPEN));
        }
        if self
            .out(path, &["branch", "--show-current"])
            .await?
            .trim()
            .is_empty()
        {
            return Err(refuse("detached_checkout", "This checkout is not on a branch (detached HEAD), so there is nothing to pull into. Check out a branch first."));
        }
        if !self
            .success(path, &["rev-parse", "--verify", "--quiet", "@{u}"])
            .await?
        {
            return Err(refuse(
                "upstream_required",
                "No upstream is configured. Configure a remote and tracking branch before pulling.",
            ));
        }
        // An abort restores HEAD, the index and every tracked file exactly only when none
        // of them had uncommitted changes; Git keeps untracked files and refuses to
        // overwrite one.
        if self.tracked_dirty(path).await? {
            return Err(refuse("dirty_checkout", "This checkout has uncommitted changes. Commit them first; Cortex does not stash, and a merge over uncommitted changes could not be aborted exactly. Nothing was pulled."));
        }
        // Command-line options win over pull.rebase, pull.ff and the autostash settings.
        let argv: &[&str] = if mode == "merge" {
            &["pull", "--no-rebase", "--ff", "--no-edit", "--no-autostash"]
        } else {
            &["pull", "--no-rebase", "--ff-only", "--no-autostash"]
        };
        let out = self.run(path, args(argv), false, None).await?;
        let stopped = self.operation(path).await?;
        if !stopped.is_null() {
            return Err(stopped_at(&stopped));
        }
        if !out.ok {
            return Err(failure("pull", &out.error));
        }
        Ok(())
    }
    /// A merge a task's update or integration left in its checkout is finished or aborted
    /// from the task, which keeps its record in step.
    pub(super) async fn held_by_task(
        &mut self,
        root: &Path,
        project: &str,
        state: &Path,
        path: &Path,
    ) -> Result<()> {
        let saved = product(state, project)?;
        let here = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        for (task, record) in saved["tasks"]
            .as_object()
            .into_iter()
            .flat_map(|m| m.iter())
        {
            let retained = record["merge"].is_object()
                && record["merge"]["pull"] != true
                && record["merge"]["finished"] != true
                && matches!(
                    record["conflict"].as_str(),
                    Some("conflict" | "resolving" | "failed")
                );
            if !retained { continue; }
            let owned = super::context::owned_checkout(&root, project, task)?;
            let at = if let Some(w) = owned { Some(w.path) } else { match record["checkout"]["kind"].as_str() {
                Some("worktree") => record["checkout"]["path"]
                    .as_str()
                    .map(|p| fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p))),
                _ => Some(root.clone()),
            }};
            if at.as_deref() == Some(here.as_path()) {
                return Err(refuse(
                    "task_merge",
                    format!(
                        "This merge belongs to the task “{}”. Finish or abort it from the task.",
                        record["title"].as_str().unwrap_or("")
                    ),
                ));
            }
        }
        Ok(())
    }
    /// Back to exactly where the checkout was before the pull: HEAD, the index and the
    /// tracked files. Checked afterwards; anything else is reported, never retried.
    async fn pull_abort(&mut self, path: &Path, p: &Value) -> Result<()> {
        let operation = self.operation(path).await?;
        if operation.is_null() {
            return Err(refuse("no_operation", NO_OPERATION));
        }
        if p["confirmed"] != true {
            return Err(refuse(
                "confirmation_required",
                "Confirm before aborting the pull.",
            ));
        }
        let head = self.out(path, &["rev-parse", "HEAD"]).await?;
        let (expected, branch) = if operation["kind"] == "rebase" {
            let orig = operation["origHead"]
                .as_str()
                .filter(|s| valid_sha(s))
                .ok_or_else(|| refuse("git_state_unknown", "Git's record of where this rebase started is missing, so Cortex cannot check an abort. Inspect it in the terminal (Ctrl+J)."))?
                .to_owned();
            self.checked(path, args(&["rebase", "--abort"])).await?;
            (orig, operation["branch"].as_str().map(str::to_owned))
        } else {
            self.checked(path, args(&["merge", "--abort"])).await?;
            (head.trim().to_owned(), None)
        };
        let now = self.out(path, &["rev-parse", "HEAD"]).await?;
        let on = self.out(path, &["branch", "--show-current"]).await?;
        if now.trim() != expected
            || branch.is_some_and(|b| b != on.trim())
            || !self.operation(path).await?.is_null()
            || self.tracked_dirty(path).await?
        {
            return Err(refuse("git_state_unknown", "Git aborted, but this checkout is not exactly where it was before the pull. Inspect it in the terminal (Ctrl+J); nothing else was changed or retried."));
        }
        Ok(())
    }
    /// Finish a stopped pull once every conflicted file is resolved and marked resolved:
    /// the merge commit, or the rest of the rebase, which may stop again at its next
    /// conflict.
    async fn pull_continue(&mut self, path: &Path) -> Result<()> {
        let operation = self.operation(path).await?;
        if operation.is_null() {
            return Err(refuse("no_operation", NO_OPERATION));
        }
        let left = operation["conflicts"].as_array().map_or(0, Vec::len);
        if left > 0 {
            return Err(refuse(
                "unresolved_conflict",
                format!(
                    "{left} file{} still in conflict. Resolve {}, mark {} resolved, then continue.",
                    if left == 1 { " is" } else { "s are" },
                    if left == 1 { "it" } else { "them" },
                    if left == 1 { "it" } else { "them" }
                ),
            ));
        }
        // Only leftover markers block; whitespace that the remote commits brought is theirs.
        let check = self
            .run(path, args(&["diff", "--cached", "--check"]), false, None)
            .await?;
        if check.text.contains("leftover conflict marker") {
            return Err(refuse("conflict_markers", "A file marked resolved still contains conflict markers (<<<<<<<, =======, >>>>>>>). Edit it, mark it resolved again, then continue."));
        }
        if operation["kind"] == "merge" {
            let head = self.out(path, &["rev-parse", "HEAD"]).await?;
            let merge_head = self.out(path, &["rev-parse", "MERGE_HEAD"]).await?;
            self.checked(
                path,
                args(&["-c", "core.editor=true", "commit", "--no-edit"]),
            )
            .await?;
            let parents = self
                .out(path, &["show", "-s", "--format=%P", "HEAD"])
                .await?;
            // Hooks stay active; success alone cannot show a hook did not replace HEAD.
            if parents.split_whitespace().collect::<Vec<_>>()
                != vec![head.trim(), merge_head.trim()]
                || !self.operation(path).await?.is_null()
            {
                return Err(refuse("git_state_unknown", "Git made the merge commit, but it is not the commit Cortex expected. Inspect the checkout in the terminal (Ctrl+J); nothing was retried."));
            }
            return Ok(());
        }
        let out = self
            .run(
                path,
                args(&["-c", "core.editor=true", "rebase", "--continue"]),
                false,
                None,
            )
            .await?;
        let again = self.operation(path).await?;
        if !again.is_null() {
            if again["conflicts"].as_array().is_some_and(|c| !c.is_empty()) {
                return Err(stopped_at(&again));
            }
            return Err(refuse("rebase_stopped", "Git stopped the rebase again without a conflict, for example because a commit became empty. Inspect it in the terminal (Ctrl+J), or abort the pull."));
        }
        if !out.ok {
            return Err(failure("rebase", &out.error));
        }
        Ok(())
    }
    /// An external commit can carry the accepted identity only for the same
    /// project-folder branch, exact direct parent, and complete accepted content.
    pub(super) async fn prove_external_accepted_commit(
        &mut self,
        path: &Path,
        record: &Value,
        target: &str,
    ) -> Option<crate::native_effects::CommitObservation> {
        let source = accepted_commit_source(record, None)?;
        let parent = source["head"].as_str()?;
        if source["branch"] != target
            || !valid_sha(parent)
            || self.out(path, &["rev-parse", "HEAD"]).await.ok()?.trim() == parent
            || !self.operation(path).await.ok()?.is_null()
        {
            return None;
        }
        let (actual_parent, observed) =
            tokio::time::timeout(Duration::from_secs(30), self.prove_accepted_commit(path))
                .await
                .ok()??;
        (actual_parent == parent && observed.branch == target && source["content"] == observed.content)
            .then_some(observed)
    }
    /// A normal, clean single-parent commit. Compare its entire Git tree with the
    /// bounded raw-byte witness: status alone can hide filters, staged variants or
    /// index visibility flags.
    async fn prove_accepted_commit(
        &mut self,
        path: &Path,
    ) -> Option<(String, crate::native_effects::CommitObservation)> {
        let observed = self.prove_clean_tree(path).await?;
        let commit = self
            .bytes(
                path,
                &["--no-replace-objects", "cat-file", "commit", &observed.head],
            )
            .await
            .ok()?;
        // The raw object gives the real parent, independent of grafts or shallow history.
        let mut parents = commit
            .split(|b| *b == b'\n')
            .skip(1)
            .map_while(|line| line.strip_prefix(b"parent "));
        let parent = std::str::from_utf8(parents.next()?).ok()?;
        if !valid_sha(parent) || parents.next().is_some() {
            return None;
        }
        Some((parent.to_owned(), observed))
    }

    /// Bind the complete observed worktree and index to the current Git tree.
    /// Comparing raw blobs and modes also covers files hidden by status flags.
    pub(super) async fn prove_clean_tree(
        &mut self,
        path: &Path,
    ) -> Option<crate::native_effects::CommitObservation> {
        let observed = crate::native_effects::observe_commit(path.to_owned()).await?;
        self.matches_clean_tree(path, &observed).await?.then_some(observed)
    }

    pub(super) async fn matches_clean_tree(
        &mut self,
        path: &Path,
        observed: &crate::native_effects::CommitObservation,
    ) -> Option<bool> {
        let tree = self
            .bytes(
                path,
                &[
                    "--no-replace-objects",
                    "ls-tree",
                    "-r",
                    "-z",
                    &observed.head,
                ],
            )
            .await
            .ok()?;
        let tree = std::str::from_utf8(&tree).ok()?;
        if !tree.is_empty() && !tree.ends_with('\0') {
            return None;
        }
        let mut matched = 0;
        for entry in tree.split_terminator('\0') {
            let (meta, name) = entry.split_once('\t')?;
            let (mode, oid) = meta.split_once(" blob ")?;
            if observed.entries.get(name)? != &format!("{mode} {oid}") {
                return Some(false);
            }
            matched += 1;
        }
        if matched != observed.entries.len()
            || !self
                .success(
                    path,
                    &[
                        "--no-replace-objects",
                        "diff-index",
                        "--cached",
                        "--quiet",
                        "--no-ext-diff",
                        &observed.head,
                        "--",
                    ],
                )
                .await
                .ok()?
        {
            return Some(false);
        }
        Some(true)
    }

    pub async fn action(
        &mut self,
        root: &Path,
        project: &str,
        state: &Path,
        p: &Value,
    ) -> Result<Value> {
        let action = string(p, "action")?;
        if action == "fetch_background" {
            return self.fetch_background(root, state, p).await;
        }
        // The owner's own action, Git or not (a draft, an untracked file removed), is
        // never followed by a reused snapshot from before it.
        let _invalidate = snapshot_reuse::OnDrop;
        // Slow external Git effects must not hold the product/configuration writer lock.
        let git_lock = repo_lock(root);
        // Network and hook-running actions name themselves: a second Git action on this
        // project is then refused at once with that reason instead of waiting.
        let _lock = match action {
            "fetch" | "pull" | "push" => Lock::long(state, &git_lock, "git_in_progress",
                "A fetch, pull or push of this project is still running. Try again when it finishes.")?,
            "commit" | "revert_commit" | "git_init" => Lock::long(state, &git_lock, "git_in_progress",
                "A commit in this project is still running. Try again when it finishes.")?,
            "pull_continue" | "pull_abort" => Lock::long(state, &git_lock, "git_in_progress",
                "A pull of this project is still being continued or aborted. Try again when it finishes.")?,
            _ => Lock::new(state, &git_lock)?,
        };
        if action == "git_init" {
            if self.is_repo(root).await? || fs::symlink_metadata(root.join(".git")).is_ok() {
                return Err(refuse(
                    "repository_exists",
                    "This project already has a Git repository.",
                ));
            }
            self.checked(root, args(&["init"])).await?;
            return Ok(json!({"done":true,"hasGit":true}));
        }
        if !self.is_repo(root).await? {
            return Err(refuse("git_required","This folder has no Git repository. Initialize Git to use Git operations; tasks and review do not require it."));
        }
        if action == "fetch" {
            self.checked(root, args(&["fetch", "--prune"])).await?;
            return Ok(json!({"done":true}));
        }
        if action == "branch" {
            let name = string(p, "name")?;
            if !valid_branch(name)
                || name.starts_with('-')
                || !self
                    .success(root, &["check-ref-format", "--branch", name])
                    .await?
            {
                return Err(refuse("invalid_branch", "That is not a valid branch name."));
            }
            let mut a = args(&["branch", name]);
            if let Some(at) = p["at"].as_str().filter(|s| valid_sha(s)) {
                a.push(at.into());
            }
            self.checked(root, a).await?;
            return Ok(json!({"done":true}));
        }
        let wanted = p["checkoutId"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{project}:main"));
        let path = self.resolve(root, project, &wanted).await?;
        if path == root && action != "draft"
            && super::pull_handoff::active(&super::pull_handoff::read(state, project, root)?)
        {
            return Err(super::pull_handoff::busy());
        }
        if let Some(task) = p["taskId"].as_str() {
            if let Some(binding) = super::context::owned_checkout(root, project, task)? {
                if binding.id != wanted || binding.path != path {
                    return Err(refuse("worktree_binding_invalid", "Select the task's original checkout for this Git action."));
                }
            }
        }
        let bound = if path != root {
            match super::context::open(root, cortex_core::OpenMode::LiveReadOnly)? {
                Some(store) => store.read(|db| cortex_core::workspace::worktrees::desktop_draft_for_checkout(db, project, &wanted))
                    .map_err(super::context::core)?,
                None => None,
            }
        } else { None };
        // Pull can merge on a stale count and touches the index and worktree.
        // Protect a managed writer in the shared project folder too.
        if (bound.is_some() && action != "draft") || matches!(action, "pull" | "pull_abort" | "pull_continue") {
            super::context::require_idle_checkout(root, project, &path)?;
        }
        match action {
            "draft" => {
                let _state_lock = Lock::new(state, "machine.lock")?;
                let mut product = product(state, project)?;
                product["drafts"][&wanted] = json!(p["message"]
                    .as_str()
                    .unwrap_or("")
                    .chars()
                    .take(8000)
                    .collect::<String>());
                settings::write_json(&product_path(state, project)?, &product)?;
            }
            "stage" => {
                let name = relative(string(p, "path")?)?;
                if let Some(h) = p["hunk"].as_u64() {
                    let staged = p["staged"] == true;
                    let patch = self.hunk(&path, name, h as usize, !staged).await?;
                    let mut a = args(&["apply", "--cached"]);
                    if !staged {
                        a.push("-R".into());
                    }
                    self.run(&path, a, true, Some(patch)).await?;
                } else {
                    self.checked(
                        &path,
                        if p["staged"] == true {
                            args(&["add", "--", name])
                        } else {
                            args(&["restore", "--staged", "--", name])
                        },
                    )
                    .await?;
                }
            }
            "revert" => {
                if p["confirmed"] != true {
                    return Err(refuse(
                        "confirmation_required",
                        "Confirm before discarding changes.",
                    ));
                }
                let name = relative(string(p, "path")?)?;
                if let Some(h) = p["hunk"].as_u64() {
                    let patch = self.hunk(&path, name, h as usize, false).await?;
                    self.run(&path, args(&["apply", "-R"]), true, Some(patch))
                        .await?;
                } else if !self
                    .success(&path, &["ls-files", "--error-unmatch", "--", name])
                    .await?
                {
                    // unlink the link itself, never follow an untracked symlink.
                    let target = path.join(name);
                    let parent = fs::canonicalize(target.parent().unwrap())?;
                    if !parent.starts_with(fs::canonicalize(&path)?) {
                        return Err(refuse(
                            "invalid_path",
                            "That path is not inside this checkout.",
                        ));
                    }
                    if fs::symlink_metadata(&target).is_ok_and(|m| !m.is_dir()) {
                        fs::remove_file(target)?;
                    }
                } else {
                    self.checked(
                        &path,
                        args(&[
                            "restore",
                            "--source=HEAD",
                            "--staged",
                            "--worktree",
                            "--",
                            name,
                        ]),
                    )
                    .await?;
                }
            }
            "commit" => {
                let workspace = (path != root).then_some(wanted.as_str());
                let track_acceptance = p["amend"] != true
                    && product(state, project).ok().is_some_and(|p| {
                        p["tasks"].as_object().is_some_and(|tasks| {
                            tasks.values().any(|r| accepted_commit_source(r, workspace).is_some())
                        })
                    });
                let staged = self
                    .out(&path, &["diff", "--cached", "--name-only", "-z"])
                    .await?;
                if staged
                    .split('\0')
                    .any(|n| RESERVED.contains(&n.split('/').next().unwrap_or("")))
                {
                    return Err(refuse(
                        "private_index",
                        "Unstage Workspace helper data before committing.",
                    ));
                }
                let message = string(p, "message")?;
                if message.trim().is_empty() {
                    return Err(refuse("empty_message", "Write a commit message first."));
                }
                if staged.is_empty() {
                    let names: BTreeSet<_> = self
                        .status(&path)
                        .await?
                        .iter()
                        .filter_map(|f| f["path"].as_str().map(str::to_owned))
                        .collect();
                    if !names.is_empty() {
                        let mut a = args(&["add", "-A", "--"]);
                        // Literal pathspecs preserve filenames containing glob/pathspec syntax.
                        for name in names {
                            relative(&name)?;
                            a.push(format!(":(literal){name}"));
                        }
                        self.checked(&path, a).await?;
                    }
                }
                let mut a = args(&["commit", "-m", message]);
                if p["amend"] == true {
                    a.push("--amend".into());
                }
                self.checked(&path, a).await?;
                // Git already succeeded. Missing, incomplete or different evidence
                // must leave acceptance strict, not turn the Git commit into a failure.
                let proven = if track_acceptance {
                    tokio::time::timeout(Duration::from_secs(30), self.prove_accepted_commit(&path))
                        .await
                        .ok()
                        .flatten()
                } else {
                    None
                };
                let _state_lock = Lock::new(state, "machine.lock")?;
                let mut product = product(state, project)?;
                if let (Some((head, observed)), Some(tasks)) =
                    (proven, product["tasks"].as_object_mut())
                {
                    for record in tasks.values_mut() {
                        if accepted_commit_source(record, workspace).is_some_and(|source| {
                            source["head"] == head
                                && source["branch"] == observed.branch
                                && source["content"] == observed.content
                        }) {
                            record["acceptance"]["committedDigest"] = json!(observed.digest);
                        }
                    }
                }
                product["drafts"].as_object_mut().unwrap().remove(&wanted);
                settings::write_json(&product_path(state, project)?, &product)?;
            }
            "pull" => {
                let source = if path == root && p["mode"] == "merge" {
                    self.out(&path, &["rev-parse", "--verify", "HEAD"]).await.ok()
                } else { None };
                let result = self.pull(&path, p).await;
                if let Some(source) = source.filter(|_| result.as_ref().is_err_and(|e| e.code == "pull_conflict")) {
                    // Failure to bind an exact, bounded manifest does not undo the
                    // Git conflict or authorize a later handoff of different input.
                    let _ = super::pull_handoff::remember(state, project, root, p, source.trim(), self).await;
                }
                result?;
                if path == root { super::pull_handoff::save(state, project, root, &Value::Null)?; }
            }
            "pull_continue" | "pull_abort" => {
                self.held_by_task(root, project, state, &path).await?;
                if action == "pull_abort" {
                    self.pull_abort(&path, p).await?;
                } else {
                    self.pull_continue(&path).await?;
                }
                if path == root { super::pull_handoff::save(state, project, root, &Value::Null)?; }
            }
            "push" => {
                let branch = p["branch"].as_str().unwrap_or("");
                if let Some(task) = bound.as_deref() {
                    if super::context::owned_checkout(root, project, task)?.is_none_or(|w| w.branch != branch) {
                        return Err(refuse("worktree_binding_invalid", "Push only this task checkout's branch."));
                    }
                }
                if p["confirmed"] != true || !valid_branch(branch) {
                    return Err(refuse(
                        "confirmation_required",
                        "Confirm the remote and branch first.",
                    ));
                }
                // Validate the whole confirmed summary before any Git effect.
                let summary = match &p["summary"] {
                    Value::Null => None,
                    Value::String(text) => Some(super::short_text::confirmed_push_body(text)?),
                    _ => return Err(refuse("invalid_request", "Provide the push summary as text.")),
                };
                let remote = self
                    .configured_remote(&path, p["remote"].as_str().unwrap_or(""))
                    .await?;
                self.push(&path, state, project, &remote, branch, summary).await?;
            }
            "revert_commit" => {
                let sha = p["sha"].as_str().unwrap_or("");
                if p["confirmed"] != true || !valid_sha(sha) {
                    return Err(refuse(
                        "confirmation_required",
                        "Confirm before reverting a commit.",
                    ));
                }
                if !self
                    .success(&path, &["diff", "--cached", "--quiet"])
                    .await?
                {
                    return Err(refuse(
                        "dirty_index",
                        "Commit or unstage your selected changes before reverting a commit.",
                    ));
                }
                self.checked(&path, args(&["revert", "--no-commit", sha]))
                    .await?;
                self.checked(
                    &path,
                    args(&["commit", "-m", &format!("Revert commit {sha}")]),
                )
                .await?;
            }
            "delete_worktree" => {
                if wanted == format!("{project}:main") || p["confirmed"] != true {
                    return Err(refuse(
                        "confirmation_required",
                        "Only a confirmed separate worktree can be deleted.",
                    ));
                }
                if !self.clean(&path).await? {
                    return Err(refuse(
                        "dirty_worktree",
                        "Commit or move the work yourself first; cleanup never forces deletion.",
                    ));
                }
                self.checked(
                    root,
                    args(&["worktree", "remove", "--", &path.to_string_lossy()]),
                )
                .await?;
            }
            _ => {
                return Err(refuse(
                    "unsupported_action",
                    "This machine does not support that yet.",
                ))
            }
        }
        Ok(json!({"done":true}))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn git(root: &Path, a: &[&str]) {
        assert!(std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(a)
            .current_dir(root)
            .output()
            .unwrap()
            .status
            .success());
    }
    #[tokio::test]
    async fn git_user_environment_keeps_owner_git_config_and_scopes_auth() {
        use std::{
            ffi::OsStr,
            os::{
                fd::AsRawFd,
                unix::{
                    fs::{DirBuilderExt, FileTypeExt},
                    net::UnixListener,
                },
            },
        };

        struct Scratch(PathBuf);
        impl Scratch {
            fn path(&self) -> &Path {
                &self.0
            }
        }
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        // Respect the runner's private temporary root; keep socket paths short.
        let root = std::env::temp_dir();
        let path = root.join(format!("a{}", settings::unique()));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        let dir = Scratch(path);
        assert_eq!(dir.path().parent(), Some(root.as_path()));
        // Resolve through an open directory descriptor to fit sockaddr_un even
        // when the runner's private TMPDIR has a long absolute path.
        let dir_fd = fs::File::open(dir.path()).unwrap();
        let socket_dir = PathBuf::from(format!("/proc/self/fd/{}", dir_fd.as_raw_fd()));
        let agent = socket_dir.join("openssh_agent");
        let _agent = UnixListener::bind(&agent).unwrap();
        assert_eq!(
            fs::canonicalize(&agent).unwrap(),
            fs::canonicalize(dir.path().join("openssh_agent")).unwrap()
        );
        let empty_runtime = socket_dir.join("empty");
        fs::create_dir(&empty_runtime).unwrap();
        let uid = unsafe { libc::geteuid() };
        assert_eq!(git_ssh_socket(None, &empty_runtime, uid).await, None);

        let stale = socket_dir.join("old-agent");
        let listener = UnixListener::bind(&stale).unwrap();
        // Closing one descriptor is not enough if a concurrent fork retains
        // another before exec. Shut down the listener and model that overlap.
        let retained = listener.try_clone().unwrap();
        assert_eq!(
            unsafe { libc::shutdown(listener.as_raw_fd(), libc::SHUT_RDWR) },
            0,
            "shut down the fake SSH listener: {}",
            std::io::Error::last_os_error()
        );
        drop(listener);
        assert!(fs::metadata(&stale).unwrap().file_type().is_socket());
        assert_eq!(
            git_ssh_socket(Some(stale.clone()), &empty_runtime, uid).await,
            None
        );
        let read = |key: &str| match key {
            "XDG_RUNTIME_DIR" => Some(socket_dir.as_os_str().to_owned()),
            "SSH_AUTH_SOCK" => Some(stale.as_os_str().to_owned()),
            "XDG_CACHE_HOME" => Some("/owner/cache".into()),
            "DBUS_SESSION_BUS_ADDRESS" => Some("unix:path=/session/bus".into()),
            "GH_CONFIG_DIR" => Some("/owner/gh".into()),
            "GH_TOKEN" | "GIT_ASKPASS" | "GIT_SSH_COMMAND" | "GIT_CONFIG_GLOBAL" => {
                Some("do-not-forward".into())
            }
            _ => None,
        };
        for network in [false, true] {
            let mut cmd = Command::new("git");
            cmd.env_clear()
                .env("XDG_CONFIG_HOME", "/dev/config")
                .env("XDG_RUNTIME_DIR", "/dev/runtime")
                .env("GIT_TERMINAL_PROMPT", "0");
            git_user_environment(&mut cmd, network, read).await;
            let env: BTreeMap<_, _> = cmd.as_std().get_envs().collect();
            assert!(!env.contains_key(OsStr::new("XDG_CONFIG_HOME")));
            assert_eq!(env[OsStr::new("GIT_TERMINAL_PROMPT")], Some(OsStr::new("0")));
            assert_eq!(
                env.get(OsStr::new("SSH_AUTH_SOCK")).copied().flatten(),
                network.then_some(agent.as_os_str())
            );
            let runtime = if network {
                socket_dir.as_path()
            } else {
                Path::new("/dev/runtime")
            };
            assert_eq!(env[OsStr::new("XDG_RUNTIME_DIR")], Some(runtime.as_os_str()));
            for key in ["DBUS_SESSION_BUS_ADDRESS", "GH_CONFIG_DIR", "XDG_CACHE_HOME"] {
                assert_eq!(env.contains_key(OsStr::new(key)), network);
            }
            for key in ["GH_TOKEN", "GIT_ASKPASS", "GIT_SSH_COMMAND", "GIT_CONFIG_GLOBAL"] {
                assert!(!env.contains_key(OsStr::new(key)));
            }
        }

        let mut no_agent = Command::new("git");
        no_agent.env_clear().env("SSH_AUTH_SOCK", &stale);
        git_user_environment(&mut no_agent, true, |key| match key {
            "XDG_RUNTIME_DIR" => Some(empty_runtime.as_os_str().to_owned()),
            _ => read(key),
        })
        .await;
        assert!(
            no_agent
                .as_std()
                .get_envs()
                .all(|(key, value)| key != "SSH_AUTH_SOCK" || value.is_none())
        );
        drop(retained);

        let preferred = socket_dir.join("preferred-agent");
        let _preferred = UnixListener::bind(&preferred).unwrap();
        assert_eq!(
            git_ssh_socket(Some(preferred.clone()), &socket_dir, uid).await,
            Some(preferred)
        );
        assert_eq!(
            git_ssh_socket(Some(stale), &socket_dir, uid.wrapping_add(1)).await,
            None
        );
        let mut cmd = Command::new("git");
        git_user_environment(&mut cmd, false, |key| {
            (key == "XDG_CONFIG_HOME").then(|| "/owner/config".into())
        }).await;
        let config = cmd.as_std().get_envs().find(|(key, _)| *key == "XDG_CONFIG_HOME");
        assert_eq!(config.and_then(|(_, value)| value), Some(OsStr::new("/owner/config")));
    }

    /// A failing Git command's stderr, as the service runs Git (C locale, no prompts).
    fn refused_stderr(root: &Path, a: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(a)
            .current_dir(root)
            .env("LC_ALL", "C")
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .unwrap();
        assert!(!out.status.success(), "{a:?} succeeded");
        String::from_utf8_lossy(&out.stderr).into_owned()
    }
    /// Push and pull refusals name their cause and the next step from real Git output, never the output itself.
    #[test]
    fn git_refusals_are_classified_from_real_git_output() {
        let base = std::env::temp_dir().join(format!("cw-git-refusals-{}", settings::unique()));
        let origin = base.join("origin.git");
        let (a, b) = (base.join("a"), base.join("b"));
        fs::create_dir_all(&base).unwrap();
        git(
            &base,
            &[
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                origin.to_str().unwrap(),
            ],
        );
        for clone in [&a, &b] {
            git(
                &base,
                &[
                    "clone",
                    "-q",
                    origin.to_str().unwrap(),
                    clone.to_str().unwrap(),
                ],
            );
            git(clone, &["checkout", "-q", "-B", "main"]);
        }
        fs::write(a.join("a.txt"), "a\n").unwrap();
        git(&a, &["add", "."]);
        git(&a, &["commit", "-q", "-m", "a"]);
        git(&a, &["push", "-q", "-u", "origin", "main"]);
        git(&b, &["pull", "-q", "origin", "main"]);
        git(&b, &["branch", "-q", "--set-upstream-to=origin/main"]);
        // Both sides move on: the histories diverge.
        fs::write(a.join("a.txt"), "a2\n").unwrap();
        git(&a, &["commit", "-q", "-am", "a2"]);
        git(&a, &["push", "-q"]);
        fs::write(b.join("b.txt"), "b\n").unwrap();
        git(&b, &["add", "."]);
        git(&b, &["commit", "-q", "-m", "b"]);
        let push = failure(
            "push",
            &refused_stderr(&b, &["push", "--", "origin", "main"]),
        );
        assert_eq!(push.code, "push_not_fast_forward", "{}", push.message);
        assert!(
            push.message.contains("Nothing was pushed") && push.message.contains("terminal"),
            "{}",
            push.message
        );
        // Git's porcelain format puts the rejection reason on stdout.
        let porcelain = std::process::Command::new("git")
            .args(["push", "--porcelain", "--", "origin", "main"])
            .current_dir(&b).env("LC_ALL", "C").env("GIT_TERMINAL_PROMPT", "0")
            .output().unwrap();
        assert!(!porcelain.status.success());
        let diagnostic = format!("{}\n{}", String::from_utf8_lossy(&porcelain.stderr), String::from_utf8_lossy(&porcelain.stdout));
        assert_eq!(failure("push", &diagnostic).code, "push_not_fast_forward");
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let actual = runtime.block_on(async {
            Git::new().out(&b, &["push", "--porcelain", "--no-follow-tags", "--", "origin", "main:refs/heads/main"]).await.err().unwrap()
        });
        assert_eq!(actual.code, "push_not_fast_forward", "{}", actual.message);
        assert!(actual.message.contains("Reason:"));
        let success = runtime.block_on(async {
            Git::new().out(&a, &["push", "--porcelain", "--", "origin", "main:refs/heads/main"]).await
        });
        assert!(success.is_ok());
        let missing = base.join("missing.git");
        let unreachable = runtime.block_on(async {
            Git::new().out(&a, &["push", "--porcelain", "--", missing.to_str().unwrap(), "main:refs/heads/main"]).await.err().unwrap()
        });
        assert_eq!(unreachable.code, "remote_unreachable");
        assert!(unreachable.message.contains("Reason:"));
        git(&b, &["fetch", "-q"]);
        let pull = failure("pull", &refused_stderr(&b, &["pull", "--ff-only"]));
        assert_eq!(pull.code, "pull_not_fast_forward", "{}", pull.message);
        assert!(pull.message.contains("diverged"), "{}", pull.message);
        git(&b, &["checkout", "-q", "-b", "loose"]);
        let upstream = failure("pull", &refused_stderr(&b, &["pull", "--ff-only"]));
        assert_eq!(upstream.code, "upstream_required", "{}", upstream.message);
        // A server-side hook refusal, and one that reports a protected branch as GitHub does.
        let hook = origin.join("hooks/pre-receive");
        for (script, code) in [
            ("#!/bin/sh\necho 'policy says no' >&2\nexit 1\n", "git_hook_rejected"),
            ("#!/bin/sh\necho 'GH006: Protected branch update failed for refs/heads/main.' >&2\nexit 1\n", "push_protected_branch"),
        ] {
            fs::write(&hook, script).unwrap();
            fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            fs::write(a.join("a.txt"), format!("{code}\n")).unwrap();
            git(&a, &["commit", "-q", "-am", code]);
            let refused = failure("push", &refused_stderr(&a, &["push", "--", "origin", "main"]));
            assert_eq!(refused.code, code, "{}", refused.message);
            assert!(!refused.message.contains("policy says no") && !refused.message.contains("GH006"));
        }
        // Exercise the service path with a remote hook containing fake credentials.
        let token = format!("ghp_{}", "z".repeat(25));
        fs::write(&hook, format!("#!/bin/sh\necho 'denied {token} https://user:pass@example.invalid/repo' >&2\nexit 1\n")).unwrap();
        let actual = runtime.block_on(async {
            Git::new().out(&a, &["push", "--porcelain", "--", "origin", "main:refs/heads/main"]).await.err().unwrap()
        });
        assert_eq!(actual.code, "git_hook_rejected");
        assert!(actual.message.contains("Reason:") && actual.message.contains("https://***@example.invalid"));
        assert!(!actual.message.contains(&token) && !actual.message.contains("user:pass"));
        let gone = failure(
            "push",
            &refused_stderr(
                &a,
                &[
                    "push",
                    "--",
                    base.join("missing.git").to_str().unwrap(),
                    "main",
                ],
            ),
        );
        assert_eq!(gone.code, "remote_unreachable", "{}", gone.message);
        // Authentication needs a real server; these are Git's own messages for it.
        for text in [
            "remote: Invalid username or password.\nfatal: Authentication failed for 'https://example.invalid/o/r.git/'\n",
            "git@example.invalid: Permission denied (publickey).\nfatal: Could not read from remote repository.\n",
            "fatal: could not read Username for 'https://example.invalid': terminal prompts disabled\n",
        ] {
            let auth = failure("fetch", text);
            assert_eq!(auth.code, "git_auth_failed", "{text}");
            assert!(!auth.message.contains("example.invalid"));
        }
        assert_eq!(
            failure("commit", "error: something else\n").code,
            "git_failed"
        );
        // Outside push, pull and fetch nothing is classified, whatever the output says.
        for verb in ["commit", "merge", "revert", "status"] {
            assert_eq!(
                failure(
                    verb,
                    "remote: pre-receive hook declined\nfatal: Authentication failed\n"
                )
                .code,
                "git_failed"
            );
        }
        fs::remove_dir_all(base).unwrap();
    }
    /// The snapshot without the relative commit times (`when`, e.g. "3 seconds ago"):
    /// two separate reads of an unchanged checkout differ only there as the clock moves.
    fn timeless(snapshot: &Value) -> Value {
        match snapshot {
            Value::Object(map) => Value::Object(
                map.iter()
                    .filter(|(k, _)| k.as_str() != "when")
                    .map(|(k, v)| (k.clone(), timeless(v)))
                    .collect(),
            ),
            Value::Array(items) => Value::Array(items.iter().map(timeless).collect()),
            other => other.clone(),
        }
    }
    /// A worktree whose folder the owner deleted (`git worktree list` marks it prunable) must
    /// not fail the whole snapshot, and must never be reported as "Git is not installed".
    #[tokio::test]
    async fn a_deleted_worktree_folder_keeps_the_snapshot_and_is_not_missing_git() {
        let base = std::env::temp_dir().join(format!("cw-gone-tree-{}", settings::unique()));
        let root = base.join("repo");
        let gone = base.join("gone");
        fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        fs::write(root.join("a.txt"), "a\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "init"]);
        git(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "side",
                gone.to_str().unwrap(),
            ],
        );
        fs::remove_dir_all(&gone).unwrap();
        let state = base.join("state");
        fs::create_dir_all(&state).unwrap();
        let mut g = Git::new();
        let snapshot = g
            .snapshot(&root, "p", &state, Some(&json!({"tasks":{}})))
            .await
            .unwrap();
        assert_eq!(
            snapshot["checkouts"].as_array().unwrap().len(),
            2,
            "{snapshot}"
        );
        let refused = g.out(&gone, &["status"]).await.unwrap_err();
        assert_eq!(refused.code, "checkout_missing");
        fs::create_dir(&gone).unwrap();
        fs::write(gone.join("unrelated.txt"), "not part of the checkout\n").unwrap();
        let context = json!({"tasks":{"stale":{"baseRevision":"HEAD","checkout":{
            "kind":"worktree","path":gone,"branch":"side"}}}});
        let snapshot = g.snapshot(&root, "p", &state, Some(&context)).await.unwrap();
        assert_eq!(snapshot["openBranch"], "main");
        assert_eq!(snapshot["commits"].as_array().unwrap().len(), 1);
        assert_eq!(snapshot["checkouts"][1]["unavailable"], true);
        assert_eq!(snapshot["checkouts"][1]["files"], json!([]));
        assert!(snapshot["taskDiffs"]["stale"]["reason"].is_string());
        let id = snapshot["checkouts"][1]["id"].as_str().unwrap();
        assert_eq!(g.resolve(&root, "p", id).await.unwrap_err().code, "checkout_missing");
        fs::remove_dir_all(base).unwrap();
    }
    /// Tasks of one folder on one base revision share a single diff and status read,
    /// and each still shows the whole task diff, untracked files included.
    #[tokio::test]
    async fn tasks_on_one_base_share_the_snapshot_reads() {
        let base = std::env::temp_dir().join(format!("cw-shared-base-{}", settings::unique()));
        let root = base.join("repo");
        fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        fs::write(root.join("a.txt"), "a\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "init"]);
        let head = String::from_utf8(
            std::process::Command::new("git")
                .args(["rev-parse", "HEAD"])
                .current_dir(&root)
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_owned();
        fs::write(root.join("a.txt"), "a\nb\n").unwrap();
        fs::write(root.join("new.txt"), "n\n").unwrap();
        let state = base.join("state");
        fs::create_dir_all(&state).unwrap();
        let task = |kind: &str| json!({"baseRevision":head,"checkout":{"kind":kind}});
        let product = json!({"tasks":{"t1":task("main"),"t2":task("main"),"t3":{"checkout":{"kind":"main"}}}});
        let snapshot = Git::new()
            .snapshot(&root, "p", &state, Some(&product))
            .await
            .unwrap();
        let diffs = &snapshot["taskDiffs"];
        assert_eq!(diffs["t1"], diffs["t2"], "{snapshot}");
        assert!(diffs.get("t3").is_none(), "{snapshot}");
        let paths: BTreeSet<_> = diffs["t1"]["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["path"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            paths,
            BTreeSet::from(["a.txt".to_owned(), "new.txt".to_owned()])
        );
        assert_eq!(
            snapshot["checkouts"][0]["files"].as_array().unwrap().len(),
            2,
            "{snapshot}"
        );
        fs::remove_dir_all(base).unwrap();
    }
    fn head(root: &Path) -> String {
        let out = std::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(root)
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }
    fn fixture(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("cw-{tag}-{}", settings::unique()));
        let root = base.join("repo");
        let state = base.join("state");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&state).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        (base, root, state)
    }
    fn task_on(base: &str) -> Value {
        json!({"tasks":{"t1":{"baseRevision":base,"checkout":{"kind":"main"}}}})
    }
    const OVER: &str = "The task diff exceeds the display limit; review it in Git.";
    /// A task diff whose modified paths alone exceed the display limit is decided from
    /// that cheaper read, stopped at the bound: the full diff (with rename detection) is
    /// never run, and nothing is read past the bound.
    #[tokio::test]
    async fn an_over_limit_task_diff_is_decided_without_reading_it() {
        let (base, root, state) = fixture("over-limit");
        let lines = 120_000;
        let body = |tag: &str| {
            (0..lines)
                .map(|i| format!("{tag}{i}\n"))
                .collect::<String>()
        };
        fs::write(root.join("big.txt"), body("o")).unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "init"]);
        let start = head(&root);
        fs::write(root.join("big.txt"), body("n")).unwrap();
        git(&root, &["commit", "-q", "-am", "rewrite"]);
        let snapshot = Git::new()
            .snapshot(&root, "p", &state, Some(&task_on(&start)))
            .await
            .unwrap();
        assert_eq!(
            snapshot["taskDiffs"]["t1"],
            json!({"files":[],"reason":OVER}),
            "{snapshot}"
        );
        let reads = snapshot_reuse::reads(&root);
        let task_reads = |renames: bool| {
            reads
                .iter()
                .filter(|(a, _)| a.contains(&"--unified=3".to_owned()) && a.contains(&start))
                .filter(|(a, _)| a.contains(&"--no-renames".to_owned()) != renames)
                .map(|r| r.1)
                .collect::<Vec<_>>()
        };
        assert_eq!(task_reads(true), Vec::<usize>::new(), "{reads:?}");
        assert_eq!(task_reads(false), vec![MAX_DIFF + 1], "{reads:?}");
        assert!(
            reads.iter().all(|(_, bytes)| *bytes <= MAX_DIFF + 1),
            "{reads:?}"
        );
        fs::remove_dir_all(base).unwrap();
    }
    /// A diff the cheaper read cannot rule out (here an added file) is read only up to
    /// the display limit: the read stops (the child is killed) at the bound, same reason.
    #[tokio::test]
    async fn a_task_diff_read_stops_at_the_display_limit() {
        let (base, root, state) = fixture("stop-at-limit");
        fs::write(root.join("a.txt"), "a\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "init"]);
        let start = head(&root);
        fs::write(root.join("big.txt"), "x\n".repeat(300_000)).unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "big"]);
        let snapshot = Git::new()
            .snapshot(&root, "p", &state, Some(&task_on(&start)))
            .await
            .unwrap();
        assert_eq!(
            snapshot["taskDiffs"]["t1"],
            json!({"files":[],"reason":OVER}),
            "{snapshot}"
        );
        let reads = snapshot_reuse::reads(&root);
        let full = reads
            .iter()
            .filter(|(a, _)| a.contains(&"--unified=3".to_owned()) && a.contains(&start))
            .filter(|(a, _)| !a.contains(&"--no-renames".to_owned()))
            .collect::<Vec<_>>();
        assert_eq!(full.len(), 1, "{reads:?}");
        assert_eq!(full[0].1, MAX_DIFF + 1, "{reads:?}");
        fs::remove_dir_all(base).unwrap();
    }
    /// Commit counts equal `git log --shortstat` (root, rename and merge commits
    /// included) and are computed once per commit: a repeated list reruns no statistics,
    /// and a new commit computes only its own.
    #[tokio::test]
    async fn commit_statistics_are_computed_once_per_commit() {
        let (base, root, _state) = fixture("commit-stats");
        fs::write(root.join("a.txt"), "a\nb\nc\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "root"]);
        git(&root, &["mv", "a.txt", "b.txt"]);
        git(&root, &["commit", "-q", "-m", "rename"]);
        git(&root, &["checkout", "-q", "-b", "side"]);
        fs::write(root.join("s.txt"), "s\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "side"]);
        git(&root, &["checkout", "-q", "main"]);
        fs::write(root.join("m.txt"), "m\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "main"]);
        git(&root, &["merge", "-q", "--no-ff", "-m", "merge", "side"]);
        git(&root, &["commit", "-q", "--allow-empty", "-m", "empty"]);
        let old = std::process::Command::new("git")
            .args([
                "log",
                "--no-ext-diff",
                "--no-textconv",
                "-n",
                "100",
                "--format=%x1e%H",
                "--shortstat",
            ])
            .current_dir(&root)
            .output()
            .unwrap();
        let expected = String::from_utf8(old.stdout)
            .unwrap()
            .split('\x1e')
            .filter(|b| !b.trim().is_empty())
            .map(|b| {
                let (hash, tail) = b.split_once('\n').unwrap_or((b, ""));
                let (files, add, del) = shortstat(tail);
                (hash[..7].to_owned(), json!([files, add, del]))
            })
            .collect::<Vec<_>>();
        let counted = |rows: &[Value]| {
            rows.iter()
                .map(|r| {
                    (
                        r["sha"].as_str().unwrap()[..7].to_owned(),
                        json!([r["files"], r["add"], r["del"]]),
                    )
                })
                .collect::<Vec<_>>()
        };
        let stat_reads = || {
            snapshot_reuse::reads(&root)
                .into_iter()
                .filter(|(a, _)| a.contains(&"--shortstat".to_owned()))
                .map(|(a, _)| a)
                .collect::<Vec<_>>()
        };
        let mut g = Git::new();
        let first = g.commits(&root).await.unwrap();
        assert_eq!(counted(&first), expected);
        assert!(
            expected.iter().any(|(_, c)| c == &json!([0, 0, 0])),
            "{expected:?}"
        );
        let before = stat_reads().len();
        assert!(before >= 1);
        // `when` is the commit's age in words, so it may tick between the two reads.
        let timeless = |mut rows: Vec<Value>| {
            for r in &mut rows {
                r.as_object_mut().unwrap().remove("when");
            }
            rows
        };
        assert_eq!(
            timeless(g.commits(&root).await.unwrap()),
            timeless(first.clone())
        );
        assert_eq!(
            stat_reads().len(),
            before,
            "known commits were diffed again"
        );
        git(&root, &["commit", "-q", "--allow-empty", "-m", "next"]);
        let next = head(&root);
        let again = g.commits(&root).await.unwrap();
        assert_eq!(again.len(), first.len() + 1);
        let reads = stat_reads();
        assert_eq!(reads.len(), before + 1, "{reads:?}");
        let hashes = reads[before]
            .iter()
            .filter(|a| a.len() == 40)
            .collect::<Vec<_>>();
        assert_eq!(hashes, vec![&next], "{reads:?}");
        fs::remove_dir_all(base).unwrap();
    }
    /// An unchanged checkout is served from the reuse slot without rereading Git status,
    /// diffs, the tree or the log; the owner's own action through the service ends reuse at once.
    #[tokio::test]
    async fn an_unchanged_snapshot_is_reused_until_an_owner_action() {
        snapshot_reuse::isolated(check_snapshot_reuse()).await;
    }

    #[tokio::test]
    async fn plain_folder_snapshot_reuses_tree_until_metadata_changes() {
        snapshot_reuse::isolated(async {
            let (base, root, state) = fixture("plain-reuse");
            fs::remove_dir_all(root.join(".git")).unwrap();
            fs::write(root.join("first"), "a").unwrap();
            let dependency = root.join("node_modules/dep");
            fs::create_dir_all(&dependency).unwrap();
            tokio::time::sleep(Duration::from_millis(3100)).await;
            let context = json!({"tasks":{}});
            let mut git = Git::new();
            let first = git
                .snapshot(&root, "p", &state, Some(&context))
                .await
                .unwrap();
            assert_eq!(first["tree"], json!(["first"]));

            // Reusing a distinct cache entry proves folder_tree was not used again.
            let slot = snapshot_reuse::slot(&root, "p");
            slot.lock().await.as_mut().unwrap().value["tree"] = json!(["cached"]);
            fs::write(dependency.join("ignored"), "not in the snapshot").unwrap();
            let second = git
                .snapshot(&root, "p", &state, Some(&context))
                .await
                .unwrap();
            assert_eq!(second["tree"], json!(["cached"]));

            fs::rename(root.join("first"), root.join("second")).unwrap();
            let changed = git
                .snapshot(&root, "p", &state, Some(&context))
                .await
                .unwrap();
            assert_eq!(changed["tree"], json!(["second"]));
            fs::remove_dir_all(base).unwrap();
        })
        .await;
    }

    async fn check_snapshot_reuse() {
        let (base, root, state) = fixture("reuse");
        fs::write(root.join("a.txt"), "a\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "init"]);
        let start = head(&root);
        fs::write(root.join("a.txt"), "a\nb\n").unwrap();
        fs::write(root.join("new.txt"), "n\n").unwrap();
        // `folder_signal` refuses to vouch for anything changed in the last two seconds.
        tokio::time::sleep(Duration::from_millis(3100)).await;
        let context = task_on(&start);
        let status_reads = || {
            snapshot_reuse::reads(&root)
                .iter()
                .filter(|(a, _)| a.contains(&"status".to_owned()))
                .count()
        };
        let mut g = Git::new();
        let first = g
            .snapshot(&root, "p", &state, Some(&context))
            .await
            .unwrap();
        let fresh = status_reads();
        assert!(fresh > 0);
        // Model an unrelated Git write in another test. The spawned task does
        // not inherit this test's task-local cache, so it invalidates the shared cache.
        tokio::spawn(async { snapshot_reuse::invalidate() })
            .await
            .unwrap();
        let second = g
            .snapshot(&root, "p", &state, Some(&context))
            .await
            .unwrap();
        assert_eq!(
            status_reads(),
            fresh,
            "an unrelated invalidation caused an unchanged snapshot to be read again"
        );
        assert_eq!(second, first);
        // A changed task context is not served from reuse.
        let other = json!({"tasks":{}});
        let changed = g.snapshot(&root, "p", &state, Some(&other)).await.unwrap();
        assert_ne!(timeless(&changed), timeless(&first));
        assert!(status_reads() > fresh);
        // A fresh read, so its relative commit times may have moved on since `first`.
        let reread = g
            .snapshot(&root, "p", &state, Some(&context))
            .await
            .unwrap();
        assert_eq!(timeless(&reread), timeless(&first));
        let reused = status_reads();
        // Served from reuse: byte-identical to the read it reuses, times included.
        assert_eq!(
            g.snapshot(&root, "p", &state, Some(&context))
                .await
                .unwrap(),
            reread
        );
        assert_eq!(status_reads(), reused);
        // An owner action that changes nothing the key sees still ends reuse...
        g.action(&root, "p", &state, &json!({"action":"draft","message":"m"}))
            .await
            .unwrap();
        g.snapshot(&root, "p", &state, Some(&context))
            .await
            .unwrap();
        assert!(
            status_reads() > reused,
            "a snapshot from before an owner action was reused"
        );
        // ...and staging shows at once.
        g.action(
            &root,
            "p",
            &state,
            &json!({"action":"stage","path":"a.txt","staged":true}),
        )
        .await
        .unwrap();
        let staged = g
            .snapshot(&root, "p", &state, Some(&context))
            .await
            .unwrap();
        let stages = staged["checkouts"][0]["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                (
                    f["path"].as_str().unwrap().to_owned(),
                    f["stage"].as_str().unwrap().to_owned(),
                )
            })
            .collect::<Vec<_>>();
        assert!(
            stages.contains(&("a.txt".to_owned(), "staged".to_owned())),
            "{staged}"
        );
        fs::remove_dir_all(base).unwrap();
    }
    #[tokio::test]
    async fn stale_task_checkout_does_not_hide_project_git() {
        let root = std::env::temp_dir().join(format!("cw-stale-checkout-{}", settings::unique()));
        fs::create_dir(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        git(&root, &["init", "-b", "main"]);
        fs::write(root.join("base.txt"), "base\n").unwrap();
        git(&root, &["add", "base.txt"]);
        git(&root, &["commit", "-m", "initial"]);
        let context = json!({"tasks":{
            "lost":{"baseRevision":"HEAD","checkout":{
                "kind":"worktree","path":root.join("missing"),"branch":"gone"}},
            "removed":{"baseRevision":"HEAD","checkout":{
                "kind":"worktree","path":root.join("removed"),"branch":"gone"},
                "integration":{"worktreeCleanup":"removed"}}
        }});
        let snapshot = Git::new().snapshot(&root, "p", &root, Some(&context)).await.unwrap();
        assert_eq!(snapshot["openBranch"], "main");
        assert_eq!(snapshot["checkouts"][0]["id"], "p:main");
        assert_eq!(snapshot["commits"].as_array().unwrap().len(), 1);
        assert_eq!(snapshot["taskDiffs"]["lost"]["reason"], "The task worktree is missing or its branch changed.");
        assert_eq!(snapshot["taskDiffs"]["removed"]["reason"], "The removed worktree has no retained source revision.");
    }

    #[tokio::test]
    async fn repeated_task_previews_can_exceed_frame_without_hiding_git() {
        let root = std::env::temp_dir().join(format!("cw-task-previews-{}", settings::unique()));
        fs::create_dir(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        git(&root, &["init", "-b", "main"]);
        fs::write(root.join("base.txt"), "before\n").unwrap();
        git(&root, &["add", "base.txt"]);
        git(&root, &["commit", "-m", "initial"]);
        let line = format!("changed {}\n", "padding ".repeat(400));
        fs::write(root.join("base.txt"), line.repeat(40)).unwrap();
        const TASKS: usize = 80;
        let tasks = (0..TASKS)
            .map(|number| (format!("task-{number}"), json!({"baseRevision":"HEAD","checkout":{"kind":"main"}})))
            .collect::<serde_json::Map<_, _>>();
        let context = json!({"tasks":tasks});
        let snapshot = Git::new().snapshot(&root, "p", &root, Some(&context)).await.unwrap();
        assert_eq!(snapshot["openBranch"], "main");
        assert_eq!(snapshot["taskDiffs"].as_object().unwrap().len(), TASKS);
        let file = &snapshot["taskDiffs"]["task-0"]["files"][0];
        assert_eq!(file["path"], "base.txt");
        assert_eq!(file["add"], 40);
        assert_eq!(file["hunks"], json!([]));
        assert!(serde_json::to_vec(&snapshot).unwrap().len() <= FRAME_BUDGET);
    }

    /// A working tree whose diff is larger than a frame must neither stall until the Git
    /// timeout nor fail the snapshot: hunks are dropped, counts stay, and the cleanliness
    /// check used by archive never builds the diff at all.
    #[tokio::test]
    async fn oversized_diff_degrades_promptly() {
        let root = std::env::temp_dir().join(format!("cw-big-diff-{}", settings::unique()));
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q"]);
        let lines = workspace_protocol::FRAME_BYTES / 40 + 1000;
        let body = |tag: &str| {
            (0..lines)
                .map(|i| format!("{tag} line {i:08} padding padding\n"))
                .collect::<String>()
        };
        fs::write(root.join("big.txt"), body("old")).unwrap();
        fs::write(root.join("small.txt"), "a\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "init"]);
        fs::write(root.join("big.txt"), body("new")).unwrap();
        let started = std::time::Instant::now();
        let mut g = Git::new();
        assert!(!g.clean(&root).await.unwrap());
        let files = g.status(&root).await.unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0]["path"], "big.txt");
        assert_eq!(files[0]["add"], lines as u64);
        assert_eq!(files[0]["del"], lines as u64);
        assert_eq!(files[0]["hunks"], json!([]));
        let refused = g.out(&root, &["diff", "--unified=3"]).await.unwrap_err();
        assert_eq!(refused.code, "git_output_too_large");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{:?}",
            started.elapsed()
        );
        git(&root, &["checkout", "--", "big.txt"]);
        assert!(g.clean(&root).await.unwrap());
        fs::write(root.join("new.txt"), "n\n").unwrap();
        assert!(!g.clean(&root).await.unwrap());
        fs::remove_dir_all(root).unwrap();
    }
    #[tokio::test]
    async fn ssh_display_url_resolves_to_live_name_without_network() {
        let root = std::env::temp_dir().join(format!("cw-ssh-resolution-{}", settings::unique()));
        fs::create_dir(&root).unwrap();
        for a in [
            vec!["init"],
            vec![
                "remote",
                "add",
                "origin",
                "git@example.invalid:owner/repo.git",
            ],
        ] {
            assert!(std::process::Command::new("git")
                .args(a)
                .current_dir(&root)
                .output()
                .unwrap()
                .status
                .success());
        }
        assert_eq!(
            Git::new()
                .configured_remote(&root, "git@example.invalid:owner/repo.git")
                .await
                .unwrap(),
            "origin"
        );
        fs::remove_dir_all(root).unwrap();
    }
}
pub(super) fn valid_branch(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b))
}
pub(super) fn full_commit_id(sha: &str) -> bool {
    matches!(sha.len(), 40 | 64) && valid_sha(sha)
}
fn valid_sha(sha: &str) -> bool {
    (4..=64).contains(&sha.len())
        && sha
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn clean_remote(url: &str) -> String {
    let text = url.trim();
    if let Some((scheme, rest)) = text.split_once("://") {
        let (authority, tail) = rest.split_once('/').unwrap_or((rest, ""));
        let host = authority.rsplit('@').next().unwrap_or(authority);
        return format!(
            "{scheme}://{host}{}{tail}",
            if rest.contains('/') { "/" } else { "" }
        );
    }
    text.to_owned()
}
fn parse_worktrees(text: &str) -> Vec<Value> {
    let mut result = Vec::new();
    let mut entry = json!({});
    for field in text.split('\0') {
        if field.is_empty() {
            if entry.get("path").is_some() {
                result.push(std::mem::replace(&mut entry, json!({})));
            }
        } else if let Some(path) = field.strip_prefix("worktree ") {
            entry["path"] = json!(path);
        } else if let Some(branch) = field.strip_prefix("branch refs/heads/") {
            entry["branch"] = json!(branch);
        } else if field == "detached" {
            entry["branch"] = json!("");
        } else if field == "prunable" || field.starts_with("prunable ") {
            entry["prunable"] = json!(true);
        }
    }
    result
}

fn checkout_id(project: &str, path: &str, main: bool) -> String {
    if main {
        format!("{project}:main")
    } else {
        format!("{project}:wt:{}", &revision(path.as_bytes())[..16])
    }
}
fn track(text: &str, kind: &str) -> u64 {
    text.split_once(&format!("{kind} "))
        .and_then(|(_, s)| s.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok())
        .unwrap_or(0)
}
#[allow(clippy::too_many_arguments)]
fn checkout(
    id: &str,
    project: &str,
    kind: &str,
    branch: &str,
    path: &Path,
    task: Option<&str>,
    base: &str,
    up: &str,
    ahead: u64,
    behind: u64,
    files: Vec<Value>,
    draft: &str,
) -> Value {
    json!({"id":id,"projectId":project,"kind":kind,"branch":branch,"path":path,"taskId":task,"label":null,"base":base,"upstream":up,
        "ahead":ahead,"behind":behind,"behindOf":{},"files":files,"draft":draft,"sources":{},"updateConflict":null})
}
/// Folders the tree of a folder without Git does not walk into. Code lists them on demand, marked ignored.
pub(super) const UNWALKED: [&str; 3] = ["node_modules", ".venv", "__pycache__"];
fn folder_tree(root: &Path) -> Result<Vec<String>> {
    folder_tree_with(root, &mut Vec::new())
}
/// The tree of a folder without Git; `skipped` receives each folder not walked into.
pub(super) fn folder_tree_with(root: &Path, skipped: &mut Vec<String>) -> Result<Vec<String>> {
    let mut pending = vec![root.to_path_buf()];
    let mut tree = Vec::new();
    while let Some(path) = pending.pop() {
        let mut entries = fs::read_dir(path)?.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name();
            let name = name.to_string_lossy();
            if RESERVED.contains(&name.as_ref()) {
                continue;
            }
            let meta = e.file_type()?;
            if meta.is_dir() && !UNWALKED.contains(&name.as_ref()) {
                pending.push(e.path());
            } else if meta.is_dir() {
                skipped.push(
                    e.path()
                        .strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                );
            } else {
                tree.push(
                    e.path()
                        .strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                );
            }
            if tree.len() > MAX_TREE {
                tree.sort();
                return Ok(tree);
            }
        }
    }
    tree.sort();
    Ok(tree)
}
pub fn parse_diff(text: &str, staged: bool) -> BTreeMap<String, Value> {
    let mut files = BTreeMap::<String, Value>::new();
    let mut current = None::<String>;
    let mut previous = None::<String>;
    let mut hunk = None::<usize>;
    let mut old = 0u64;
    let mut new = 0u64;
    for line in text.split('\n') {
        if line.starts_with("diff --git ") {
            current = None;
            previous = None;
            hunk = None;
        } else if let Some(name) = line.strip_prefix("+++ b/") {
            current = Some(name.split('\t').next().unwrap_or(name).to_owned());
        } else if let Some(name) = line.strip_prefix("--- a/") {
            previous = Some(name.split('\t').next().unwrap_or(name).to_owned());
        } else if line.starts_with("@@ ") {
            let parts = line.split_whitespace().collect::<Vec<_>>();
            if parts.len() < 4 {
                continue;
            }
            let Some(a) = parts[1]
                .strip_prefix('-')
                .and_then(|s| s.split(',').next()?.parse::<u64>().ok())
            else {
                continue;
            };
            let Some(b) = parts[2]
                .strip_prefix('+')
                .and_then(|s| s.split(',').next()?.parse::<u64>().ok())
            else {
                continue;
            };
            let Some(key) = current.clone().or_else(|| previous.clone()) else {
                continue;
            };
            let record = files
                .entry(key.clone())
                .or_insert_with(|| json!({"hunks":[],"add":0,"del":0}));
            let hunks = record["hunks"].as_array_mut().unwrap();
            hunks.push(json!({"header":line,"lines":[],"staged":staged}));
            hunk = Some(hunks.len() - 1);
            current = Some(key);
            old = a;
            new = b;
        } else if let (Some(key), Some(index)) = (&current, hunk) {
            if line.is_empty() || ![" ", "+", "-"].contains(&&line[..1]) {
                continue;
            }
            let kind = match line.as_bytes()[0] {
                b'+' => "add",
                b'-' => "del",
                _ => "ctx",
            };
            let record = files.get_mut(key).unwrap();
            record["hunks"][index]["lines"]
                .as_array_mut()
                .unwrap()
                .push(
                    json!({"kind":kind,"old":if kind=="add"{None}else{Some(old)},
                "new":if kind=="del"{None}else{Some(new)},"text":&line[1..]}),
                );
            if kind != "add" {
                old += 1;
            }
            if kind != "del" {
                new += 1;
            }
            if kind != "ctx" {
                record[kind] = json!(record[kind].as_u64().unwrap_or(0) + 1);
            }
        }
    }
    files
}
/// `(files, insertions, deletions)` from one `--shortstat` line; zeros when absent.
fn shortstat(tail: &str) -> (u64, u64, u64) {
    let mut files = 0;
    let mut add = 0;
    let mut del = 0;
    for field in tail.trim().split(',') {
        let n = field
            .split_whitespace()
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        if field.contains("file") {
            files = n;
        } else if field.contains("insertion") {
            add = n;
        } else if field.contains("deletion") {
            del = n;
        }
    }
    (files, add, del)
}
/// The per-repository lock every Git-changing owner action of a project takes:
/// Git actions here, integration and merge finish/abort. Changes of one index and
/// checkout set never interleave.
pub(crate) fn repo_lock(root: &Path) -> String {
    // Linked checkouts have separate indexes but still share branches and
    // worktree metadata with the main checkout.
    let key = cortex_core::ProjectKey::new(root, cortex_core::StoreChannel::Release).ok();
    let root = key.as_ref().map_or(root, cortex_core::ProjectKey::root);
    format!(
        "git-{}.lock",
        &revision(root.as_os_str().as_encoded_bytes())[..16]
    )
}
