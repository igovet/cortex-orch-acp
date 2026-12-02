//! Project Git snapshots through the workspace service, with disposable local checkouts.
use serde_json::{json, Value};
use std::{
    fs::{self, DirBuilder},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};
use workspace_service::{Config, LaunchSpec, Service};

struct Fixture {
    base: PathBuf,
    root: PathBuf,
    service: Arc<Service>,
}

impl Fixture {
    async fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = std::env::temp_dir().join(format!(
            "cw-git-snapshot-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        DirBuilder::new().mode(0o700).create(&base).unwrap();
        let base = base.canonicalize().unwrap();
        let root = base.join("project");
        fs::create_dir(&root).unwrap();
        let service = Service::bind(Config {
            runtime_dir: base.join("runtime"),
            state_dir: base.join("state"),
            allowed_root: base.clone(),
            launch: LaunchSpec::bare(),
            request_timeout: Duration::from_secs(30),
            shutdown_timeout: Duration::from_millis(100),
            event_capacity: 16,
        })
        .await
        .unwrap();
        Self { base, root, service }
    }

    fn git(&self, args: &[&str]) {
        let output = Command::new("git")
            .args(args)
            .current_dir(&self.root)
            .env("HOME", &self.base)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .unwrap();
        assert!(output.status.success(), "Fixture Git failed: {args:?}: {:?}", output.status);
    }

    fn init(&self) {
        self.git(&["init", "-b", "main"]);
        self.git(&["config", "user.name", "Fixture"]);
        self.git(&["config", "user.email", "fixture@example.invalid"]);
        fs::write(self.root.join("base.txt"), "base\n").unwrap();
        self.git(&["add", "base.txt"]);
        self.git(&["commit", "-m", "Initial commit"]);
    }

    async fn register(&self, root: &Path) -> String {
        self.service.register(root, "Snapshot fixture").await.unwrap()["projectId"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    async fn call(&self, id: &str, op: &str, params: Value) -> Value {
        let call = serde_json::from_value(json!({"op":op,"projectId":id,"params":params})).unwrap();
        self.service.machine(call).await.unwrap()
    }

    async fn snapshot(&self, id: &str) -> Value {
        let reply = self.call(id, "repo.snapshot", json!({})).await;
        assert_eq!(reply["ok"], true, "{reply}");
        reply["result"].clone()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

#[tokio::test]
async fn sync_fetches_through_machine_and_preserves_a_conflict_until_abort() {
    let f = Fixture::new().await;
    f.init();
    let bare = f.base.join("origin.git");
    let other = f.base.join("other");
    let bare = bare.to_str().unwrap();
    let other = other.to_str().unwrap();
    f.git(&["init", "--bare", "-b", "main", bare]);
    f.git(&["remote", "add", "origin", bare]);
    f.git(&["push", "-u", "origin", "main"]);
    f.git(&["clone", bare, other]);
    f.git(&["-C", other, "config", "user.name", "Fixture"]);
    f.git(&["-C", other, "config", "user.email", "fixture@example.invalid"]);
    let publish = |body: &str| {
        fs::write(Path::new(other).join("base.txt"), body).unwrap();
        f.git(&["-C", other, "commit", "-am", "Remote update"]);
        f.git(&["-C", other, "push"]);
    };
    let id = f.register(&f.root).await;
    assert_eq!(f.snapshot(&id).await["checkouts"][0]["behind"], 0);
    publish("first upstream change\n");
    let fetch = f.call(&id, "git", json!({"action":"fetch_background"})).await;
    assert_eq!(fetch["result"]["fetched"], true, "{fetch}");
    let snapshot = f.snapshot(&id).await;
    assert_eq!(snapshot["checkouts"][0]["behind"], 1);
    assert_eq!(snapshot["checkouts"][0]["incoming"][0]["subject"], "Remote update");
    let pull = || f.call(&id, "git", json!({"action":"pull","mode":"merge"}));
    assert_eq!(pull().await["ok"], true);
    assert_eq!(fs::read_to_string(f.root.join("base.txt")).unwrap(), "first upstream change\n");
    assert_eq!(f.snapshot(&id).await["checkouts"][0]["behind"], 0);

    fs::write(f.root.join("base.txt"), "local change\n").unwrap();
    f.git(&["commit", "-am", "Local update"]);
    publish("conflicting upstream change\n");
    let conflict = pull().await;
    assert_eq!(conflict["code"], "pull_conflict", "{conflict}");
    let snapshot = f.snapshot(&id).await;
    assert_eq!(snapshot["checkouts"][0]["operation"]["conflicts"], json!(["base.txt"]));
    let abort = f.call(&id, "git", json!({"action":"pull_abort","confirmed":true})).await;
    assert_eq!(abort["ok"], true, "{abort}");
    assert!(f.snapshot(&id).await["checkouts"][0]["operation"].is_null());
    assert_eq!(fs::read_to_string(f.root.join("base.txt")).unwrap(), "local change\n");
    f.service.stop().await.unwrap();
}

#[tokio::test]
async fn large_dirty_checkout_still_reports_branch_files_and_history() {
    let f = Fixture::new().await;
    f.init();
    for n in 0..115 {
        fs::write(f.root.join(format!("tracked-{n:03}.txt")), "before\n").unwrap();
    }
    f.git(&["add", "."]);
    f.git(&["commit", "-m", "Tracked fixture files"]);
    for n in 0..115 {
        fs::write(f.root.join(format!("tracked-{n:03}.txt")), "after\n".repeat(900)).unwrap();
    }
    for n in 0..12 {
        fs::write(f.root.join(format!("local-{n:03}.txt")), "untracked\n").unwrap();
    }
    let id = f.register(&f.root).await;
    let snapshot = f.snapshot(&id).await;
    assert_eq!(snapshot["hasGit"], true);
    assert_eq!(snapshot["openBranch"], "main");
    assert_eq!(snapshot["checkouts"][0]["files"].as_array().unwrap().len(), 127);
    assert_eq!(snapshot["commits"].as_array().unwrap().len(), 2);
    f.service.stop().await.unwrap();
}

#[tokio::test]
async fn snapshot_distinguishes_plain_folder_from_failed_probe_and_recovers() {
    let f = Fixture::new().await;
    let id = f.register(&f.root).await;
    assert_eq!(f.snapshot(&id).await["hasGit"], false);
    f.init();
    let index = f.root.join(".git/index");
    let good_index = fs::read(&index).unwrap();
    fs::write(&index, "private fixture contents, not a Git index\n").unwrap();
    let failed = f.call(&id, "repo.snapshot", json!({})).await;
    assert_eq!(failed["ok"], false, "{failed}");
    assert_eq!(failed["code"], "git_failed", "{failed}");
    assert!(!failed.to_string().contains("private fixture contents"));

    fs::write(index, good_index).unwrap();
    let recovered = f.snapshot(&id).await;
    assert_eq!(recovered["hasGit"], true);
    assert_eq!(recovered["openBranch"], "main");
    f.service.stop().await.unwrap();
}

#[tokio::test]
async fn registered_linked_worktree_is_the_project_checkout_in_snapshot_and_file_reads() {
    let f = Fixture::new().await;
    f.init();
    let linked = f.base.join("linked");
    f.git(&["worktree", "add", "-b", "linked", linked.to_str().unwrap()]);
    fs::write(linked.join("base.txt"), "only in linked checkout\n").unwrap();
    let id = f.register(&linked).await;
    let snapshot = f.snapshot(&id).await;
    assert_eq!(snapshot["hasGit"], true);
    assert_eq!(snapshot["openBranch"], "linked");
    let checkout = &snapshot["checkouts"][0];
    assert_eq!(checkout["id"], format!("{id}:main"));
    assert_eq!(checkout["path"], linked.to_str().unwrap());
    assert_eq!(checkout["branch"], "linked");
    assert_eq!(checkout["files"][0]["path"], "base.txt");
    let read = f.call(&id, "repo.file", json!({"checkoutId":format!("{id}:main"),"file":"base.txt"})).await;
    assert_eq!(read["ok"], true, "{read}");
    assert_eq!(read["result"]["text"], "only in linked checkout\n");
    f.service.stop().await.unwrap();
}
