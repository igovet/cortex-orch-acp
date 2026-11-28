//! Bounded observations of status artifacts produced outside Cortex.
use crate::{native_engine_policy, native_project};
use cortex_core::CoreError;
use cortex_engine::permission::PathClass;
use serde::Deserialize;
use std::{
    fs::{File, Metadata},
    io::{self, Read, Seek, SeekFrom},
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::Path,
};

const BYTES: u64 = 64 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Observation {
    Pending(&'static str),
    Running,
    Success,
    Failure,
    Error(&'static str),
}
use Observation::{Error, Failure, Pending, Running, Success};

pub(super) fn valid_path(path: &str) -> bool {
    (path.ends_with(".json") || path.ends_with(".jsonl"))
        && !path.chars().any(char::is_control)
        && native_project::safe(path).is_ok()
        && !path.split('/').any(|part| part == ".git")
        && !native_engine_policy::project_private(Path::new(path))
        && !native_engine_policy::credential_file(path)
        && !path.split('/').any(native_engine_policy::credential_file)
}

fn entry_error(error: CoreError) -> Observation {
    match error {
        CoreError::Io(e) if e.kind() == io::ErrorKind::NotFound => {
            Pending("external_job_artifact_missing")
        }
        CoreError::Refused("symlink_refused" | "project_mount_alias_refused") => {
            Error("external_job_artifact_unsafe")
        }
        _ => Error("external_job_artifact_unavailable"),
    }
}

fn same_file(a: &Metadata, b: &Metadata) -> bool {
    b.is_file()
        && b.nlink() == 1
        && (
            a.dev(),
            a.ino(),
            a.len(),
            a.mtime(),
            a.mtime_nsec(),
            a.ctime(),
            a.ctime_nsec(),
        ) == (
            b.dev(),
            b.ino(),
            b.len(),
            b.mtime(),
            b.mtime_nsec(),
            b.ctime(),
            b.ctime_nsec(),
        )
}

fn snapshot(root: &Path, path: &str, jsonl: bool) -> Result<(Vec<u8>, bool), Observation> {
    let folder = native_project::open_project_root(root).map_err(entry_error)?;
    let folder_stat = folder.metadata().map_err(|e| entry_error(e.into()))?;
    // Inspect the inode before acquiring a readable descriptor. Never open an
    // entry by name for I/O after testing its type or link count.
    let pinned = native_project::openat(&folder, path, libc::O_PATH).map_err(entry_error)?;
    let before = pinned.metadata().map_err(|e| entry_error(e.into()))?;
    if !before.is_file() || before.nlink() != 1 {
        return Err(Error("external_job_artifact_unsafe"));
    }
    let length = before.len();
    let clipped = length > BYTES;
    if clipped && !jsonl {
        return Err(Error("external_job_artifact_too_large"));
    }
    let start = length.saturating_sub(BYTES + 1);
    let mut file = File::open(format!("/proc/self/fd/{}", pinned.as_raw_fd()))
        .map_err(|e| entry_error(e.into()))?;
    let unchanged = || -> bool {
        let Ok(live) = native_project::open_project_root(root) else {
            return false;
        };
        let Ok(live_stat) = live.metadata() else {
            return false;
        };
        if (live_stat.dev(), live_stat.ino()) != (folder_stat.dev(), folder_stat.ino()) {
            return false;
        }
        native_project::openat(&live, path, libc::O_PATH)
            .and_then(|entry| Ok(entry.metadata()?))
            .is_ok_and(|now| same_file(&before, &now))
    };
    if !file.metadata().is_ok_and(|now| same_file(&before, &now)) || !unchanged() {
        return Err(Pending("external_job_artifact_changed"));
    }
    file.seek(SeekFrom::Start(start))
        .map_err(|e| entry_error(e.into()))?;
    let mut bytes = Vec::new();
    (&file)
        .take(length - start)
        .read_to_end(&mut bytes)
        .map_err(|e| entry_error(e.into()))?;
    if bytes.len() as u64 != length - start
        || !file.metadata().is_ok_and(|now| same_file(&before, &now))
        || !unchanged()
    {
        return Err(Pending("external_job_artifact_changed"));
    }
    Ok((bytes, clipped))
}

#[derive(Deserialize)]
struct Event {
    run_id: String,
    status: Option<serde_json::Value>,
}

fn matched(event: Event, run_id: &str) -> Option<Observation> {
    if event.run_id != run_id {
        return None;
    }
    Some(
        match event.status.as_ref().and_then(serde_json::Value::as_str) {
            Some("running") => Running,
            Some("success") => Success,
            Some("failure") => Failure,
            _ => Error("external_job_artifact_status_invalid"),
        },
    )
}

fn first_token(bytes: &[u8]) -> Option<u8> {
    bytes
        .iter()
        .copied()
        .find(|byte| !matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
}

fn interpret(bytes: &[u8], jsonl: bool, clipped: bool, run_id: &str) -> Observation {
    if !jsonl {
        if first_token(bytes).is_some_and(|byte| byte != b'{') {
            return Error("external_job_artifact_invalid");
        }
        return match serde_json::from_slice::<Event>(bytes) {
            Ok(event) => {
                matched(event, run_id).unwrap_or(Pending("external_job_artifact_run_not_observed"))
            }
            Err(error) if error.is_eof() => Pending("external_job_artifact_partial"),
            Err(_) => Error("external_job_artifact_invalid"),
        };
    }
    // An unfinished newest record could belong to this run. Do not reuse an
    // earlier terminal record while that outcome is ambiguous.
    if !bytes.ends_with(b"\n") {
        return Pending("external_job_artifact_partial");
    }
    let bytes = if clipped {
        // The additional byte lets us establish whether the retained tail
        // begins on a record boundary. Otherwise discard the cut record.
        let Some(index) = bytes.iter().position(|byte| *byte == b'\n') else {
            return Pending("external_job_artifact_tail_incomplete");
        };
        &bytes[index + 1..]
    } else {
        bytes
    };
    for line in bytes.rsplit(|byte| *byte == b'\n') {
        match first_token(line) {
            None => continue,
            Some(b'{') => {}
            Some(_) => return Error("external_job_artifact_invalid"),
        }
        match serde_json::from_slice::<Event>(line) {
            Ok(event) => {
                if let Some(outcome) = matched(event, run_id) {
                    return outcome;
                }
            }
            Err(_) => return Error("external_job_artifact_invalid"),
        }
    }
    Pending(if clipped {
        "external_job_artifact_tail_incomplete"
    } else {
        "external_job_artifact_run_not_observed"
    })
}

pub(super) fn observe(root: &Path, path: &str, run_id: &str) -> Observation {
    if !valid_path(path)
        || native_engine_policy::path_class(root, &root.join(path)) != PathClass::Ordinary
    {
        return Error("external_job_artifact_unsafe");
    }
    let jsonl = path.ends_with(".jsonl");
    match snapshot(root, path, jsonl) {
        Ok((bytes, clipped)) => interpret(&bytes, jsonl, clipped, run_id),
        Err(outcome) => outcome,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink, path::PathBuf};

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "external-job-observation-{}",
                crate::native_effects::identity().unwrap()
            ));
            fs::create_dir(&root).unwrap();
            Self(root.canonicalize().unwrap())
        }
        fn write(&self, name: &str, data: impl AsRef<[u8]>) {
            fs::write(self.0.join(name), data).unwrap();
        }
        fn observe(&self, path: &str) -> Observation {
            observe(&self.0, path, "run-1")
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn object_requires_exact_identity_status_and_complete_bounded_json() {
        let fixture = Fixture::new();
        let path = "status.json";
        assert_eq!(
            fixture.observe(path),
            Pending("external_job_artifact_missing")
        );
        for (body, expected) in [
            (r#"{"run_id":"run-1","status":"running"}"#, Running),
            (
                r#"{"run_id":"run-1","status":"success","message":"ignored"}"#,
                Success,
            ),
            (r#"{"run_id":"run-1","status":"failure"}"#, Failure),
            (
                r#"{"run_id":"run-10","status":"success"}"#,
                Pending("external_job_artifact_run_not_observed"),
            ),
            (
                r#"{"run_id":"run-1","status":"Success"}"#,
                Error("external_job_artifact_status_invalid"),
            ),
            (
                r#"{"run_id":"run-1","status":"success"#,
                Pending("external_job_artifact_partial"),
            ),
            (
                r#"{"run_id":"run-1","status":"failure","status":"success"}"#,
                Error("external_job_artifact_invalid"),
            ),
            (
                r#"["run-1","success"]"#,
                Error("external_job_artifact_invalid"),
            ),
        ] {
            fixture.write(path, body);
            assert_eq!(fixture.observe(path), expected);
        }
        fixture.write(path, vec![b' '; BYTES as usize + 1]);
        assert_eq!(
            fixture.observe(path),
            Error("external_job_artifact_too_large")
        );
    }

    #[test]
    fn jsonl_observes_latest_matching_complete_event_inside_tail() {
        let fixture = Fixture::new();
        let path = "events.jsonl";
        let known = "{\"run_id\":\"run-1\",\"status\":\"success\"}\n";
        let unrelated = "{\"run_id\":\"run-2\",\"status\":\"failure\"}\r\n";
        let newest = "{\"run_id\":\"run-1\",\"status\":\"failure\"}\n";
        fixture.write(path, format!("{known}{newest}{unrelated}"));
        assert_eq!(fixture.observe(path), Failure);
        fixture.write(path, format!("{known}{}", newest.trim_end()));
        assert_eq!(
            fixture.observe(path),
            Pending("external_job_artifact_partial")
        );
        fixture.write(path, format!("{known}{{bad}}\n"));
        assert_eq!(
            fixture.observe(path),
            Error("external_job_artifact_invalid")
        );
        let old_tail = unrelated.repeat(BYTES as usize / unrelated.len() + 3);
        fixture.write(path, format!("{known}{old_tail}"));
        assert_eq!(
            fixture.observe(path),
            Pending("external_job_artifact_tail_incomplete")
        );
        fixture.write(path, format!("{old_tail}{known}{unrelated}"));
        assert_eq!(fixture.observe(path), Success);
    }

    #[test]
    fn observer_refuses_protected_link_and_nonregular_entries() {
        let fixture = Fixture::new();
        let outside = Fixture::new();
        let private = Error("external_job_artifact_unsafe");
        let good = r#"{"run_id":"run-1","status":"success"}"#;
        outside.write("status.json", good);
        symlink(
            outside.0.join("status.json"),
            fixture.0.join("symlink.json"),
        )
        .unwrap();
        symlink(&outside.0, fixture.0.join("parent")).unwrap();
        fs::hard_link(outside.0.join("status.json"), fixture.0.join("hard.json")).unwrap();
        fs::create_dir(fixture.0.join("directory.json")).unwrap();
        fixture.write(".env.json", good);
        fixture.write("credentials.json", good);
        for path in [
            "symlink.json",
            "parent/status.json",
            "hard.json",
            "directory.json",
            ".env.json",
            "credentials.json",
            ".cortex/status.json",
            "../status.json",
            "/tmp/status.json",
        ] {
            assert_eq!(fixture.observe(path), private, "{path}");
        }
    }
}
