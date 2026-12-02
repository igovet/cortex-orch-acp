//! Opt-in, in-flight sharing of offline checks over private immutable input bytes.
//! Ordinary host commands are never eligible: their ambient inputs are unbounded.
use crate::native_effects;
use cortex_core::{CoreError, CoreResult};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::watch;

const PREFIX: &str = "cortex-verify-container";
const IMAGE_ENV: &str = "CORTEX_SHARED_VERIFICATION_IMAGE";
const LIMIT: u64 = 256 * 1024 * 1024;
fn refused() -> CoreError {
    CoreError::Refused("shared_verification_unavailable")
}
fn valid_image(image: &str) -> bool {
    image.strip_prefix("sha256:").is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}
#[derive(Clone)]
pub(super) struct Spec {
    image: String,
    argv: Vec<String>,
}
pub(super) fn selection(argv: &[String]) -> CoreResult<Option<Spec>> {
    if argv.first().map(String::as_str) != Some(PREFIX) {
        return Ok(None);
    }
    let [_, image, separator, command @ ..] = argv else {
        return Err(refused());
    };
    if !valid_image(image)
        || separator != "--"
        || command.first().map(String::as_str) != Some("cargo")
        || crate::native_cargo::selection(command).is_none()
        || command.iter().any(|a| a.contains('\0'))
    {
        return Err(refused());
    }
    // The model's plan cannot authorize a privileged daemon or an image. This
    // is an explicit service-start setting, outside the model's tool contracts.
    if std::env::var(IMAGE_ENV).ok().as_deref() != Some(image) {
        return Err(refused());
    }
    Ok(Some(Spec {
        image: image.clone(),
        argv: command.to_vec(),
    }))
}
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> CoreResult<Self> {
        let path =
            std::env::temp_dir().join(format!("cortex-shared-{}", native_effects::identity()?));
        std::fs::DirBuilder::new().mode(0o700).create(&path)?;
        Ok(Self(path))
    }
}
use std::os::unix::fs::DirBuilderExt;
impl Drop for Scratch {
    fn drop(&mut self) {
        // Snapshot directories are read-only while used by Docker.
        fn writable(path: &Path) {
            if let Ok(entries) = std::fs::read_dir(path) {
                for entry in entries.flatten() {
                    if entry.file_type().is_ok_and(|t| t.is_dir()) {
                        writable(&entry.path());
                    }
                }
            }
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
        }
        writable(&self.0);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn docker(config: &Path) -> CoreResult<tokio::process::Command> {
    let meta = std::fs::metadata("/usr/bin/docker")?;
    if meta.uid() != 0 || meta.mode() & 0o022 != 0 || !meta.is_file() {
        return Err(refused());
    }
    let socket = std::fs::metadata("/var/run/docker.sock")?;
    if socket.uid() != 0 || !socket.file_type().is_socket() {
        return Err(refused());
    }
    let mut command = tokio::process::Command::new("/usr/bin/docker");
    command
        .env_clear()
        .env("HOME", config)
        .env("PATH", "/usr/bin:/bin")
        .args(["--host", "unix:///var/run/docker.sock", "--config"])
        .arg(config);
    Ok(command)
}
async fn image_available(spec: &Spec, config: &Path) -> CoreResult<()> {
    let mut command = docker(config)?;
    command.args(["image", "inspect", "--format", "{{json .}}", &spec.image]);
    let (_, cancel) = watch::channel(false);
    let output =
        native_effects::capture_limited(command, Duration::from_secs(15), cancel, 65536, false)
            .await?;
    if !output.complete || output.truncated || output.code != Some(0) {
        return Err(refused());
    }
    let image: Value = serde_json::from_slice(&output.stdout)?;
    if image["Id"] != spec.image
        || image["Config"]["Volumes"]
            .as_object()
            .is_some_and(|v| !v.is_empty())
    {
        return Err(refused());
    }
    Ok(())
}
pub(super) async fn preflight(spec: &Spec) -> CoreResult<()> {
    let scratch = Scratch::new()?;
    image_available(spec, &scratch.0).await
}

struct Inputs {
    scratch: Scratch,
    snapshot: PathBuf,
    key: String,
    source_digest: String,
}
async fn inputs(root: PathBuf, spec: &Spec) -> CoreResult<Inputs> {
    let (observed, manifest, raw) = native_effects::observe_review_manifest(root.clone()).await?;
    let manifest = manifest.ok_or_else(refused)?;
    let source_digest = observed.project_digest.ok_or_else(refused)?;
    let root2 = root.clone();
    let source2 = source_digest.clone();
    let image = spec.image.clone();
    let argv = spec.argv.clone();
    let prepared = tokio::task::spawn_blocking(move || {
        let scratch = Scratch::new()?;
        let snapshot = scratch.0.join("source");
        std::fs::create_dir(&snapshot)?;
        if snapshot.to_str().is_none_or(|p| p.contains([',', '\n', '\r'])) { return Err(refused()); }
        let protected = crate::native_sandbox::indexed_project_secrets(&root2)?;
        let mut bytes = 0u64;
        let mut files = BTreeMap::new();
        for path in manifest.keys() {
            let relative = Path::new(path);
            if relative.components().any(|c| !matches!(c, Component::Normal(_)))
                || relative.components().any(|c| matches!(c, Component::Normal(s) if s == ".git" || s == ".cortex" || s == ".cortex-dev"))
                || protected.iter().any(|p| root2.join(relative).starts_with(p))
            { return Err(refused()); }
            let source = root2.join(relative);
            // Every component must be a real directory/file. Submodules and
            // symlinks have no raw regular-file witness and are refused.
            let mut cursor = root2.clone();
            for component in relative.components() {
                cursor.push(component);
                if std::fs::symlink_metadata(&cursor)?.file_type().is_symlink() { return Err(refused()); }
            }
            let destination = snapshot.join(relative);
            let metadata = std::fs::symlink_metadata(&source)?;
            if path.ends_with('/') && metadata.is_dir() {
                std::fs::create_dir_all(&destination)?;
                continue;
            }
            let expected = raw.get(path).ok_or_else(refused)?;
            if !metadata.is_file() || metadata.len() > LIMIT || bytes.saturating_add(metadata.len()) > LIMIT { return Err(refused()); }
            let mut input = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&source)?;
            let mut content = Vec::new();
            (&mut input).take(LIMIT + 1).read_to_end(&mut content)?;
            let actual = format!("{:x}", Sha256::digest(&content));
            let mut identity = Sha256::new();
            identity.update([1u8]);
            identity.update(metadata.mode().to_be_bytes());
            identity.update(&content);
            if manifest.get(path) != Some(&format!("{:x}", identity.finalize())) { return Err(refused()); }
            let after = input.metadata()?;
            if &actual != expected || after.mode() != metadata.mode() || after.ino() != metadata.ino() || after.dev() != metadata.dev() { return Err(refused()); }
            bytes += content.len() as u64;
            if let Some(parent) = destination.parent() { std::fs::create_dir_all(parent)?; }
            std::fs::write(&destination, content)?;
            let mode = if metadata.mode() & 0o111 != 0 { 0o555 } else { 0o444 };
            std::fs::set_permissions(&destination, std::fs::Permissions::from_mode(mode))?;
            files.insert(path.clone(), (actual, mode));
        }
        fn seal(path: &Path) -> std::io::Result<()> {
            for entry in std::fs::read_dir(path)? { let entry = entry?; if entry.file_type()?.is_dir() { seal(&entry.path())?; } }
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o555))
        }
        seal(&snapshot)?;
        let key = format!("{:x}", Sha256::digest(serde_json::to_vec(&json!({"version":1,"image":image,"argv":argv,"source":source2,"files":files,"directories":manifest.keys().filter(|p| p.ends_with('/')).collect::<Vec<_>>(),"profile":"offline-private-v1"}))?));
        Ok::<_, CoreError>(Inputs { scratch, snapshot, key, source_digest:source2 })
    }).await.map_err(|_| refused())??;
    if native_effects::observe_digest(root).await? != source_digest {
        return Err(refused());
    }
    Ok(prepared)
}

struct Flight {
    result: watch::Sender<Option<Value>>,
    cancel: watch::Sender<bool>,
    consumers: AtomicUsize,
    id: String,
}
static FLIGHTS: OnceLock<Mutex<HashMap<String, Weak<Flight>>>> = OnceLock::new();
struct Consumer(Arc<Flight>);
impl Drop for Consumer {
    fn drop(&mut self) {
        if self.0.consumers.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.0.cancel.send_replace(true);
        }
    }
}
fn subscribe(key: &str) -> CoreResult<(Consumer, bool)> {
    let mut map = FLIGHTS
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| refused())?;
    map.retain(|_, flight| flight.strong_count() > 0);
    if map
        .get(key)
        .and_then(Weak::upgrade)
        .is_some_and(|f| f.result.borrow().is_none() && *f.cancel.borrow())
    {
        return Err(CoreError::Refused("shared_verification_retiring"));
    }
    if let Some(flight) = map
        .get(key)
        .and_then(Weak::upgrade)
        .filter(|f| f.result.borrow().is_none() && !*f.cancel.borrow())
    {
        flight.consumers.fetch_add(1, Ordering::AcqRel);
        return Ok((Consumer(flight), false));
    }
    let (result, _) = watch::channel(None);
    let (cancel, _) = watch::channel(false);
    let flight = Arc::new(Flight {
        result,
        cancel,
        consumers: AtomicUsize::new(1),
        id: native_effects::identity()?,
    });
    map.insert(key.to_owned(), Arc::downgrade(&flight));
    Ok((Consumer(flight), true))
}
async fn execute(input: Inputs, spec: Spec, flight: Arc<Flight>) -> CoreResult<Value> {
    let _permit = crate::native_resources::shared_command(flight.cancel.subscribe()).await?;
    image_available(&spec, &input.scratch.0).await?;
    if *flight.cancel.borrow() {
        return Err(CoreError::Refused("owner_stopped"));
    }
    // The durable daemon name prevents a second physical run after a restart.
    // A name collision is a refusal, never permission to remove another run.
    let name = format!("cortex-shared-{}", input.key);
    let cidfile = input.scratch.0.join("container-id");
    let mut command = docker(&input.scratch.0)?;
    command
        .args([
            "run",
            "--rm",
            "--pull=never",
            "--name",
            &name,
            "--cidfile",
        ])
        .arg(&cidfile)
        .args([
            "--network=none",
            "--no-healthcheck",
            "--read-only",
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--pids-limit=256",
            "--memory=2g",
            "--cpus=2",
            "--stop-timeout=1",
            "--user=65534:65534",
            "--tmpfs",
            "/tmp:rw,nosuid,nodev,size=256m,mode=1777",
            "--tmpfs",
            "/work:rw,exec,nosuid,nodev,size=1g,mode=1777",
            "--mount",
        ])
        .arg(format!(
            "type=bind,source={},target=/source,readonly",
            input.snapshot.display()
        ))
        .args([
            "--workdir=/work",
            "--entrypoint=/usr/bin/env",
            &spec.image,
            "-i",
            "PATH=/opt/cargo/bin:/usr/local/bin:/usr/bin:/bin",
            "HOME=/tmp/home",
            "CARGO_HOME=/tmp/cargo",
            "RUSTUP_HOME=/opt/rustup",
            "CARGO_TARGET_DIR=/work/target",
            "LANG=C.UTF-8",
            "TZ=UTC",
            "/usr/bin/timeout",
            "--kill-after=5",
            "1200",
            "/bin/sh",
            "-c",
            "mkdir -p /tmp/home /tmp/cargo /work/check || exit; for p in registry git config config.toml; do if [ -e /opt/cargo/$p ]; then ln -s /opt/cargo/$p /tmp/cargo/$p || exit; fi; done; cp -R /source/. /work/check/ && chmod -R u+w /work/check && cd /work/check && exec \"$@\"",
            "cortex-check",
        ])
        .args(&spec.argv);
    let result = native_effects::run_verifier(
        command,
        PathBuf::from("/work/check"),
        &spec.argv,
        flight.cancel.subscribe(),
        Duration::from_secs(1210),
    )
    .await;
    let container = std::fs::read_to_string(&cidfile).map_err(|_| refused())?;
    let container = container.trim();
    if container.len() != 64
        || !container
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(refused());
    }
    // Killing the client alone does not stop a daemon-owned container.
    let mut remove = docker(&input.scratch.0)?;
    remove.args(["rm", "--force", container]);
    let (_, cancel) = watch::channel(false);
    let cleanup =
        native_effects::capture_limited(remove, Duration::from_secs(20), cancel, 4096, false)
            .await?;
    // A normal --rm run already removed it; verify absence independently.
    let mut inspect = docker(&input.scratch.0)?;
    inspect.args(["container", "inspect", container]);
    let (_, cancel) = watch::channel(false);
    let absent =
        native_effects::capture_limited(inspect, Duration::from_secs(10), cancel, 4096, false)
            .await?;
    let missing = format!("Error response from daemon: No such container: {container}");
    if !cleanup.complete
        || cleanup.truncated
        || !absent.complete
        || absent.truncated
        || absent.code != Some(1)
        || String::from_utf8_lossy(&absent.stderr).trim() != missing
        || (cleanup.code != Some(0) && String::from_utf8_lossy(&cleanup.stderr).trim() != missing)
    {
        return Err(refused());
    }
    let mut result = result?;
    result["profile"] = json!("offline-private-container-v1");
    result["shared_verification"] = json!({"run_id":flight.id,"identity":input.key,"image":spec.image,"source_digest":input.source_digest,"cleanup_confirmed":true});
    Ok(result)
}
pub(super) async fn verify(
    root: PathBuf,
    spec: Spec,
    mut cancel: watch::Receiver<bool>,
) -> CoreResult<Value> {
    let input = inputs(root, &spec).await?;
    if *cancel.borrow() {
        return Err(CoreError::Refused("owner_stopped"));
    }
    let (consumer, leader) = subscribe(&input.key)?;
    if leader {
        let flight = consumer.0.clone();
        tokio::spawn(async move {
            let result = execute(input, spec, flight.clone()).await.unwrap_or_else(
                |e| json!({"observation":{"complete":false,"exit_code":null,"failure":e.code()}}),
            );
            flight.result.send_replace(Some(result));
        });
    }
    let mut result = consumer.0.result.subscribe();
    loop {
        if *cancel.borrow() {
            return Err(CoreError::Refused("owner_stopped"));
        }
        if let Some(value) = result.borrow().clone() {
            return Ok(value);
        }
        tokio::select! {
            changed = result.changed() => { changed.map_err(|_| refused())?; },
            changed = cancel.changed() => { if changed.is_err() { return Err(CoreError::Refused("owner_stopped")); } }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn image_identity_is_not_a_tag_or_remote_reference() {
        assert!(valid_image(&format!("sha256:{}", "a".repeat(64))));
        for image in [
            "ubuntu:latest",
            "sha256:abc",
            "tcp://host:2375",
            "sha256:ZZ",
        ] {
            assert!(!valid_image(image));
        }
    }
    #[test]
    fn model_image_and_arbitrary_commands_cannot_enable_the_daemon() {
        let a = format!("sha256:{}", "a".repeat(64));
        let image = if std::env::var(IMAGE_ENV).ok().as_deref() == Some(&a) {
            format!("sha256:{}", "b".repeat(64))
        } else {
            a
        };
        let argv = vec![
            PREFIX.into(),
            image,
            "--".into(),
            "cargo".into(),
            "test".into(),
            "--locked".into(),
            "--offline".into(),
            "-p".into(),
            "fixture".into(),
            "--lib".into(),
        ];
        assert!(selection(&argv).is_err());
        let mut arbitrary = argv;
        arbitrary[3] = "/bin/sh".into();
        assert!(selection(&arbitrary).is_err());
        assert!(
            selection(&["docker".into(), "run".into()])
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn sharing_is_inflight_only_and_cancellation_counts_consumers() {
        let key = native_effects::identity().unwrap();
        let (one, lead) = subscribe(&key).unwrap();
        assert!(lead);
        let (two, lead) = subscribe(&key).unwrap();
        assert!(!lead);
        assert!(Arc::ptr_eq(&one.0, &two.0));
        drop(one);
        assert!(!*two.0.cancel.borrow());
        let flight = two.0.clone();
        drop(two);
        assert!(*flight.cancel.borrow());
        assert!(subscribe(&key).is_err());
        flight
            .result
            .send_replace(Some(json!({"observation":{"complete":false}})));
        let (next, lead) = subscribe(&key).unwrap();
        assert!(lead);
        assert!(!Arc::ptr_eq(&flight, &next.0));
        next.0
            .result
            .send_replace(Some(json!({"observation":{"exit_code":1}})));
        let (third, lead) = subscribe(&key).unwrap();
        assert!(lead);
        assert!(!Arc::ptr_eq(&next.0, &third.0));
    }
    #[test]
    fn failures_are_shared_without_becoming_passes() {
        let key = native_effects::identity().unwrap();
        let (one, _) = subscribe(&key).unwrap();
        let (two, _) = subscribe(&key).unwrap();
        one.0.result.send_replace(Some(
            json!({"observation":{"complete":true,"exit_code":101}}),
        ));
        assert_eq!(
            two.0.result.borrow().as_ref().unwrap()["observation"]["exit_code"],
            101
        );
    }

    #[tokio::test]
    async fn private_snapshot_rejects_symlinks_and_binds_exact_bytes() {
        let project = Scratch::new().unwrap();
        std::fs::write(project.0.join("source"), "reviewed bytes").unwrap();
        let spec = Spec {
            image: format!("sha256:{}", "a".repeat(64)),
            argv: vec!["cargo".into(), "test".into()],
        };
        let first = inputs(project.0.clone(), &spec).await.unwrap();
        assert_eq!(
            std::fs::read(first.snapshot.join("source")).unwrap(),
            b"reviewed bytes"
        );
        std::fs::write(project.0.join("source"), "different bytes").unwrap();
        let second = inputs(project.0.clone(), &spec).await.unwrap();
        assert_ne!(first.key, second.key);
        std::os::unix::fs::symlink("source", project.0.join("link")).unwrap();
        assert!(inputs(project.0.clone(), &spec).await.is_err());
    }

    /// Explicit local Docker qualification, never silently skipped or treated as
    /// default coverage. The service-start image setting must name an installed
    /// image with Cargo/Rust at /opt/cargo and /opt/rustup and GNU coreutils.
    #[tokio::test]
    #[ignore = "requires owner-configured local Docker image; see shared-verification.md"]
    async fn real_docker_shares_one_offline_test_and_detaches_a_cancelled_consumer() {
        let image = std::env::var(IMAGE_ENV).expect("owner-configured image is required");
        let argv = vec![
            PREFIX.into(),
            image,
            "--".into(),
            "cargo".into(),
            "test".into(),
            "--locked".into(),
            "--offline".into(),
            "-p".into(),
            "shared-fixture".into(),
            "--lib".into(),
        ];
        let spec = selection(&argv).unwrap().unwrap();
        let project = Scratch::new().unwrap();
        std::fs::write(project.0.join("Cargo.toml"), "[package]\nname=\"shared-fixture\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[lib]\npath=\"lib.rs\"\n").unwrap();
        std::fs::write(
            project.0.join("Cargo.lock"),
            "version = 4\n\n[[package]]\nname = \"shared-fixture\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        let host_only = Scratch::new().unwrap();
        let sentinel = host_only.0.join("unmounted-host-file");
        std::fs::write(&sentinel, "private host sentinel").unwrap();
        std::fs::write(project.0.join("lib.rs"), format!("#[test] fn shared() {{ std::thread::sleep(std::time::Duration::from_secs(2)); assert!(!std::path::Path::new(\"/var/run/docker.sock\").exists()); assert!(!std::path::Path::new({:?}).exists()); assert_eq!(std::env::var(\"HOME\").unwrap(), \"/tmp/home\"); }}\n", sentinel.to_str().unwrap())).unwrap();
        let (_one, a) = watch::channel(false);
        let (_two, b) = watch::channel(false);
        let (stop, c) = watch::channel(false);
        let cancel = async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            stop.send_replace(true);
        };
        let (one, two, three, ()) = tokio::join!(
            verify(project.0.clone(), spec.clone(), a),
            verify(project.0.clone(), spec.clone(), b),
            verify(project.0.clone(), spec, c),
            cancel
        );
        let one = one.unwrap();
        let two = two.unwrap();
        assert_eq!(one["observation"]["exit_code"], 0, "{one}");
        assert_eq!(
            one["shared_verification"]["run_id"],
            two["shared_verification"]["run_id"]
        );
        assert!(one["shared_verification"]["run_id"].is_string());
        assert_eq!(three.unwrap_err().code(), "owner_stopped");

        // Exercise the real task driver as well: its project-wide scheduling
        // mutex must not serialize independent tasks before they can subscribe.
        let key = cortex_core::ProjectKey::new(&project.0, cortex_core::StoreChannel::Dev).unwrap();
        let host =
            tokio::task::spawn_blocking(move || crate::native_sessions::NativeHost::open(key))
                .await
                .unwrap()
                .unwrap();
        let owner_one = host
            .create("shared-one".into(), "Check fixture".into(), "owner".into())
            .await
            .unwrap();
        let owner_two = host
            .create("shared-two".into(), "Check fixture".into(), "owner".into())
            .await
            .unwrap();
        let snapshot = native_effects::observe(project.0.clone()).await.unwrap();
        let digest = snapshot.project_digest.unwrap();
        let plan = json!({"tasks":[],"verification":[argv]});
        host.executor
            .write(move |db| {
                for task in ["shared-one", "shared-two"] {
                    db.execute(
                        "UPDATE runtime_tasks SET state='VERIFYING',plan_json=? WHERE task_id=?",
                        (plan.to_string(), task),
                    )?;
                    let revision: i64 = db.query_row(
                        "SELECT revision FROM runtime_tasks WHERE task_id=?",
                        [task],
                        |r| r.get(0),
                    )?;
                    cortex_core::lifecycle::event_tx(
                        db,
                        task,
                        "REVIEW_NOT_REQUIRED",
                        json!({"revision":revision,"revision_digest":digest}),
                    )?;
                }
                Ok(())
            })
            .unwrap()
            .await
            .unwrap()
            .unwrap();
        let (one, two) = tokio::join!(
            host.advance_step("shared-one".into(), owner_one, true),
            host.advance_step("shared-two".into(), owner_two, true)
        );
        assert_eq!(one.unwrap()["recheck"], true);
        assert_eq!(two.unwrap()["recheck"], true);
        host.executor.read(|db| {
            let mut query=db.prepare("SELECT task_id,result_json FROM runtime_requests WHERE actor='native-verifier-output' AND operation='native_command_output' ORDER BY task_id")?;
            let rows=query.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?.collect::<Result<Vec<_>,_>>()?;
            assert_eq!(rows.len(),2);
            let first:Value=serde_json::from_str(&rows[0].1)?; let second:Value=serde_json::from_str(&rows[1].1)?;
            assert_eq!(first["observation"]["exit_code"],0,"{first}");
            assert_eq!(second["observation"]["exit_code"],0,"{second}");
            assert_eq!(first["shared_verification"]["run_id"],second["shared_verification"]["run_id"]);
            assert!(first["shared_verification"]["run_id"].is_string());
            assert_ne!(first["tool_call_ref"],second["tool_call_ref"]);
            Ok(())
        }).unwrap().await.unwrap().unwrap();
        tokio::task::spawn_blocking(move || drop(host))
            .await
            .unwrap();
    }
}
