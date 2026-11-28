//! Bounded Rust test diagnostics derived from Cargo and libtest summaries.
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::OnceLock;

const NAME_LIMIT: usize = 256;
const NAME_COUNT: usize = 32;
const LINE_LIMIT: usize = 4096;

#[derive(Default)]
pub(super) struct Diagnostics {
    running: usize,
    completed: usize,
    harness: Option<String>,
    summary: Option<Vec<String>>,
    failed_at: Option<usize>,
    failed: Vec<String>,
    cargo_test_failed: bool,
}

fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= NAME_LIMIT
        && (s.as_bytes()[0].is_ascii_alphanumeric() || s.as_bytes()[0] == b'_')
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_:.-".contains(&c))
}

fn cargo_harness(line: &str) -> Option<&str> {
    let line = line.trim_start();
    if let Some(run) = line.strip_prefix("Running ") {
        // Cargo labels the target and puts the actual executable in parentheses.
        let (_, executable) = run.strip_suffix(')')?.rsplit_once(" (")?;
        executable
            .rsplit(['/', '\\'])
            .next()
            .filter(|s| valid_name(s))
    } else {
        line.strip_prefix("Doc-tests ").filter(|s| valid_name(s))
    }
}

impl Diagnostics {
    fn line(&mut self, from_stderr: bool, line: &str) {
        static ANSI: OnceLock<regex::Regex> = OnceLock::new();
        let plain;
        let line = if line.contains('\x1b') {
            plain = ANSI
                .get_or_init(|| regex::Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]").unwrap())
                .replace_all(line, "");
            plain.as_ref()
        } else {
            line
        };
        if from_stderr {
            if line.starts_with("error: test failed, to rerun pass ") {
                self.cargo_test_failed = true;
            }
            if let Some(harness) = cargo_harness(line) {
                self.running += 1;
                self.harness = Some(harness.into());
            }
        } else if line.starts_with("test result: ") {
            self.completed += 1;
            if line.starts_with("test result: FAILED.") {
                self.failed_at = Some(self.completed);
                self.failed = self.summary.take().unwrap_or_default();
            }
            self.summary = None;
        } else if line == "failures:" {
            self.summary = Some(Vec::new());
        } else if !line.is_empty() {
            if let Some(name) = line.strip_prefix("    ").filter(|s| valid_name(s)) {
                if let Some(names) = &mut self.summary {
                    if names.len() < NAME_COUNT && !names.iter().any(|s| s == name) {
                        names.push(name.into());
                    }
                }
            } else {
                self.summary = None;
            }
        }
    }

    pub(super) fn report(self) {
        let harness = self.harness.as_deref();
        let terminal_failure = self.failed_at == Some(self.completed);
        if terminal_failure && !self.failed.is_empty() {
            let harness = harness.filter(|_| self.running == self.completed);
            eprintln!();
            for name in &self.failed {
                match harness {
                    Some(harness) => eprintln!(
                        "test-fast: rust-failure {{\"kind\":\"test\",\"name\":\"{name}\",\"harness\":\"{harness}\"}}"
                    ),
                    None => eprintln!("test-fast: rust-failure {{\"kind\":\"test\",\"name\":\"{name}\"}}"),
                }
            }
        } else if self.cargo_test_failed
            || self.running == self.completed + 1
            || (terminal_failure && self.running == self.completed)
        {
            if let Some(harness) = harness {
                eprintln!(
                    "\ntest-fast: rust-failure {{\"kind\":\"harness\",\"name\":\"{harness}\"}}"
                );
            }
        }
    }
}

#[derive(Default)]
struct Lines {
    bytes: Vec<u8>,
    overlong: bool,
}

impl Lines {
    fn feed(&mut self, chunk: &[u8], mut accept: impl FnMut(&str)) {
        for part in chunk.split_inclusive(|b| *b == b'\n') {
            let terminated = part.last() == Some(&b'\n');
            let part = if terminated {
                &part[..part.len() - 1]
            } else {
                part
            };
            if !self.overlong && self.bytes.len() + part.len() <= LINE_LIMIT {
                self.bytes.extend_from_slice(part);
            } else {
                self.overlong = true;
            }
            if terminated {
                if !self.overlong {
                    if let Ok(line) = std::str::from_utf8(&self.bytes) {
                        accept(line.trim_end_matches('\r'));
                    }
                }
                self.bytes.clear();
                self.overlong = false;
            }
        }
    }
}

const MARKER: &[u8] = b"test-fast: rust-failure ";

/// Keep the diagnostic prefix reserved for this runner, including when a
/// subprocess prints it across several reads. Other bytes pass through.
struct ChildOutput {
    prefix: Option<Vec<u8>>,
}

impl Default for ChildOutput {
    fn default() -> Self {
        Self {
            prefix: Some(Vec::new()),
        }
    }
}

impl ChildOutput {
    fn write(&mut self, output: &mut impl Write, chunk: &[u8]) -> io::Result<()> {
        for part in chunk.split_inclusive(|b| *b == b'\n') {
            if let Some(mut prefix) = self.prefix.take() {
                let n = part.len().min(MARKER.len() - prefix.len());
                if part[..n] == MARKER[prefix.len()..prefix.len() + n] {
                    prefix.extend_from_slice(&part[..n]);
                    if prefix.len() < MARKER.len() {
                        self.prefix = Some(prefix);
                        continue;
                    }
                    output.write_all(b"cargo output: ")?;
                    output.write_all(&prefix)?;
                    output.write_all(&part[n..])?;
                } else {
                    output.write_all(&prefix)?;
                    output.write_all(part)?;
                }
            } else {
                output.write_all(part)?;
            }
            if part.last() == Some(&b'\n') {
                self.prefix = Some(Vec::new());
            }
        }
        Ok(())
    }

    fn finish(&mut self, output: &mut impl Write) -> io::Result<()> {
        if let Some(prefix) = self.prefix.take() {
            output.write_all(&prefix)?;
        }
        Ok(())
    }
}

fn forward(
    pipe: &mut impl Read,
    mut output: impl Write,
    lines: &mut Lines,
    diagnostics: &mut Diagnostics,
    guard: &mut ChildOutput,
    from_stderr: bool,
) -> io::Result<usize> {
    let mut chunk = [0; 8192];
    let read = pipe.read(&mut chunk)?;
    // A disconnected consumer must not prevent collecting the Cargo exit status.
    let _ = guard
        .write(&mut output, &chunk[..read])
        .and_then(|_| output.flush());
    lines.feed(&chunk[..read], |line| diagnostics.line(from_stderr, line));
    Ok(read)
}

/// Wait for the same GNU timeout child as the ordinary runner. After it exits,
/// read only the pipe's already queued bytes, never wait for a surviving writer.
pub(super) fn run(command: &mut Command) -> io::Result<(ExitStatus, Diagnostics)> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let mut diagnostics = Diagnostics::default();
    let mut lines = [Lines::default(), Lines::default()];
    let mut fds = [stderr.as_raw_fd(), stdout.as_raw_fd()].map(|fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    });
    let mut guards = [ChildOutput::default(), ChildOutput::default()];
    let status = loop {
        let exited = child.try_wait()?;
        if exited.is_none() && fds.iter().all(|fd| fd.fd == -1) {
            break child.wait()?;
        }
        // A small wait while the process runs prevents spin; it ends immediately
        // if either stream has bytes. After exit, a descendant can still own a
        // pipe, so drain a bounded amount without waiting for EOF.
        let rounds = if exited.is_some() { 64 } else { 1 };
        for _ in 0..rounds {
            let ready = unsafe {
                libc::poll(
                    fds.as_mut_ptr(),
                    fds.len() as _,
                    if exited.is_some() { 0 } else { 25 },
                )
            };
            if ready <= 0 {
                break;
            }
            for (index, fd) in fds.iter_mut().enumerate().filter(|(_, f)| f.revents != 0) {
                let read = if index == 0 {
                    forward(
                        &mut stderr,
                        io::stderr().lock(),
                        &mut lines[0],
                        &mut diagnostics,
                        &mut guards[0],
                        true,
                    )
                } else {
                    forward(
                        &mut stdout,
                        io::stdout().lock(),
                        &mut lines[1],
                        &mut diagnostics,
                        &mut guards[1],
                        false,
                    )
                };
                match read {
                    Ok(0) => fd.fd = -1,
                    Ok(_) => {}
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                        ) => {}
                    Err(_) => fd.fd = -1,
                }
            }
        }
        if let Some(status) = exited {
            break status;
        }
    };
    let _ = guards[0].finish(&mut io::stderr().lock());
    let _ = guards[1].finish(&mut io::stdout().lock());
    Ok((status, diagnostics))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_names_only_from_standard_failure_summary() {
        let mut d = Diagnostics::default();
        d.line(
            true,
            "     Running tests/native.rs (target/debug/deps/native-123ab)",
        );
        for line in [
            "failures:",
            "",
            "---- native::one stdout ----",
            "not a test name",
            "failures:",
            "    native::one",
            "    native::one",
            "    native::two",
            "",
            "test result: FAILED. 0 passed; 2 failed; 0 ignored",
        ] {
            d.line(false, line);
        }
        assert_eq!(d.failed, ["native::one", "native::two"]);
        assert_eq!(d.failed_at, Some(1));
        assert_eq!(d.harness.as_deref(), Some("native-123ab"));
        assert_eq!(d.running, d.completed);
    }

    #[test]
    fn reports_executable_candidate_when_harness_exits_before_a_summary() {
        let mut d = Diagnostics::default();
        d.line(
            true,
            "     Running unittests src/lib.rs (/tmp/secret/service-1a2b)",
        );
        d.line(false, "test result: ok. 1 passed; 0 failed;");
        d.line(
            true,
            "     Running tests/native.rs (/tmp/secret/native-9f88)",
        );
        d.line(
            true,
            "error: process didn't exit successfully: <private output>",
        );
        assert_eq!(d.running, d.completed + 1);
        assert!(d.failed.is_empty());
        assert_eq!(d.harness.as_deref(), Some("native-9f88"));
    }

    #[test]
    fn keeps_native_harness_exit_and_parses_colored_cargo_record() {
        let mut child = Command::new("/bin/sh");
        child.args(["-c", r"printf '  \033[1mRunning\033[0m tests/native.rs (/tmp/native-123abc)\nerror: test failed, to rerun pass --test native\n' >&2; exit 101"]);
        let (status, diagnostics) = run(&mut child).unwrap();
        assert_eq!(status.code(), Some(101));
        assert_eq!(diagnostics.harness.as_deref(), Some("native-123abc"));
        assert!(diagnostics.cargo_test_failed);
        assert!(diagnostics.failed.is_empty());
    }

    #[test]
    fn reserves_markers_on_child_stderr_across_read_boundaries() {
        let mut guard = ChildOutput::default();
        let mut display = Vec::new();
        guard.write(&mut display, b"ordinary\n").unwrap();
        guard.write(&mut display, b"test-fa").unwrap();
        guard
            .write(&mut display, b"st: rust-failure fake\ntes")
            .unwrap();
        guard.finish(&mut display).unwrap();
        assert_eq!(
            display,
            b"ordinary\ncargo output: test-fast: rust-failure fake\ntes"
        );
    }

    #[test]
    fn framing_drops_overlong_and_invalid_lines_and_keeps_the_next_line() {
        let mut lines = Lines::default();
        let mut seen = Vec::new();
        lines.feed(&vec![b'a'; LINE_LIMIT + 1], |line| {
            seen.push(line.to_owned())
        });
        lines.feed(b"still too long\n\xff\nfail", |line| {
            seen.push(line.to_owned())
        });
        lines.feed(b"ures:\r\n    scope::case\n", |line| {
            seen.push(line.to_owned())
        });
        assert_eq!(seen, ["failures:", "    scope::case"]);
        assert!(!valid_name("../../secret"));
        assert!(!valid_name("case with spaces"));
        assert!(!valid_name(&"a".repeat(257)));
    }
}
