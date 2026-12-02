//! Publish owner-supplied UTF-8 chunks as one regular checkout file.
use super::{attachment_files, native::*, settings};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    fs::{self, File},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::MetadataExt,
    },
    path::Path,
    time::{Duration, SystemTime},
};

const DIRECTORY: &str = "cortex-pasted-text";
const CHUNK_BYTES: usize = 1024 * 1024;
const MAX_CHUNKS: usize = 64;

fn invalid() -> Refused {
    refuse(
        "invalid_paste_chunks",
        "Use one to 64 saved UTF-8 chunks of at most 1 MiB each.",
    )
}

fn conflict() -> Refused {
    refuse(
        "paste_file_conflict",
        "The pasted-text path is already occupied. Move the conflicting entry and retry.",
    )
}

/// Store one bounded chunk under the dispatcher-authenticated upload scope.
pub(super) fn stage(state: &Path, content: &str) -> Result<Value> {
    if content.len() > CHUNK_BYTES.div_ceil(3) * 4 {
        return Err(invalid());
    }
    let bytes = STANDARD.decode(content).map_err(|_| invalid())?;
    if !(1..=CHUNK_BYTES).contains(&bytes.len()) {
        return Err(invalid());
    }
    let sha = format!("{:x}", Sha256::digest(&bytes));
    let directory = crate::local::private_tree(&attachment_files::directory(state))?;
    let mut count = 0;
    let mut stored = false;
    for entry in fs::read_dir(directory)?.take(MAX_CHUNKS + 1) {
        let entry = entry?;
        count += 1;
        stored |= entry.file_name() == sha.as_str();
    }
    if count > MAX_CHUNKS || (!stored && count == MAX_CHUNKS) {
        return Err(invalid());
    }
    let sha = attachment_files::put(state, &bytes)?;
    File::open(state)?.set_modified(SystemTime::now())?;
    Ok(json!({"sha256":sha,"size":bytes.len()}))
}

pub(super) fn clear(state: &Path) -> Result<()> {
    match fs::remove_dir_all(state) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Discard abandoned uploads. Only recognized scope directories can be removed.
pub(super) fn sweep(staging_root: &Path) {
    let Ok(entries) = fs::read_dir(staging_root) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.take(512).flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.len() != 64
            || !name
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if meta.is_dir()
            && meta
                .modified()
                .ok()
                .and_then(|modified| now.duration_since(modified).ok())
                .is_some_and(|age| age >= Duration::from_secs(3600))
        {
            let _ = clear(&entry.path());
        }
    }
}

fn folder(root: &File) -> Result<File> {
    let name = CString::new(DIRECTORY).expect("fixed directory name");
    // Both calls are relative to the already confined checkout descriptor.
    if unsafe { libc::mkdirat(root.as_raw_fd(), name.as_ptr(), 0o700) } == 0 {
        root.sync_all()?;
    } else if io::Error::last_os_error().kind() != io::ErrorKind::AlreadyExists {
        return Err(io::Error::last_os_error().into());
    }
    let directory =
        crate::native_project::openat(root, DIRECTORY, libc::O_RDONLY | libc::O_DIRECTORY)
            .map_err(|_| conflict())?;
    let meta = directory.metadata()?;
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o022 != 0 {
        return Err(conflict());
    }
    Ok(directory)
}

// Keep only a partial scalar between chunks, so binary slices may split Unicode.
fn validate_utf8(tail: &mut Vec<u8>, chunk: &[u8]) -> Result<()> {
    let mut pending = std::mem::take(tail);
    pending.extend_from_slice(chunk);
    if let Err(error) = std::str::from_utf8(&pending) {
        if error.error_len().is_some() {
            return Err(invalid());
        }
        tail.extend_from_slice(&pending[error.valid_up_to()..]);
    }
    Ok(())
}

fn verify_existing(directory: &File, name: &str, size: usize, sha: &str) -> Result<()> {
    let file =
        crate::native_project::openat(directory, name, libc::O_RDONLY).map_err(|_| conflict())?;
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o077 != 0
        || meta.len() != size as u64
    {
        return Err(conflict());
    }
    let mut stream = file.take(size as u64 + 1);
    let mut digest = Sha256::new();
    let mut buffer = [0; 8192];
    loop {
        let length = stream.read(&mut buffer)?;
        if length == 0 {
            break;
        }
        digest.update(&buffer[..length]);
    }
    if format!("{:x}", digest.finalize()) != sha {
        return Err(conflict());
    }
    Ok(())
}

/// Reuse verified, private attachment bodies and stream them into a temporary file
/// in the bound checkout. Publish atomically and never replace an existing entry.
pub(super) fn write(state: &Path, checkout: &Path, chunks: &Value) -> Result<Value> {
    let chunks = chunks
        .as_array()
        .filter(|chunks| (1..=MAX_CHUNKS).contains(&chunks.len()))
        .ok_or_else(invalid)?;
    let chunks: Vec<(&str, usize)> = chunks
        .iter()
        .map(|chunk| {
            let sha = chunk["sha256"]
                .as_str()
                .filter(|sha| {
                    sha.len() == 64
                        && sha
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                })
                .ok_or_else(invalid)?;
            let size = chunk["size"]
                .as_u64()
                .filter(|size| (1..=CHUNK_BYTES as u64).contains(size))
                .ok_or_else(invalid)?;
            Ok((sha, size as usize))
        })
        .collect::<Result<_>>()?;
    for (sha, size) in &chunks {
        let path = attachment_files::directory(state).join(sha);
        if !fs::symlink_metadata(path)
            .is_ok_and(|entry| entry.is_file() && entry.len() == *size as u64)
        {
            return Err(refuse(
                "attachment_unavailable",
                "A pasted-text chunk is missing from this upload.",
            ));
        }
    }
    let root = crate::native_project::open_project_root(checkout).map_err(super::context::core)?;
    let directory = folder(&root)?;
    let temporary =
        CString::new(format!(".paste-{}", settings::unique())).expect("generated file name");
    let fd = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            temporary.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error().into());
    }
    let mut file = unsafe { File::from_raw_fd(fd) };
    let result = (|| -> Result<Value> {
        let mut tail = Vec::new();
        let mut size = 0;
        let mut digest = Sha256::new();
        for (sha, expected) in chunks {
            let bytes = attachment_files::read(state, sha)?;
            if bytes.len() != expected {
                return Err(invalid());
            }
            validate_utf8(&mut tail, &bytes)?;
            file.write_all(&bytes)?;
            size += bytes.len();
            digest.update(bytes);
        }
        if !tail.is_empty() {
            return Err(invalid());
        }
        file.sync_all()?;
        let sha = format!("{:x}", digest.finalize());
        let name = format!("{sha}.txt");
        let target = CString::new(name.as_str()).expect("generated file name");
        // RENAME_NOREPLACE makes both publication and removal of the staging name
        // one operation. An existing name is reusable only after hash verification.
        if unsafe {
            libc::renameat2(
                directory.as_raw_fd(),
                temporary.as_ptr(),
                directory.as_raw_fd(),
                target.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        } != 0
        {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::AlreadyExists {
                return Err(error.into());
            }
            verify_existing(&directory, &name, size, &sha)?;
        }
        directory.sync_all()?;
        Ok(json!({"path":format!("{DIRECTORY}/{name}"),"size":size,"sha256":sha}))
    })();
    unsafe { libc::unlinkat(directory.as_raw_fd(), temporary.as_ptr(), 0) };
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::fs::symlink, path::PathBuf};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("cortex-paste-{}", settings::unique()));
            let root = crate::local::private_directory(&root).unwrap();
            fs::create_dir(root.join("checkout")).unwrap();
            Self(root)
        }

        fn state(&self) -> PathBuf {
            self.0.join("upload")
        }

        fn checkout(&self) -> PathBuf {
            self.0.join("checkout")
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn publishes_large_unicode_paste_and_reuses_identical_file() {
        let fixture = Fixture::new();
        let bytes = "large paste 🦔\r\n".repeat(300_000).into_bytes();
        assert!(bytes.len() > attachment_files::MAX_BYTES);
        let split = CHUNK_BYTES - 1;
        let chunks: Vec<_> = bytes
            .chunks(split)
            .map(|part| stage(&fixture.state(), &STANDARD.encode(part)).unwrap())
            .collect();
        let chunks = json!(chunks);
        let info = write(&fixture.state(), &fixture.checkout(), &chunks).unwrap();
        assert_eq!(info["size"], bytes.len());
        let path = fixture.checkout().join(info["path"].as_str().unwrap());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert_eq!(
            write(&fixture.state(), &fixture.checkout(), &chunks).unwrap(),
            info
        );
        fs::write(&path, b"existing").unwrap();
        assert!(write(&fixture.state(), &fixture.checkout(), &chunks).is_err());
        assert_eq!(fs::read(path).unwrap(), b"existing");
    }

    #[test]
    fn refuses_symlink_destinations_and_chunks_from_another_upload_scope() {
        let fixture = Fixture::new();
        let chunk = stage(&fixture.state(), &STANDARD.encode("private")).unwrap();
        let chunks = json!([chunk]);
        let outside = fixture.0.join("outside");
        fs::create_dir(&outside).unwrap();
        let path = fixture.checkout().join(DIRECTORY);
        symlink(&outside, &path).unwrap();
        assert!(write(&fixture.state(), &fixture.checkout(), &chunks).is_err());
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        fs::remove_file(&path).unwrap();
        let other_scope = fixture.0.join("other-scope");
        assert!(write(&other_scope, &fixture.checkout(), &chunks).is_err());
        assert!(!path.exists());
    }
}
