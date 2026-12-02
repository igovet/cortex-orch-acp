//! Admission for runtime-owned launches. A permit is not an OS memory limit.
use cortex_core::{CoreError, CoreResult, channels, lifecycle, ownership, store::executor::StoreExecutor};
use serde_json::json;
use std::{
    fs,
    future::Future,
    io,
    os::linux::net::SocketAddrExt,
    os::unix::net::{SocketAddr, UnixDatagram},
    path::{Component, Path},
    sync::Arc,
    time::Duration,
};

const CGROUP_ROOT: &str = "/sys/fs/cgroup";
const MAX_SLOTS: u8 = 8;

fn pressure_avg10(sample: &str, kind: &str) -> Option<f64> {
    let mut fields = sample.lines().map(str::split_whitespace)
        .find_map(|mut fields| (fields.next()? == kind).then_some(fields))?;
    fields.find_map(|field| field.strip_prefix("avg10="))?
        .parse::<f64>().ok().filter(|value| (0.0..=100.0).contains(value))
}

// None means the hierarchy could not be read. Some(None) means it has no cap.
fn cgroup_memory_kib(stat: &str, root: &Path) -> Option<Option<u64>> {
    let relative = stat.lines().find_map(|line| line.strip_prefix("0::/"))?;
    let relative = Path::new(relative);
    if relative.components().any(|part| !matches!(part, Component::Normal(_))) {
        return None;
    }
    let mut group = root.join(relative);
    if !group.is_dir() {
        return None;
    }
    let mut remaining = None;
    loop {
        let maximum = fs::read_to_string(group.join("memory.max"));
        match maximum {
            Ok(maximum) if maximum.trim() == "max" => {}
            Ok(maximum) => {
                let maximum: u64 = maximum.trim().parse().ok()?;
                let current: u64 = fs::read_to_string(group.join("memory.current")).ok()?.trim().parse().ok()?;
                let inactive_file = fs::read_to_string(group.join("memory.stat")).ok()
                    .and_then(|stats| stats.lines().find_map(|line| line.strip_prefix("inactive_file "))
                        .and_then(|bytes| bytes.trim().parse::<u64>().ok()))
                    .unwrap_or(0);
                let kib = maximum.saturating_sub(current.saturating_sub(inactive_file)) / 1024;
                remaining = Some(remaining.map_or(kib, |earlier: u64| earlier.min(kib)));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
        if group == root {
            break;
        }
        group.pop();
    }
    Some(remaining)
}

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
        Self {
            available_kib: kib("MemAvailable:"),
            swap_free_kib: kib("SwapFree:"),
            full_avg10: pressure_avg10(pressure, "full"),
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Host {
    memory: Memory,
    cpus: usize,
    cpu_pressure: Option<f64>,
}

impl Host {
    fn sample(concurrency: bool) -> Self {
        let mut memory = Memory::parse(
            &fs::read_to_string("/proc/meminfo").unwrap_or_default(),
            &fs::read_to_string("/proc/pressure/memory").unwrap_or_default(),
        );
        let cgroup = fs::read_to_string("/proc/self/cgroup").ok()
            .and_then(|stat| cgroup_memory_kib(&stat, Path::new(CGROUP_ROOT)));
        if let Some(Some(remaining)) = cgroup {
            memory.available_kib = Some(memory.available_kib.map_or(remaining, |host| host.min(remaining)));
        }
        let mut host = Self { memory, ..Self::default() };
        if concurrency && cgroup.is_some() {
            // Linux available_parallelism considers CPU affinity and cgroup quotas.
            host.cpus = std::thread::available_parallelism().map_or(1, usize::from);
            host.cpu_pressure = fs::read_to_string("/proc/pressure/cpu").ok()
                .and_then(|sample| pressure_avg10(&sample, "some"));
        }
        host
    }

    fn parallel_slots(self, reserve_kib: u64, per_slot_kib: u64, cpus_per_slot: usize) -> usize {
        if self.cpu_pressure.is_none_or(|value| value >= 25.0)
            || self.memory.full_avg10.is_none_or(|value| value >= 1.0)
        {
            return 1;
        }
        let Some(available) = self.memory.available_kib else {
            return 1;
        };
        let by_memory = (available.saturating_sub(reserve_kib) / per_slot_kib).clamp(1, 4) as usize;
        by_memory.min((self.cpus / cpus_per_slot).clamp(1, 4))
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
    slots: Option<u8>,
}

impl Limits {
    fn host() -> Self {
        fn number(name: &str, min: u64, max: u64) -> Option<u64> {
            std::env::var(name).ok().and_then(|v| v.parse().ok())
                .filter(|n| (min..=max).contains(n))
        }
        let critical = number("CORTEX_MEMORY_CRITICAL_MIB", 64, 1_048_576).unwrap_or(512);
        let heavy = number("CORTEX_MEMORY_HEAVY_MIB", 64, 1_048_576).unwrap_or(1536);
        Self {
            critical_kib: critical * 1024,
            heavy_kib: heavy.max(critical) * 1024,
            slots: number("CORTEX_HEAVY_COMMAND_LIMIT", 1, MAX_SLOTS.into()).map(|n| n as u8),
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

    fn heavy_slots(self, host: Host) -> u8 {
        const PER_COMMAND_KIB: u64 = 4 * 1024 * 1024;
        self.slots.unwrap_or_else(|| host.parallel_slots(self.heavy_kib, PER_COMMAND_KIB, 4) as u8)
    }
}

/// Budget for independently checked out members of one Automatic sprint.
/// A missing pressure signal leaves a single admission slot. Active members
/// keep running when the budget contracts.
pub(super) fn sprint_task_limit() -> usize {
    sprint_limit(Limits::host(), Host::sample(true))
}

fn sprint_limit(limits: Limits, host: Host) -> usize {
    if limits.pressure(host.memory, Work::Engine).is_some() {
        return 0;
    }
    const PER_TASK_KIB: u64 = 2 * 1024 * 1024;
    host.parallel_slots(limits.heavy_kib, PER_TASK_KIB, 2)
}

/// A Linux abstract socket is a kernel-owned lock, shared by Cortex processes
/// for this UID without touching a project, channel, HOME, or lock file.
/// The kernel releases it when the last descriptor closes.
pub(super) struct Permit {
    _slot: Option<UnixDatagram>,
}

fn bind_slot(namespace: &str, name: &str) -> CoreResult<Option<UnixDatagram>> {
    let address = SocketAddr::from_abstract_name(format!("{namespace}.{name}"))?;
    match UnixDatagram::bind_addr(&address) {
        Ok(socket) => Ok(Some(socket)),
        Err(error) if error.kind() == io::ErrorKind::AddrInUse => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn try_admit(
    source: impl FnOnce() -> Host,
    limits: Limits,
    work: Work,
    namespace: &str,
) -> CoreResult<Result<Permit, &'static str>> {
    if work == Work::Heavy {
        let Some(_decision) = bind_slot(namespace, "command.admission")? else {
            return Ok(Err("heavy_command_slot"));
        };
        // Count occupied slots across the entire range. A running command in
        // a higher slot still counts after the dynamic budget contracts.
        let mut active = 0;
        let mut slot = None;
        for index in 0..MAX_SLOTS {
            match bind_slot(namespace, &format!("command.{index}"))? {
                Some(candidate) if slot.is_none() => slot = Some(candidate),
                Some(_) => {},
                None => active += 1,
            }
        }
        let sample = source();
        if let Some(reason) = limits.pressure(sample.memory, work) {
            return Ok(Err(reason));
        }
        if active >= limits.heavy_slots(sample) {
            return Ok(Err("heavy_command_slot"));
        }
        return Ok(Ok(Permit { _slot: slot }));
    }
    let slot = if work == Work::Engine { bind_slot(namespace, "engine.0")? } else { None };
    if let Some(reason) = limits.pressure(source().memory, work) {
        return Ok(Err(reason));
    }
    if work == Work::Engine && slot.is_none() {
        return Ok(Err("engine_start_slot"));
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

/// One physical shared verifier consumes one heavy slot, regardless of how many
/// independently authorized tasks are attached to it. Its last consumer owns
/// cancellation; no single task can stop another consumer's check.
pub(super) async fn shared_command(mut cancel: tokio::sync::watch::Receiver<bool>) -> CoreResult<Permit> {
    let namespace = admission_namespace();
    let limits = Limits::host();
    loop {
        if *cancel.borrow() { return Err(CoreError::Refused("owner_stopped")); }
        if let Ok(permit) = try_admit(|| Host::sample(limits.slots.is_none()), limits, Work::Heavy, &namespace)? {
            if *cancel.borrow() { return Err(CoreError::Refused("owner_stopped")); }
            return Ok(permit);
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(250)) => {},
            changed = cancel.changed() => { if changed.is_err() { return Err(CoreError::Refused("owner_stopped")); } }
        }
    }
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
        try_admit(|| Host::sample(work == Work::Heavy && limits.slots.is_none()), limits, work, &namespace)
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

/// Background fetch is optional: never queue while the host is under pressure.
pub(super) fn background_fetch() -> Option<Permit> {
    let limits = Limits::host();
    try_admit(|| Host::sample(limits.slots.is_none()), limits, Work::Heavy, &admission_namespace())
        .ok()
        .and_then(Result::ok)
}

pub(super) fn auxiliary_engine() -> Result<Permit, &'static str> {
    let namespace = admission_namespace();
    try_admit(|| Host::sample(false), Limits::host(), Work::Engine, &namespace)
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
            let limits = Limits { critical_kib: 512, heavy_kib: 1024, slots: Some(1) };
            wait_for_admission(&store, "t", None, owner.epoch, || async { Ok(()) }, || {
                try_admit(|| Host { memory: Memory { available_kib: Some(memory.load(Ordering::Acquire)), ..Memory::default() }, ..Host::default() },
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
    fn isolated_sprint_budget_counts_cpu_memory_and_pressure() {
        let limits = Limits { critical_kib: 512 * 1024, heavy_kib: 1536 * 1024, slots: None };
        assert_eq!(sprint_limit(limits, sample(16, 0.0, 16, Some(0.0))), 4);
        assert_eq!(sprint_limit(limits, sample(16, 0.0, 4, Some(0.0))), 2);
        assert_eq!(sprint_limit(limits, sample(5, 0.0, 16, Some(0.0))), 1);
        assert_eq!(sprint_limit(limits, sample(16, 1.0, 16, Some(0.0))), 1);
        assert_eq!(sprint_limit(limits, sample(16, 0.0, 16, Some(30.0))), 1);
        assert_eq!(sprint_limit(limits, sample(16, 0.0, 16, None)), 1);
        assert_eq!(sprint_limit(limits, sample(1, 0.0, 16, Some(0.0))), 0);
    }

    fn sample(gib: u64, full_avg10: f64, cpus: usize, cpu_pressure: Option<f64>) -> Host {
        Host {
            memory: Memory {
                available_kib: Some(gib * 1024 * 1024),
                swap_free_kib: Some(0),
                full_avg10: Some(full_avg10),
            },
            cpus,
            cpu_pressure,
        }
    }

    #[test]
    fn heavy_slot_budget_follows_headroom_pressure_and_explicit_limit() {
        let limits = Limits { critical_kib: 512 * 1024, heavy_kib: 1536 * 1024, slots: None };
        assert_eq!(limits.heavy_slots(sample(64, 0.0, 32, Some(0.0))), 4);
        assert_eq!(limits.heavy_slots(sample(16, 0.0, 8, Some(0.0))), 2);
        assert_eq!(limits.heavy_slots(sample(9, 0.0, 32, Some(0.0))), 1);
        assert_eq!(limits.heavy_slots(sample(64, 1.0, 32, Some(0.0))), 1);
        assert_eq!(limits.heavy_slots(sample(64, 0.0, 32, Some(25.0))), 1);
        assert_eq!(limits.heavy_slots(sample(64, 0.0, 32, None)), 1);
        assert_eq!(limits.heavy_slots(Host::default()), 1);
        assert_eq!(Limits { slots: Some(7), ..limits }.heavy_slots(Host::default()), 7);
    }

    #[test]
    fn heavy_commands_share_capacity_across_budget_contraction() {
        let limits = Limits { critical_kib: 512 * 1024, heavy_kib: 1536 * 1024, slots: None };
        let namespace = format!("cortex.test.{}.{}", std::process::id(), crate::native_effects::identity().unwrap());
        let ample = || sample(16, 0.0, 8, Some(0.0));
        let constrained = || sample(3, 0.0, 8, Some(0.0));
        let acquire = |sample: fn() -> Host| try_admit(sample, limits, Work::Heavy, &namespace).unwrap();
        let first = acquire(ample).ok().unwrap();
        let second = acquire(ample).ok().unwrap();
        assert_eq!(acquire(ample).err(), Some("heavy_command_slot"));
        drop(first);
        assert_eq!(acquire(constrained).err(), Some("heavy_command_slot"));
        drop(second);
        assert!(acquire(constrained).is_ok());
    }

    #[test]
    fn cgroup_memory_uses_the_tightest_ancestor_and_reclaimable_cache() {
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let identity = crate::native_effects::identity().unwrap();
        let fixture = Fixture(std::env::temp_dir().join(format!("cortex-cgroup-{identity}")));
        let root = &fixture.0;
        fs::create_dir_all(root.join("parent/child")).unwrap();
        fs::write(root.join("memory.max"), 8192.to_string()).unwrap();
        fs::write(root.join("memory.current"), 4096.to_string()).unwrap();
        fs::write(root.join("parent/memory.max"), 8192.to_string()).unwrap();
        fs::write(root.join("parent/memory.current"), 7168.to_string()).unwrap();
        fs::write(root.join("parent/memory.stat"), "inactive_file 1024\n").unwrap();
        fs::write(root.join("parent/child/memory.max"), "max\n").unwrap();
        assert_eq!(cgroup_memory_kib("0::/parent/child\n", root), Some(Some(2)));
        assert_eq!(cgroup_memory_kib("0::/\n", root), Some(Some(4)));
        assert_eq!(cgroup_memory_kib("0::/absent\n", root), None);
        assert_eq!(cgroup_memory_kib("0::/parent/../child\n", root), None);
    }

    #[test]
    fn host_memory_admission_policy_and_missing_metrics() {
        let limits = Limits { critical_kib: 512, heavy_kib: 1024, slots: Some(1) };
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
        let limits = Limits { critical_kib: 512, heavy_kib: 1024, slots: Some(1) };
        let namespace = format!("cortex.test.{}.{}", std::process::id(), crate::native_effects::identity().unwrap());
        let sample = || Host { memory: Memory { available_kib: Some(1024), ..Memory::default() }, ..Host::default() };
        let low = || Host { memory: Memory { available_kib: Some(32), ..Memory::default() }, ..Host::default() };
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
