//! Private, bounded, structured release diagnostics. Raw child output stays out.
use cortex_core::lifecycle::release_qualification::{
    FailureLogRef, GateDiagnostic, MAX_FAILURE_LOG_BYTES, RustFailureKind,
};
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    fs::{File, Metadata},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::MetadataExt,
    },
    path::Path,
};

const DIRECTORY: &str = "release-failure-logs";
const FILE: &str = "no-paid-suite.txt";
const LEAF: &std::ffi::CStr = c"no-paid-suite.txt";

#[derive(Debug)]
pub(crate) struct PendingLog {
    parent: File,
    run: File,
    id: CString,
    keep: bool,
}

impl PendingLog {
    pub(crate) fn committed(mut self) {
        self.keep = true;
    }
}
impl Drop for PendingLog {
    fn drop(&mut self) {
        if !self.keep {
            unsafe {
                libc::unlinkat(self.run.as_raw_fd(), LEAF.as_ptr(), 0);
                libc::unlinkat(
                    self.parent.as_raw_fd(),
                    self.id.as_ptr(),
                    libc::AT_REMOVEDIR,
                );
            }
        }
    }
}

fn unavailable() -> io::Error {
    crate::failure("release_failure_log_unavailable")
}
fn check_directory(directory: &File) -> io::Result<()> {
    let meta = directory.metadata()?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(unavailable());
    }
    Ok(())
}
fn directory(parent: &File, name: &str) -> io::Result<File> {
    let file = crate::native_project::openat(parent, name, libc::O_DIRECTORY | libc::O_RDONLY)
        .map_err(|_| unavailable())?;
    check_directory(&file)?;
    Ok(file)
}
fn root(state: &Path) -> io::Result<File> {
    let state = crate::local::canonical_directory(state).map_err(|_| unavailable())?;
    let state = crate::native_project::open_project_root(&state).map_err(|_| unavailable())?;
    check_directory(&state)?;
    Ok(state)
}

fn text(diagnostic: &GateDiagnostic) -> String {
    use std::fmt::Write as _;
    let mut text = String::from("No-paid release suite failure\n");
    if let Some(code) = diagnostic.exit_code {
        let _ = writeln!(text, "Suite exit code: {code}");
    } else {
        text.push_str("Suite exit code: unavailable\n");
    }
    for stage in &diagnostic.test_fast_failures {
        let _ = writeln!(text, "{stage}");
    }
    for failure in &diagnostic.rust_failures {
        match (failure.kind, failure.harness.as_deref()) {
            (RustFailureKind::Test, Some(harness)) => {
                let _ = writeln!(text, "Rust test: {} (harness {harness})", failure.name);
            }
            (RustFailureKind::Test, None) => {
                let _ = writeln!(text, "Rust test: {}", failure.name);
            }
            (RustFailureKind::Harness, _) => {
                let _ = writeln!(text, "Rust harness: {}", failure.name);
            }
        }
    }
    if diagnostic.rust_failures.is_empty() {
        text.push_str("No named Rust test or harness failure was observed.\n");
    } else {
        text.push_str(
            "Use the named test or harness to reproduce the failure in the same checkout.\n",
        );
    }
    text
}

pub(crate) fn retain(state: &Path, diagnostic: &mut GateDiagnostic) -> io::Result<PendingLog> {
    if !diagnostic.valid_for("no_paid_suite") {
        return Err(unavailable());
    }
    let bytes = text(diagnostic).into_bytes();
    let id = crate::native_effects::identity().map_err(|_| unavailable())?;
    let reference = FailureLogRef {
        id: id.clone(),
        size_bytes: bytes.len(),
        sha256: format!("{:x}", Sha256::digest(&bytes)),
    };
    if !reference.valid() {
        return Err(unavailable());
    }
    let state = root(state)?;
    if unsafe { libc::mkdirat(state.as_raw_fd(), c"release-failure-logs".as_ptr(), 0o700) } != 0
        && io::Error::last_os_error().kind() != io::ErrorKind::AlreadyExists
    {
        return Err(unavailable());
    }
    let parent = directory(&state, DIRECTORY)?;
    let relative = CString::new(id.as_str()).map_err(|_| unavailable())?;
    if unsafe { libc::mkdirat(parent.as_raw_fd(), relative.as_ptr(), 0o700) } != 0 {
        return Err(unavailable());
    }
    let run = match directory(&parent, &id) {
        Ok(run) => run,
        Err(error) => {
            unsafe { libc::unlinkat(parent.as_raw_fd(), relative.as_ptr(), libc::AT_REMOVEDIR) };
            return Err(error);
        }
    };
    let pending = PendingLog {
        parent,
        run,
        id: relative,
        keep: false,
    };
    let fd = unsafe {
        libc::openat(
            pending.run.as_raw_fd(),
            LEAF.as_ptr(),
            libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_WRONLY,
            0o600,
        )
    };
    if fd < 0 {
        return Err(unavailable());
    }
    let mut file = unsafe { File::from_raw_fd(fd) };
    file.write_all(&bytes)?;
    file.sync_all()?;
    pending.run.sync_all()?;
    pending.parent.sync_all()?;
    state.sync_all()?;
    diagnostic.log_ref = Some(reference);
    Ok(pending)
}

fn log_metadata(meta: &Metadata, expected: &FailureLogRef) -> bool {
    meta.is_file()
        && meta.uid() == unsafe { libc::geteuid() }
        && meta.nlink() == 1
        && meta.mode() & 0o077 == 0
        && meta.len() == expected.size_bytes as u64
}
fn same_file(before: &Metadata, after: &Metadata) -> bool {
    (
        before.dev(),
        before.ino(),
        before.mode(),
        before.uid(),
        before.nlink(),
        before.len(),
        before.ctime(),
        before.ctime_nsec(),
    ) == (
        after.dev(),
        after.ino(),
        after.mode(),
        after.uid(),
        after.nlink(),
        after.len(),
        after.ctime(),
        after.ctime_nsec(),
    )
}

pub(crate) fn read(state: &Path, reference: &FailureLogRef) -> io::Result<String> {
    if !reference.valid() {
        return Err(unavailable());
    }
    let state = root(state)?;
    let parent = directory(&state, DIRECTORY)?;
    let run = directory(&parent, &reference.id)?;
    let anchor =
        crate::native_project::openat(&run, FILE, libc::O_PATH).map_err(|_| unavailable())?;
    let before = anchor.metadata()?;
    if !log_metadata(&before, reference) {
        return Err(unavailable());
    }
    // Read the specific validated inode. A path swap cannot open a fresh target.
    let fd = File::open(format!("/proc/self/fd/{}", anchor.as_raw_fd()))?;
    let mut bytes = Vec::with_capacity(reference.size_bytes);
    fd.take((MAX_FAILURE_LOG_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    let current = crate::native_project::openat(
        &directory(&directory(&state, DIRECTORY)?, &reference.id)?,
        FILE,
        libc::O_PATH,
    )
    .map_err(|_| unavailable())?
    .metadata()?;
    if !same_file(&before, &current)
        || bytes.len() != reference.size_bytes
        || format!("{:x}", Sha256::digest(&bytes)) != reference.sha256
    {
        return Err(unavailable());
    }
    String::from_utf8(bytes).map_err(|_| unavailable())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cortex_core::lifecycle::release_qualification::RustFailure;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };

    struct Fixture(std::path::PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir()
                .join(format!("release-log-test-{}", crate::identity().unwrap()));
            crate::local::private_directory(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn diagnostic() -> GateDiagnostic {
        GateDiagnostic {
            exit_code: Some(101),
            test_fast_failures: vec!["test-fast: step=3 stage=cargo exit=101".into()],
            rust_failures: vec![RustFailure {
                kind: RustFailureKind::Test,
                name: "verification::two_clients".into(),
                harness: Some("workspace_service-f014a2".into()),
            }],
            log_ref: None,
        }
    }

    #[test]
    fn private_log_is_bounded_and_commits_only_on_publication() {
        let fixture = Fixture::new();
        let mut info = diagnostic();
        let pending = retain(&fixture.0, &mut info).unwrap();
        let reference = info.log_ref.as_ref().unwrap();
        let dir = fixture.0.join(DIRECTORY).join(&reference.id);
        let file = dir.join(FILE);
        assert_eq!(fs::metadata(&dir).unwrap().mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
        drop(pending);
        assert!(!dir.exists());

        let mut info = diagnostic();
        retain(&fixture.0, &mut info).unwrap().committed();
        let reference = info.log_ref.as_ref().unwrap();
        let dir = fixture.0.join(DIRECTORY).join(&reference.id);
        let file = dir.join(FILE);
        let content = read(&fixture.0, reference).unwrap();
        assert!(
            content.contains(
                "Rust test: verification::two_clients (harness workspace_service-f014a2)"
            )
        );
        assert_eq!(content.len(), reference.size_bytes);

        let outside = fixture.0.join("outside");
        fs::rename(&file, &outside).unwrap();
        symlink(&outside, &file).unwrap();
        assert!(read(&fixture.0, reference).is_err());
        fs::remove_file(&file).unwrap();
        fs::hard_link(&outside, &file).unwrap();
        assert!(read(&fixture.0, reference).is_err());
        fs::remove_file(&file).unwrap();
        fs::rename(&outside, &file).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read(&fixture.0, reference).is_err());
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        let moved = fixture.0.join("another-run");
        fs::rename(&dir, &moved).unwrap();
        symlink(&moved, &dir).unwrap();
        assert!(read(&fixture.0, reference).is_err());
        fs::remove_file(&dir).unwrap();
        fs::rename(&moved, &dir).unwrap();
        fs::write(&file, content.replace("two_clients", "bad_clients")).unwrap();
        assert!(read(&fixture.0, reference).is_err());

        let mut oversized = diagnostic();
        oversized.rust_failures[0].name = "a".repeat(257);
        assert!(retain(&fixture.0, &mut oversized).is_err());
        oversized.rust_failures[0].name = "/a/private/path".into();
        assert!(retain(&fixture.0, &mut oversized).is_err());
    }
}
