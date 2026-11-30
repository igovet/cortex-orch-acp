//! Workspace service owner for storage maintenance. It never starts or resumes
//! execution. Only runtimes already opened by a local project activation qualify.
use crate::{Service, machine::retention, project_path};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Seek, SeekFrom},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::watch, time::Instant};

const INTERVAL: Duration = Duration::from_secs(60 * 60);
const DIAGNOSTIC_AGE: Duration = Duration::from_secs(30 * 86_400);
const DIAGNOSTIC_BATCH: usize = 32;
const DIAGNOSTIC_BYTES: u64 = 64 * 1024 * 1024;

/// Remove only old, closed entries from the two diagnostic producers owned by
/// this service. Any uncertainty (including an unavailable `/proc` snapshot)
/// retains the evidence.
fn retain_diagnostics(state: &Path, now: SystemTime) {
    let Ok(root_meta) = fs::symlink_metadata(state) else {
        return;
    };
    let uid = unsafe { libc::geteuid() };
    if root_meta.uid() != uid || root_meta.mode() & 0o077 != 0 {
        return;
    }
    let cutoff = now.checked_sub(DIAGNOSTIC_AGE).unwrap_or(UNIX_EPOCH);
    let mut candidates = Vec::<(SystemTime, PathBuf)>::new();
    let Some(open) = open_paths() else {
        return;
    };
    for leaf in ["engine-logs", "agent-crashes"] {
        let root = state.join(leaf);
        let Ok(root_meta) = fs::symlink_metadata(&root) else {
            continue;
        };
        if root_meta.uid() != uid
            || root_meta.mode() & 0o077 != 0
            || root_meta.file_type().is_symlink()
            || !root_meta.is_dir()
        {
            continue;
        }
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.uid() != uid || meta.file_type().is_symlink() || meta.mode() & 0o077 != 0 {
                continue;
            }
            if (leaf == "engine-logs" && (!meta.is_dir() || !valid_engine_name(&path)))
                || (leaf == "agent-crashes" && (!meta.is_file() || !valid_crash_name(&path)))
            {
                continue;
            }
            let Some(modified) = newest_mtime(&path) else {
                continue;
            };
            if modified > cutoff || (leaf == "engine-logs" && !closed_engine_log(&path, uid)) {
                continue;
            }
            if open.iter().any(|fd| same_or_below(fd, &path)) {
                continue;
            }
            candidates.push((modified, path));
        }
    }
    candidates.sort_by_key(|(modified, _)| *modified);
    let mut removed = 0;
    let mut bytes: u64 = 0;
    for (_, path) in candidates.into_iter().take(DIAGNOSTIC_BATCH) {
        if removed == DIAGNOSTIC_BATCH {
            break;
        }
        if !owned_tree(&path, uid) {
            continue;
        }
        let size = tree_size(&path).unwrap_or(u64::MAX);
        if bytes.saturating_add(size) > DIAGNOSTIC_BYTES {
            break;
        }
        let result = if path.is_dir() {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
        if result.is_ok() {
            removed += 1;
            bytes = bytes.saturating_add(size);
        }
    }
}

fn owned_tree(path: &Path, uid: u32) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if meta.uid() != uid || meta.file_type().is_symlink() || meta.mode() & 0o077 != 0 {
        return false;
    }
    if meta.is_file() {
        return true;
    }
    if !meta.is_dir() {
        return false;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return false;
    };
    let mut names = BTreeSet::new();
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if !names.insert(name.clone())
            || !matches!(name.as_str(), "stderr.log" | "observations.jsonl")
            || !owned_tree(&entry.path(), uid)
        {
            return false;
        }
    }
    names.len() == 2
}

fn valid_engine_name(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let suffix = name.strip_prefix("eirt_").unwrap_or("");
    suffix.len() == 12 && suffix.bytes().all(|b| b.is_ascii_hexdigit())
}

fn valid_crash_name(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let Some(stem) = name.strip_suffix(".log") else {
        return false;
    };
    let Some((stamp, pid)) = stem.split_once('-') else {
        return false;
    };
    !pid.is_empty() && stamp.len() == 19
        && pid.bytes().all(|b| b.is_ascii_digit())
        && stamp.bytes().all(|b| b.is_ascii_digit())
}

fn newest_mtime(path: &Path) -> Option<SystemTime> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.is_dir() {
        let observed = fs::symlink_metadata(path.join("observations.jsonl")).ok()?.modified().ok()?;
        let stderr = fs::symlink_metadata(path.join("stderr.log")).ok()?.modified().ok()?;
        Some(observed.max(stderr))
    } else {
        Some(meta.modified().ok()?)
    }
}

fn tree_size(path: &Path) -> Option<u64> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.is_dir() {
        Some(
            fs::read_dir(path)
                .ok()?
                .flatten()
                .map(|e| tree_size(&e.path()))
                .collect::<Option<Vec<_>>>()?
                .into_iter()
                .sum(),
        )
    } else {
        Some(meta.len())
    }
}

fn closed_engine_log(path: &Path, uid: u32) -> bool {
    let observations = path.join("observations.jsonl");
    let Ok(meta) = fs::symlink_metadata(&observations) else {
        return false;
    };
    if !meta.is_file()
        || meta.file_type().is_symlink()
        || meta.uid() != uid
        || meta.mode() & 0o077 != 0
    {
        return false;
    }
    let stderr = path.join("stderr.log");
    let Ok(stderr_meta) = fs::symlink_metadata(&stderr) else {
        return false;
    };
    if !stderr_meta.is_file()
        || stderr_meta.file_type().is_symlink()
        || stderr_meta.uid() != uid
        || stderr_meta.mode() & 0o077 != 0
    {
        return false;
    }
    let Ok(mut file) = fs::File::open(observations) else {
        return false;
    };
    let len = meta.len().min(64 * 1024);
    if meta.len() > len && file.seek(SeekFrom::End(-(len as i64))).is_err() {
        return false;
    }
    let mut bytes = Vec::new();
    if file.take(len).read_to_end(&mut bytes).is_err() {
        return false;
    }
    String::from_utf8_lossy(&bytes).contains("\"event\":\"process_exited\"")
}

fn open_paths() -> Option<Vec<PathBuf>> {
    let processes = fs::read_dir("/proc").ok()?;
    let mut result = Vec::new();
    for proc in processes {
        let Ok(proc) = proc else {
            continue;
        };
        if !proc
            .file_name()
            .to_string_lossy()
            .bytes()
            .all(|b| b.is_ascii_digit())
        {
            continue;
        }
        let Ok(fds) = fs::read_dir(proc.path().join("fd")) else {
            continue;
        };
        for fd in fds.flatten() {
            if let Ok(target) = fd.path().read_link() {
                if let Ok(canonical) = target.canonicalize() {
                    result.push(canonical);
                }
            }
        }
    }
    Some(result)
}

fn same_or_below(path: &Path, root: &Path) -> bool {
    path == root || path.strip_prefix(root).is_ok()
}

#[cfg(test)]
mod diagnostic_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn diagnostics_require_closed_producer_shapes_and_retain_recent_or_symlinked() {
        let root = std::env::temp_dir().join(format!(
            "cortex-diagnostic-retention-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("engine-logs/eirt_0123456789ab")).unwrap();
        fs::create_dir_all(root.join("engine-logs/eirt_aaaaaaaaaaaa")).unwrap();
        fs::create_dir_all(root.join("engine-logs/eirt_deadbeefcafe")).unwrap();
        fs::create_dir_all(root.join("engine-logs/not-a-producer")).unwrap();
        fs::create_dir(root.join("agent-crashes")).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(root.join("engine-logs"), fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(
            root.join("agent-crashes"),
            fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        for dir in [
            "eirt_0123456789ab",
            "eirt_aaaaaaaaaaaa",
            "eirt_deadbeefcafe",
            "not-a-producer",
        ] {
            fs::set_permissions(
                root.join("engine-logs").join(dir),
                fs::Permissions::from_mode(0o700),
            )
            .unwrap();
        }
        fs::write(
            root.join("engine-logs/eirt_0123456789ab/stderr.log"),
            b"old",
        )
        .unwrap();
        fs::write(
            root.join("engine-logs/eirt_0123456789ab/observations.jsonl"),
            b"{\"event\":\"process_exited\"}\n",
        )
        .unwrap();
        fs::write(
            root.join("engine-logs/eirt_aaaaaaaaaaaa/stderr.log"),
            b"recent",
        )
        .unwrap();
        fs::write(
            root.join("engine-logs/eirt_aaaaaaaaaaaa/observations.jsonl"),
            b"{\"event\":\"process_exited\"}\n",
        )
        .unwrap();
        fs::write(
            root.join("engine-logs/eirt_deadbeefcafe/stderr.log"),
            b"active",
        )
        .unwrap();
        fs::write(
            root.join("engine-logs/eirt_deadbeefcafe/observations.jsonl"),
            b"{\"event\":\"process_started\"}\n",
        )
        .unwrap();
        fs::write(
            root.join("engine-logs/not-a-producer/stderr.log"),
            b"unsafe",
        )
        .unwrap();
        for file in [
            "eirt_0123456789ab/stderr.log",
            "eirt_0123456789ab/observations.jsonl",
            "eirt_aaaaaaaaaaaa/stderr.log",
            "eirt_aaaaaaaaaaaa/observations.jsonl",
            "eirt_deadbeefcafe/stderr.log",
            "eirt_deadbeefcafe/observations.jsonl",
            "not-a-producer/stderr.log",
        ] {
            fs::set_permissions(
                root.join("engine-logs").join(file),
                fs::Permissions::from_mode(0o600),
            )
            .unwrap();
        }
        let old = SystemTime::now() - DIAGNOSTIC_AGE - Duration::from_secs(1);
        for file in [
            "eirt_0123456789ab/stderr.log",
            "eirt_0123456789ab/observations.jsonl",
            "eirt_deadbeefcafe/stderr.log",
            "eirt_deadbeefcafe/observations.jsonl",
        ] {
            fs::File::options()
                .write(true)
                .open(root.join("engine-logs").join(file))
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        retain_diagnostics(&root, SystemTime::now());
        assert!(!root.join("engine-logs/eirt_0123456789ab").exists());
        assert!(root.join("engine-logs/eirt_aaaaaaaaaaaa").exists());
        assert!(root.join("engine-logs/eirt_deadbeefcafe").exists());
        assert!(root.join("engine-logs/not-a-producer").exists());
        let outside = root.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("stderr.log"), b"outside").unwrap();
        fs::remove_dir_all(root.join("engine-logs")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("engine-logs")).unwrap();
        retain_diagnostics(&root, SystemTime::now());
        assert!(outside.exists());
        let _ = fs::remove_dir_all(root);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, LaunchSpec};
    use serde_json::{Value, json};
    use std::{
        fs,
        future::{Future, poll_fn},
        os::unix::fs::PermissionsExt,
        path::{Path, PathBuf},
        pin::pin,
        sync::atomic::AtomicU64,
    };

    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn task_file(config: &Config, project: &str) -> PathBuf {
        config
            .state_dir
            .join("product")
            .join(format!("{project}.json"))
    }

    fn record(path: &Path, done_at: u64) {
        fs::write(
            path,
            json!({
                "tasks":{"closed":{"status":"done","doneAt":done_at,"work":"unmerged"}},
                "messages":[],"comments":{},"sprints":[]
            })
            .to_string(),
        )
        .unwrap();
    }

    fn archived(path: &Path) -> Value {
        serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap()["tasks"]["closed"]
            ["archive"]
            .clone()
    }

    async fn wait_for_invalidation(events: &mut tokio::sync::broadcast::Receiver<Value>, id: &str) {
        loop {
            let event = events.recv().await.unwrap();
            if event["type"] == "invalidated" && event["projectId"] == id {
                return;
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn service_storage_retention_visits_on_activation_and_hourly_until_shutdown() {
        // Keep Tokio from auto-advancing while the service waits for real Git I/O.
        // The blocking task also bounds the test if an expected event never arrives.
        let (done, pending) = std::sync::mpsc::channel::<()>();
        let mut watchdog =
            tokio::task::spawn_blocking(move || pending.recv_timeout(Duration::from_secs(60)));
        let checkpoint = std::cell::Cell::new("setup");
        tokio::select! {
            result = &mut watchdog => panic!("storage retention test did not finish at {}: {result:?}", checkpoint.get()),
            () = exercise_storage_retention(&checkpoint) => {}
        }
        drop(done);
        assert_eq!(
            watchdog.await.unwrap(),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        );
    }

    async fn next_deadline(
        parked: &mut watch::Receiver<Option<Instant>>,
        after: Option<Instant>,
    ) -> Instant {
        parked
            .wait_for(|deadline| *deadline > after)
            .await
            .unwrap()
            .unwrap()
    }

    async fn advance_through(due: Instant) {
        // Tokio rounds fractional-millisecond deadlines up to its next timer tick.
        tokio::time::advance(due - Instant::now() + Duration::from_millis(1)).await;
    }

    async fn exercise_storage_retention(checkpoint: &std::cell::Cell<&'static str>) {
        const WEEK: u64 = 7 * 86_400_000;
        const START: u64 = 10 * WEEK;
        const HOUR: u64 = 3_600_000;
        let base =
            std::env::temp_dir().join(format!("cortex-storage-retention-{}", std::process::id()));
        fs::create_dir(&base).unwrap();
        let fixture = Fixture(base);
        fs::set_permissions(&fixture.0, fs::Permissions::from_mode(0o700)).unwrap();
        let projects = fixture.0.join("projects");
        let alpha = projects.join("alpha");
        let beta = projects.join("beta");
        fs::create_dir_all(&alpha).unwrap();
        fs::create_dir_all(&beta).unwrap();
        let config = Config {
            runtime_dir: fixture.0.join("runtime"),
            state_dir: fixture.0.join("state"),
            allowed_root: projects,
            launch: LaunchSpec::bare(),
            request_timeout: Duration::from_secs(5),
            shutdown_timeout: Duration::from_secs(1),
            event_capacity: 64,
        };
        let service = Service::bind_native(
            config.clone(),
            Arc::new(crate::native_runtime::UnqualifiedRoutes),
        )
        .await
        .unwrap();
        let a = service.register(&alpha, "Alpha").await.unwrap()["projectId"]
            .as_str()
            .unwrap()
            .to_owned();
        let b = service.register(&beta, "Beta").await.unwrap()["projectId"]
            .as_str()
            .unwrap()
            .to_owned();
        let first = task_file(&config, &a);
        let second = task_file(&config, &b);
        fs::create_dir_all(first.parent().unwrap()).unwrap();
        let wall = Arc::new(AtomicU64::new(START));
        let clock = wall.clone();
        record(&first, START - WEEK);
        record(&second, START - WEEK);
        // Exercise an hourly deadline between Tokio timer ticks.
        tokio::time::advance(Duration::from_micros(500)).await;
        let mut events = service.subscribe();
        // Drive the production retention loop without launching the unrelated sprint
        // scheduler, whose store reads can legitimately defer an exclusive purge.
        let (stop_retention, stop) = watch::channel(());
        let (parked, mut schedule) = watch::channel(None);
        let retaining = tokio::spawn(service.clone().run_storage_retention(
            stop,
            move || UNIX_EPOCH + Duration::from_millis(clock.load(Ordering::Relaxed)),
            move |due| {
                let parked = parked.clone();
                async move {
                    let mut sleep = pin!(tokio::time::sleep_until(due));
                    let mut announced = false;
                    poll_fn(|cx| {
                        let result = sleep.as_mut().poll(cx);
                        if result.is_pending() && !announced {
                            let _ = parked.send_replace(Some(due));
                            announced = true;
                        }
                        result
                    })
                    .await
                }
            },
        ));
        let activated_at = Instant::now();
        checkpoint.set("alpha activation");
        service.activate(&a).await.unwrap();
        wait_for_invalidation(&mut events, &a).await;
        assert_eq!(archived(&first)["at"], START);
        assert!(archived(&second).is_null());

        checkpoint.set("beta activation");
        service.activate(&b).await.unwrap();
        wait_for_invalidation(&mut events, &b).await;
        assert_eq!(archived(&second)["at"], START);
        record(&second, START - WEEK);
        let store = cortex_core::Store::open_for_workspace_retention(
            crate::native_runtime::key(&beta).unwrap(),
        )
        .unwrap();
        store.write(|db| {
            db.execute("INSERT INTO workspace_tasks(task_id,project_id,description,execution_id,created_at) VALUES ('expired',?,'Finished','execution','now')", [&b])?;
            db.execute("INSERT INTO tasks VALUES ('t_00000000000000000000000000000001',?,'now')", [beta.to_str()])?;
            db.execute("INSERT INTO runtime_tasks(task_id,state,goal,created_at,updated_at) VALUES ('t_00000000000000000000000000000001','COMPLETED','Fixture','now','now')", [])?;
            db.execute("INSERT INTO task_owners VALUES ('t_00000000000000000000000000000001','owner',1,'now')", [])?;
            db.execute("INSERT INTO acp_host_sessions VALUES ('display',?,'t_00000000000000000000000000000001','{\"name\":\"cortex-native\"}','{}','[]','now',NULL)", [beta.to_str()])?;
            db.execute("INSERT INTO workspace_executions VALUES ('execution','expired','t_00000000000000000000000000000001','display',1,1,'now')", [])?;
            Ok(())
        }).unwrap();
        let mut product: Value = serde_json::from_slice(&fs::read(&second).unwrap()).unwrap();
        product["tasks"]["expired"] = json!({
            "status":"done","doneAt":1,"work":"merged",
            "archive":{"at":WEEK,"previousStatus":"done"}
        });
        fs::write(&second, product.to_string()).unwrap();
        let saved_settings = config.state_dir.join("machine.json");
        fs::write(&saved_settings, br#"{"automaticArchivePurge":false}"#).unwrap();
        // An unreadable first project does not stop the other project's hourly visit.
        fs::write(&first, b"{broken").unwrap();
        let first_due = next_deadline(&mut schedule, None).await;
        assert_eq!(first_due, activated_at + INTERVAL);
        for _ in 0..3 {
            schedule.borrow_and_update();
            service.retention_wake.notify_one();
            schedule.changed().await.unwrap();
            assert_eq!(*schedule.borrow_and_update(), Some(first_due));
        }
        tokio::time::advance(first_due - Instant::now() - Duration::from_secs(60)).await;
        assert!(
            archived(&second).is_null(),
            "duplicate wakes do not create another pass"
        );
        checkpoint.set("first hourly visit");
        wall.store(START + HOUR, Ordering::Relaxed);
        advance_through(first_due).await;
        let second_due = next_deadline(&mut schedule, Some(first_due)).await;
        assert_eq!(second_due, Instant::now() + INTERVAL);
        assert_eq!(archived(&second)["at"], START + HOUR);
        assert!(
            serde_json::from_slice::<Value>(&fs::read(&second).unwrap()).unwrap()["tasks"]
                ["expired"]["purged"]
                .is_null(),
            "machine setting disables background purge"
        );
        wait_for_invalidation(&mut events, &b).await;
        fs::write(&saved_settings, b"{}").unwrap();
        checkpoint.set("second hourly visit");
        wall.store(START + 2 * HOUR, Ordering::Relaxed);
        advance_through(second_due).await;
        let third_due = next_deadline(&mut schedule, Some(second_due)).await;
        assert_eq!(third_due, Instant::now() + INTERVAL);
        let seen: Value = serde_json::from_slice(&fs::read(&second).unwrap()).unwrap();
        assert_eq!(
            seen["tasks"]["expired"]["purged"], true,
            "eligible archive was not purged"
        );
        assert_eq!(
            store
                .read(|db| Ok(db.query_row(
                    "SELECT count(*) FROM workspace_tasks WHERE task_id='expired'",
                    [],
                    |r| r.get::<_, i64>(0)
                )?))
                .unwrap(),
            0
        );

        wait_for_invalidation(&mut events, &b).await;
        checkpoint.set("shutdown");
        service.stop().await.unwrap();
        // serve_with_retention_clock closes this channel and joins the loop on shutdown.
        drop(stop_retention);
        retaining.await.unwrap();
        record(&second, WEEK);
        tokio::time::advance(INTERVAL).await;
        assert!(archived(&second).is_null());
    }
}

struct Visit {
    due: Instant,
    cursor: Option<String>,
}

impl Service {
    pub(super) async fn storage_retention(
        self: Arc<Self>,
        stop: watch::Receiver<()>,
        wall_clock: impl Fn() -> SystemTime,
    ) {
        self.run_storage_retention(stop, wall_clock, tokio::time::sleep_until)
            .await;
    }

    async fn run_storage_retention<F: std::future::Future<Output = ()>>(
        self: Arc<Self>,
        mut stop: watch::Receiver<()>,
        wall_clock: impl Fn() -> SystemTime,
        sleep_until: impl Fn(Instant) -> F,
    ) {
        let mut visits = BTreeMap::<String, Visit>::new();
        let mut next_diagnostics = Instant::now();
        loop {
            if self.stopping.load(Ordering::Acquire) || stop.has_changed().is_err() {
                return;
            }
            let active = {
                let state = self.state.lock().await;
                state
                    .projects
                    .iter()
                    .filter(|project| state.native.contains_key(&project.project_id))
                    .map(|project| (project.project_id.clone(), project.canonical_root.clone()))
                    .collect::<Vec<_>>()
            };
            let ids: BTreeSet<_> = active.iter().map(|(id, _)| id).collect();
            visits.retain(|id, _| ids.contains(id));
            let now = Instant::now();
            let at = wall_clock();
            let at_ms = at
                .duration_since(UNIX_EPOCH)
                .ok()
                .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok());
            let mut visited = false;
            for (id, root) in active {
                if self.stopping.load(Ordering::Acquire) || stop.has_changed().is_err() {
                    return;
                }
                let visit = visits.entry(id.clone()).or_insert(Visit {
                    due: now,
                    cursor: None,
                });
                if visit.due > now {
                    continue;
                }
                // Missed ticks coalesce. No new work is spawned per timer tick.
                visit.due = now + INTERVAL;
                visited = true;
                let Some(at_ms) = at_ms else { continue };
                if !project_path(&self.config.allowed_root, &root)
                    .is_ok_and(|canonical| canonical == root)
                {
                    continue;
                }
                let stopping =
                    || self.stopping.load(Ordering::Acquire) || stop.has_changed().is_err();
                if matches!(
                    retention::scheduled_project(
                        &self.config,
                        &root,
                        &id,
                        at_ms,
                        &mut visit.cursor,
                        stopping
                    )
                    .await,
                    Ok(true)
                ) {
                    let _ = self
                        .events
                        .send(serde_json::json!({"type":"invalidated","projectId":id}));
                }
            }
            if visited && !self.stopping.load(Ordering::Acquire) && stop.has_changed().is_ok() {
                retention::scheduled_attachments(&self.config.state_dir, at);
                if Instant::now() >= next_diagnostics {
                    let state = self.config.state_dir.clone();
                    let _ = tokio::task::spawn_blocking(move || retain_diagnostics(&state, at)).await;
                    next_diagnostics = Instant::now() + Duration::from_secs(3600);
                }
            }
            let deadline = visits.values().map(|v| v.due).min();
            tokio::select! {
                _ = stop.changed() => return,
                _ = self.retention_wake.notified() => {},
                _ = async {
                    match deadline {
                        Some(due) => sleep_until(due).await,
                        None => std::future::pending().await,
                    }
                } => {},
            }
        }
    }
}
