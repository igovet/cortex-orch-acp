//! Admission for runtime-owned launches. A permit is not an OS memory limit.
use cortex_core::{CoreError, CoreResult, channels, lifecycle, ownership, store::executor::StoreExecutor};
use serde_json::json;
use std::{
    future::Future,
    io,
    os::linux::net::SocketAddrExt,
    os::unix::net::{SocketAddr, UnixDatagram},
    path::Path,
    sync::Arc,
    time::Duration,
};

#[derive(Clone, Copy, Default)]
struct Memory {
    available_kib: Option<u64>,
    swap_free_kib: Option<u64>,
    full_avg10: Option<f64>,
}

impl Memory {
    fn parse(meminfo: &str, pressure: &str) -> Self {
        let kib = |key| {
            let mut fields = meminfo.lines().find_map(|line| line.strip_prefix(key))?.split_whitespace();
            let value = fields.next()?.parse().ok()?;
            (fields.next()? == "kB").then_some(value)
        };
        let full_avg10 = pressure.lines().find_map(|line| {
            let mut fields = line.split_whitespace();
            if fields.next()? != "full" {
                return None;
            }
            fields.find_map(|field| field.strip_prefix("avg10="))?.parse::<f64>().ok()
                .filter(|value| (0.0..=100.0).contains(value))
        });
        Self {
            available_kib: kib("MemAvailable:"),
            swap_free_kib: kib("SwapFree:"),
            full_avg10,
        }
    }

    fn host() -> Self {
        Self::parse(
            &std::fs::read_to_string("/proc/meminfo").unwrap_or_default(),
            &std::fs::read_to_string("/proc/pressure/memory").unwrap_or_default(),
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Work {
    Engine,
    Light,
    Heavy,
}

impl Work {
    /// Recognize tool names even inside common wrappers, shell strings or absolute paths.
    /// This is a conservative scheduling heuristic, not a shell parser or a security control.
    pub(super) fn command(argv: &[String]) -> Self {
        if argv.iter().flat_map(|arg| {
            arg.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '/' | '_' | '-' | '.' | '+'))
        }).any(|word| {
            let base = Path::new(word).file_name().and_then(|s| s.to_str()).unwrap_or_default();
            matches!(base,
                "cargo" | "rustc" | "npm" | "npx" | "pnpm" | "yarn" | "bun" |
                "make" | "gmake" | "cmake" | "ninja" | "meson" | "bazel" |
                "gradle" | "gradlew" | "mvn" | "go" | "gcc" | "g++" | "clang" |
                "node" | "tsc" | "vite" | "webpack" | "vitest" |
                "docker" | "podman" | "dpkg-deb" | "debuild" | "rpmbuild" |
                "cortex-xtask" | "cortex-xtask.sh" | "web-dev.sh"
            ) || base.starts_with("build-") || base.ends_with(".sh")
        }) {
            Self::Heavy
        } else {
            Self::Light
        }
    }
}

#[derive(Clone, Copy)]
struct Limits {
    critical_kib: u64,
    heavy_kib: u64,
    slots: u8,
}

impl Limits {
    fn host() -> Self {
        fn number(name: &str, default: u64, min: u64, max: u64) -> u64 {
            std::env::var(name).ok().and_then(|v| v.parse().ok())
                .filter(|n| (min..=max).contains(n)).unwrap_or(default)
        }
        let critical = number("CORTEX_MEMORY_CRITICAL_MIB", 512, 64, 1_048_576);
        let heavy = number("CORTEX_MEMORY_HEAVY_MIB", 1536, 64, 1_048_576);
        Self {
            critical_kib: critical * 1024,
            heavy_kib: heavy.max(critical) * 1024,
            slots: number("CORTEX_HEAVY_COMMAND_LIMIT", 1, 1, 8) as u8,
        }
    }

    fn pressure(self, sample: Memory, work: Work) -> Option<&'static str> {
        if sample.full_avg10.is_some_and(|avg| avg >= 10.0)
            || sample.available_kib.is_some_and(|available| available < self.critical_kib)
        {
            return Some("memory_critical");
        }
        let floor = match work {
            Work::Engine if sample.swap_free_kib == Some(0) => self.heavy_kib,
            Work::Heavy => self.heavy_kib,
            _ => self.critical_kib,
        };
        sample.available_kib.filter(|&available| available < floor).map(|_| "memory_headroom")
    }
}

/// A Linux abstract socket is a kernel-owned lock, shared by Cortex processes
/// for this UID without touching a project, channel, HOME, or lock file.
/// The kernel releases it when the last descriptor closes.
pub(super) struct Permit {
    _slot: Option<UnixDatagram>,
}

fn try_admit(
    source: impl FnOnce() -> Memory,
    limits: Limits,
    work: Work,
    namespace: &str,
) -> CoreResult<Result<Permit, &'static str>> {
    let count = match work {
        Work::Light => 0,
        Work::Engine => 1,
        Work::Heavy => limits.slots,
    };
    let kind = if work == Work::Engine { "engine" } else { "command" };
    let mut slot = None;
    for index in 0..count {
        let address = SocketAddr::from_abstract_name(format!("{namespace}.{kind}.{index}"))?;
        match UnixDatagram::bind_addr(&address) {
            Ok(socket) => { slot = Some(socket); break; }
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => {}
            Err(error) => return Err(error.into()),
        }
    }
    // Sample after taking the slot so two callers can't both act on one sample
    // while contending for the same slot. Never keep a slot while waiting for RAM.
    if let Some(reason) = limits.pressure(source(), work) {
        return Ok(Err(reason));
    }
    if count > 0 && slot.is_none() {
        return Ok(Err(if work == Work::Engine { "engine_start_slot" } else { "heavy_command_slot" }));
    }
    Ok(Ok(Permit { _slot: slot }))
}

struct Notice {
    executor: Arc<StoreExecutor>,
    task: String,
    id: String,
    ended: bool,
}

impl Notice {
    fn end(&self) -> CoreResult<tokio::sync::oneshot::Receiver<CoreResult<()>>> {
        let (task, id) = (self.task.clone(), self.id.clone());
        self.executor.write(move |db| {
            lifecycle::event_tx(db, &task, "NATIVE_RESOURCE_WAIT_ENDED", json!({"wait_id":id}))?;
            Ok(())
        })
    }

    async fn finish(mut self) -> CoreResult<()> {
        receive(self.end()?).await?;
        self.ended = true;
        Ok(())
    }
}

impl Drop for Notice {
    fn drop(&mut self) {
        if !self.ended {
            // Cancellation can drop the awaiting tool or turn. The update is
            // queued on the owned writer; its receiver need not remain live.
            let _ = self.end();
        }
    }
}

async fn receive<T>(receiver: tokio::sync::oneshot::Receiver<CoreResult<T>>) -> CoreResult<T> {
    receiver.await.map_err(|_| CoreError::Refused("native_host_closed"))?
}

fn admission_namespace() -> String {
    let namespace = format!("cortex.resource.v1.{}", unsafe { libc::geteuid() });
    // Unit tests still contend within the process, but not with other test
    // binaries or the running service for this user.
    #[cfg(test)]
    let namespace = format!("{namespace}.test.{}", std::process::id());
    namespace
}

/// Existing authority is rechecked while queued and immediately after admission.
/// No receipt claims a payload started while it was waiting.
pub(super) async fn admit<F>(
    executor: &Arc<StoreExecutor>,
    task: &str,
    assignment: Option<&str>,
    epoch: i64,
    work: Work,
    authorize: impl Fn() -> F,
) -> CoreResult<Permit>
where
    F: Future<Output = CoreResult<()>> + Send,
{
    let namespace = admission_namespace();
    let limits = Limits::host();
    wait_for_admission(executor, task, assignment, epoch, authorize, || {
        try_admit(Memory::host, limits, work, &namespace)
    }).await
}

async fn wait_for_admission<F>(
    executor: &Arc<StoreExecutor>,
    task: &str,
    assignment: Option<&str>,
    epoch: i64,
    authorize: impl Fn() -> F,
    try_launch: impl Fn() -> CoreResult<Result<Permit, &'static str>>,
) -> CoreResult<Permit>
where
    F: Future<Output = CoreResult<()>> + Send,
{
    let mut notice: Option<(Notice, &str)> = None;
    loop {
        authorize().await?;
        match try_launch()? {
            Ok(permit) => {
                if let Some((notice, _)) = notice.take() {
                    notice.finish().await?;
                }
                authorize().await?;
                return Ok(permit);
            }
            Err(reason) => {
                if notice.as_ref().is_none_or(|(_, last)| *last != reason) {
                    if let Some((notice, _)) = notice.take() {
                        notice.finish().await?;
                    }
                    let id = crate::native_effects::identity()?;
                    let wait = Notice { executor: executor.clone(), task: task.into(), id: id.clone(), ended: false };
                    let (task, assignment) = (task.to_owned(), assignment.map(str::to_owned));
                    receive(executor.write(move |db| {
                        let (_, revision) = lifecycle::domain::task_tx(db, &task)?;
                        lifecycle::event_tx(db, &task, "NATIVE_RESOURCE_WAITING", json!({
                            "wait_id":id, "assignment_ref":assignment, "owner_epoch":epoch,
                            "revision":revision, "reason":reason
                        }))?;
                        Ok(())
                    })?).await?;
                    notice = Some((wait, reason));
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

pub(super) async fn channel(
    executor: &Arc<StoreExecutor>,
    credential: &channels::Credential,
    identity: &channels::Identity,
    mode: &str,
    work: Work,
) -> CoreResult<Permit> {
    admit(executor, &identity.task, identity.assignment.as_deref(), identity.epoch, work, || async {
        let (c, mode) = (credential.clone(), mode.to_owned());
        receive(executor.read(move |db| {
            let active = channels::authenticate(db, &c.channel_id, c.secret(), true)?;
            if cortex_core::access::current(db, &active.task)? != mode {
                return Err(CoreError::Refused("channel_or_access_changed"));
            }
            Ok(())
        })?).await
    }).await
}

pub(super) async fn launch_authority(
    executor: &Arc<StoreExecutor>,
    task: &str,
    owner: &ownership::OwnerEpoch,
    credential: &channels::Credential,
) -> CoreResult<()> {
    let (task, owner, c) = (task.to_owned(), owner.clone(), credential.clone());
    receive(executor.write(move |db| {
        ownership::check_tx(db, &task, &owner)?;
        channels::authenticate(db, &c.channel_id, c.secret(), false)?;
        Ok(())
    })?).await
}

pub(super) fn auxiliary_engine() -> Result<Permit, &'static str> {
    let namespace = admission_namespace();
    try_admit(Memory::host, Limits::host(), Work::Engine, &namespace)
        .map_err(|_| "resource_admission_unavailable")?
        .map_err(|reason| if reason == "engine_start_slot" { "engine_start_busy" } else { "waiting_for_memory" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn host_memory_admission_queues_and_resumes_without_a_start_event() {
        use std::sync::atomic::{AtomicU64, Ordering};
        let identity = crate::native_effects::identity().unwrap();
        let root = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap();
        assert!(crate::hermetic::is_private_home(&root));
        let root = root.join(format!("resource-{identity}"));
        std::fs::create_dir(&root).unwrap();
        let executor = tokio::task::spawn_blocking(move || {
            Arc::new(StoreExecutor::open(crate::native_runtime::key(&root).unwrap()).unwrap())
        }).await.unwrap();
        let owner = receive(executor.publication(|store| {
            lifecycle::TaskMachine::new(store).create("t", "Capacity", "owner")
        }).unwrap()).await.unwrap();
        let available = Arc::new(AtomicU64::new(16));
        let memory = available.clone();
        let store = executor.clone();
        let launch = tokio::spawn(async move {
            let limits = Limits { critical_kib: 512, heavy_kib: 1024, slots: 1 };
            wait_for_admission(&store, "t", None, owner.epoch, || async { Ok(()) }, || {
                try_admit(|| Memory { available_kib: Some(memory.load(Ordering::Acquire)), ..Memory::default() },
                    limits, Work::Heavy, &format!("cortex.test.{identity}"))
            }).await
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let (waiting, started) = receive(executor.read(|db| {
                    Ok(db.query_row(
                        "SELECT count(*) FILTER (WHERE type='NATIVE_RESOURCE_WAITING'),
                                count(*) FILTER (WHERE type='NATIVE_COMMAND_STARTED')
                         FROM runtime_events WHERE task_id='t'",
                        [], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
                    )?)
                }).unwrap()).await.unwrap();
                assert_eq!(started, 0);
                if waiting == 1 { break; }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        assert!(!launch.is_finished(), "low memory did not admit the launch");
        available.store(1024, Ordering::Release);
        let _permit = tokio::time::timeout(Duration::from_secs(5), launch)
            .await.unwrap().unwrap().unwrap();
        let closed = receive(executor.read(|db| {
            Ok(db.query_row(
                "SELECT count(*) FROM runtime_events e JOIN runtime_events x USING(task_id)
                 WHERE e.type='NATIVE_RESOURCE_WAITING' AND x.type='NATIVE_RESOURCE_WAIT_ENDED'
                 AND json_extract(e.payload_json,'$.wait_id')=json_extract(x.payload_json,'$.wait_id')",
                [], |row| row.get::<_, i64>(0),
            )?)
        }).unwrap()).await.unwrap();
        assert_eq!(closed, 1);
    }

    #[test]
    fn host_memory_admission_policy_and_missing_metrics() {
        let limits = Limits { critical_kib: 512, heavy_kib: 1024, slots: 1 };
        let sample = |available| Memory::parse(
            &format!("MemAvailable: {available} kB\nSwapFree: 0 kB\n"),
            "some avg10=90.00 avg60=4.00\nfull avg10=0.25 avg60=0.00\n",
        );
        assert_eq!(limits.pressure(sample(511), Work::Light), Some("memory_critical"));
        assert_eq!(limits.pressure(sample(512), Work::Engine), Some("memory_headroom"));
        assert_eq!(limits.pressure(sample(1023), Work::Heavy), Some("memory_headroom"));
        assert_eq!(limits.pressure(sample(1024), Work::Heavy), None);
        assert_eq!(limits.pressure(Memory::parse("", "full avg10=10.00 total=0"), Work::Light), Some("memory_critical"));
        assert_eq!(limits.pressure(Memory::parse("MemAvailable: unknown\n", ""), Work::Heavy), None);
        let swapped = Memory::parse("MemAvailable: 600 kB\nSwapFree: 100 kB\n", "");
        assert_eq!(limits.pressure(swapped, Work::Engine), None);
    }

    #[test]
    fn host_memory_admission_serializes_heavy_commands_and_releases_slots() {
        let limits = Limits { critical_kib: 512, heavy_kib: 1024, slots: 1 };
        let namespace = format!("cortex.test.{}.{}", std::process::id(), crate::native_effects::identity().unwrap());
        let sample = || Memory { available_kib: Some(1024), ..Memory::default() };
        let low = || Memory { available_kib: Some(32), ..Memory::default() };
        assert_eq!(try_admit(low, limits, Work::Heavy, &namespace).unwrap().err(), Some("memory_critical"));
        let permit = try_admit(sample, limits, Work::Heavy, &namespace).unwrap().ok().unwrap();
        assert_eq!(try_admit(sample, limits, Work::Heavy, &namespace).unwrap().err(), Some("heavy_command_slot"));
        assert!(try_admit(sample, limits, Work::Light, &namespace).unwrap().is_ok());
        drop(permit);
        assert!(try_admit(sample, limits, Work::Heavy, &namespace).unwrap().is_ok());
        assert!(Work::command(&["bash".into(), "-lc".into(), "umask 022; timeout 60 ~/.cargo/bin/cargo test -j2".into()]) == Work::Heavy);
        assert!(Work::command(&["sh".into(), "-c".into(), "sleep 1; printf ok".into()]) == Work::Light);
    }
}
