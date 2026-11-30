use super::*;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

struct Fixture {
    root: PathBuf,
    config: crate::Config,
}
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "cw-review-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let mut launch = crate::LaunchSpec::bare();
        launch.dev_config = Some(root.join("config"));
        let config = crate::Config {
            runtime_dir: root.join("run"),
            state_dir: root.join("workspace"),
            allowed_root: root.clone(),
            launch,
            request_timeout: Duration::from_secs(5),
            shutdown_timeout: Duration::from_millis(100),
            event_capacity: 16,
        };
        Self { root, config }
    }
    fn folder(&self) -> PathBuf {
        self.root.join("config/cortex")
    }
    fn put(&self, file: &str, body: &[u8]) {
        crate::local::private_tree(&self.folder()).unwrap();
        let path = self.folder().join(file);
        fs::write(&path, body).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    fn json(&self, file: &str) -> Value {
        serde_json::from_slice(&fs::read(self.folder().join(file)).unwrap()).unwrap()
    }
    /// Both files exactly as the shipped preset writes them, then edited.
    fn install(&self, edit: impl FnOnce(&mut Value, &mut Value)) {
        let [routing, defaults] = preset::payloads().unwrap();
        let mut routing: Value = serde_json::from_slice(&routing).unwrap();
        let mut defaults: Value = serde_json::from_slice(&defaults).unwrap();
        edit(&mut routing, &mut defaults);
        self.put("routing.json", serde_json::to_string_pretty(&routing).unwrap().as_bytes());
        self.put("defaults.json", serde_json::to_string_pretty(&defaults).unwrap().as_bytes());
    }
    fn review(&self) -> Value {
        review(&self.config).unwrap()
    }
    fn take(&self, ids: &[&str], view: &Value) -> Result<Value> {
        let params = json!({"ids":ids,"shippedRevision":view["shippedRevision"],"revisions":view["revisions"]});
        apply_with(&self.config, &params, || Ok("T".into()), write::replace)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
fn ids(view: &Value) -> Vec<String> {
    view["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn files_equal_to_the_shipped_preset_have_nothing_to_review() {
    let f = Fixture::new();
    f.install(|_, _| {});
    let view = f.review();
    assert_eq!(view["state"], "none");
    assert_eq!(view["total"], 0);
}

#[test]
fn startup_baseline_marks_a_later_preset_as_an_update_without_writing_settings() {
    let f = Fixture::new();
    let [routing, defaults] = preset::payloads().unwrap();
    f.put("routing.json", &routing);
    f.put("defaults.json", &defaults);
    let baseline = crate::native_runtime::bundled_preset_baseline().unwrap();
    f.put(RECORD, &baseline);
    let original = f.review();
    assert_eq!(original["state"], "none");
    assert_eq!(f.json(RECORD)["baseline"], original["shippedRevision"]);
    assert!(f.json(RECORD)["reviewed"].is_null());

    let mut later_defaults = parse(&defaults).unwrap();
    later_defaults["defaults"]["language"] = json!("en");
    let later = [routing.clone(), serde_json::to_vec_pretty(&later_defaults).unwrap()];
    let view = review_with_payloads(&f.config, &later).unwrap();
    assert_ne!(view["shippedRevision"], original["shippedRevision"]);
    assert_eq!(view["state"], "review");
    assert_eq!(ids(&view), vec!["defaults:/defaults/language"]);
    assert_eq!(view["entries"][0]["yours"], "null");
    assert_eq!(view["entries"][0]["shipped"], "\"en\"");
    for (file, expected) in [("routing.json", routing), ("defaults.json", defaults), (RECORD, baseline)] {
        assert_eq!(fs::read(f.folder().join(file)).unwrap(), expected);
    }
}

#[test]
fn long_values_are_displayed_in_full() {
    let f = Fixture::new();
    let models = json!((0..100).map(|i| format!("custom-model-{i}")).collect::<Vec<_>>());
    f.install(|routing, _| routing["enabled"]["claude-agent-acp"] = models.clone());
    let review = f.review();
    assert_eq!(review["state"], "comparison");
    let entries = review["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    let value = models.to_string();
    assert!(value.len() > 400);
    assert_eq!(entries[0]["yours"], value);
    assert_eq!(entries[0]["truncated"], false);
}

#[test]
fn an_over_budget_review_never_offers_or_applies_a_partial_diff() {
    let f = Fixture::new();
    f.install(|_, defaults| defaults["defaults"]["language"] = json!("x".repeat(REVIEW_BYTES + 1)));
    let review = f.review();
    assert_eq!(review["state"], "none");
    assert_eq!(review["entries"], json!([]));
    assert_eq!(review["total"], 1);
    assert!(review["problem"].as_str().unwrap().contains("too large"));
    let before = f.json("defaults.json");
    assert_eq!(
        f.take(&["defaults:/defaults/language"], &review).unwrap_err().code,
        "preset_review_too_large"
    );
    assert_eq!(f.json("defaults.json"), before);
}

#[test]
fn absent_or_unreadable_files_are_not_a_review() {
    let f = Fixture::new();
    assert_eq!(f.review()["state"], "none");
    f.install(|_, _| {});
    f.put("defaults.json", b"not json");
    let view = f.review();
    assert_eq!(view["state"], "none");
    assert_eq!(view["total"], 0);
}

#[test]
fn language_and_missing_fields_are_listed_as_exact_differences() {
    let f = Fixture::new();
    f.install(|routing, defaults| {
        routing["enabled"]["claude-agent-acp"] = json!(["opus"]);
        defaults["defaults"]["language"] = json!("ru");
        defaults["defaults"].as_object_mut().unwrap().remove("coordinator");
        // Fields only the owner has are never listed.
        defaults["defaults"]["extra"] = json!(true);
    });
    let view = f.review();
    assert_eq!(view["state"], "comparison");
    let mut found = ids(&view);
    found.sort();
    assert_eq!(
        found,
        vec![
            "defaults:/defaults/coordinator",
            "defaults:/defaults/language",
            "routing:/enabled/claude-agent-acp"
        ]
    );
    let by = |id: &str| view["entries"].as_array().unwrap().iter().find(|e| e["id"] == id).unwrap().clone();
    assert_eq!(by("defaults:/defaults/language")["kind"], "changed");
    assert_eq!(by("defaults:/defaults/language")["yours"], "\"ru\"");
    assert_eq!(by("defaults:/defaults/language")["shipped"], "null");
    assert_eq!(by("defaults:/defaults/coordinator")["kind"], "added");
    assert!(by("defaults:/defaults/coordinator")["yours"].is_null());
    assert_eq!(by("routing:/enabled/claude-agent-acp")["file"], "routing.json");
}

#[test]
fn taking_one_difference_changes_only_that_field_and_keeps_a_backup() {
    let f = Fixture::new();
    f.install(|routing, defaults| {
        routing["enabled"]["claude-agent-acp"] = json!(["opus"]);
        defaults["defaults"]["language"] = json!("ru");
        defaults["defaults"]["extra"] = json!(true);
    });
    let view = f.review();
    let before_routing = f.json("routing.json");
    let reply = f.take(&["defaults:/defaults/language"], &view).unwrap();
    assert_eq!(reply["applied"], 1);
    assert_eq!(reply["remaining"], 1);
    let defaults = f.json("defaults.json");
    assert!(defaults["defaults"]["language"].is_null());
    assert_eq!(defaults["defaults"]["extra"], true);
    assert_eq!(f.json("routing.json"), before_routing);
    let backup = f.folder().join("defaults.json.cortex-backup-T");
    assert_eq!(serde_json::from_slice::<Value>(&fs::read(backup).unwrap()).unwrap()["defaults"]["language"], "ru");
    assert!(!f.folder().join("routing.json.cortex-backup-T").exists());
    // One difference remains and the shipped preset is not yet reviewed.
    let again = f.review();
    assert_eq!(again["state"], "comparison");
    assert_eq!(ids(&again), vec!["routing:/enabled/claude-agent-acp"]);
}

#[test]
fn dismissing_hides_the_prompt_until_the_shipped_preset_changes() {
    let f = Fixture::new();
    f.install(|_, defaults| defaults["defaults"]["language"] = json!("ru"));
    let before = f.review();
    assert_eq!(before["state"], "comparison");
    dismiss(&f.config, &before).unwrap();
    let view = f.review();
    assert_eq!(view["state"], "reviewed");
    assert_eq!(view["total"], 1);
    // Dismissal never touches the settings.
    assert_eq!(f.json("defaults.json")["defaults"]["language"], "ru");
    // A different shipped revision asks again.
    f.put(RECORD, br#"{"reviewed":"sha256:older"}"#);
    assert_eq!(f.review()["state"], "review");
}

#[test]
fn taking_every_difference_counts_as_reviewed() {
    let f = Fixture::new();
    f.install(|routing, defaults| {
        routing["enabled"]["claude-agent-acp"] = json!(["opus"]);
        defaults["defaults"]["language"] = json!("ru");
    });
    let view = f.review();
    let all = ids(&view);
    let all: Vec<&str> = all.iter().map(String::as_str).collect();
    let reply = f.take(&all, &view).unwrap();
    assert_eq!(reply["applied"], 2);
    assert_eq!(reply["remaining"], 0);
    assert_eq!(f.review()["state"], "none");
    let [routing, defaults] = preset::payloads().unwrap();
    assert_eq!(f.json("routing.json"), serde_json::from_slice::<Value>(&routing).unwrap());
    assert_eq!(f.json("defaults.json"), serde_json::from_slice::<Value>(&defaults).unwrap());
    assert!(f.folder().join(RECORD).exists());
}

#[test]
fn stale_revisions_unknown_ids_and_empty_selections_change_nothing() {
    let f = Fixture::new();
    f.install(|_, defaults| defaults["defaults"]["language"] = json!("ru"));
    let view = f.review();
    let bytes = fs::read(f.folder().join("defaults.json")).unwrap();
    // Edited elsewhere after the read.
    f.put("defaults.json", &[bytes.as_slice(), b"\n"].concat());
    let error = f.take(&["defaults:/defaults/language"], &view).unwrap_err();
    assert_eq!(error.code, "revision_conflict");
    let fresh = f.review();
    let error = f.take(&[], &fresh).unwrap_err();
    assert_eq!(error.code, "invalid_preset_selection");
    // An id that is no longer a difference is skipped, not applied.
    let reply = f.take(&["routing:/enabled/missing"], &fresh).unwrap();
    assert_eq!(reply["applied"], 0);
    assert_eq!(reply["skipped"], json!(["routing:/enabled/missing"]));
    assert_eq!(f.json("defaults.json")["defaults"]["language"], "ru");
}

#[test]
fn apply_and_reset_record_the_shipped_baseline_without_claiming_an_update() {
    let f = Fixture::new();
    super::super::apply::apply(&f.config).unwrap();
    assert_eq!(f.json(RECORD)["baseline"], f.review()["shippedRevision"]);
    f.install(|_, defaults| defaults["defaults"]["language"] = json!("ru"));
    assert_eq!(f.review()["state"], "comparison");
    f.put(RECORD, br#"{"baseline":"sha256:older"}"#);
    assert_eq!(f.review()["state"], "review");
    preset::reset(&f.config, &json!({"confirm":true})).unwrap();
    assert_eq!(f.json(RECORD)["baseline"], f.review()["shippedRevision"]);
    f.install(|_, defaults| defaults["defaults"]["language"] = json!("ru"));
    assert_eq!(f.review()["state"], "comparison");
}

#[test]
fn stale_shipped_and_owner_revisions_refuse_before_taking_or_dismissing() {
    let f = Fixture::new();
    f.install(|_, defaults| defaults["defaults"]["language"] = json!("ru"));
    let mut view = f.review();
    view["shippedRevision"] = json!("sha256:older");
    assert_eq!(f.take(&["defaults:/defaults/language"], &view).unwrap_err().code, "revision_conflict");
    assert_eq!(dismiss(&f.config, &view).unwrap_err().code, "revision_conflict");
    let view = f.review();
    f.install(|_, defaults| defaults["defaults"]["language"] = json!("en"));
    assert_eq!(dismiss(&f.config, &view).unwrap_err().code, "revision_conflict");
    assert!(!f.folder().join(RECORD).exists());
    assert!(!f.folder().join("defaults.json.cortex-backup-T").exists());
    assert_eq!(f.json("defaults.json")["defaults"]["language"], "en");
}

#[test]
fn a_selection_that_would_break_the_settings_is_refused() {
    let f = Fixture::new();
    // Taking the version alone leaves the file invalid in another way.
    f.install(|routing, _| {
        routing["model_policy_version"] = json!(1);
        routing["providers"] = json!("broken");
    });
    let view = f.review();
    let error = f.take(&["routing:/model_policy_version"], &view).unwrap_err();
    assert_eq!(error.code, "preset_difference_invalid");
}
