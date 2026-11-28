//! No-model external job waits through the normal Workspace task executor.
use super::{json, Fixture, Store, Value};
use std::{fs, path::Path, time::Duration};

const RUN: &str = "fixture-run";

pub(super) fn prepare(fixture: &Fixture, scenario: &str) {
    let project = fixture.0.join("project");
    if scenario == "external-job-wait-failure" {
        fs::write(
            project.join("external-job.jsonl"),
            format!("{}\n{}\n", job("other", "success"), job(RUN, "running")),
        )
        .unwrap();
    } else {
        fs::write(
            project.join("external-job.json"),
            job(RUN, "running").to_string(),
        )
        .unwrap();
    }
}

fn job(run: &str, status: &str) -> Value {
    json!({"run_id": run, "status": status})
}

fn update(path: &Path, body: &str) {
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, body).unwrap();
    fs::rename(temporary, path).unwrap();
}

fn rows(store: &Store, event: &str) -> Vec<Value> {
    store
        .read(|db| {
            let mut query = db.prepare(
                "SELECT payload_json FROM runtime_events WHERE type=?
                 AND json_extract(payload_json,'$.kind')='external_job' ORDER BY id",
            )?;
            let rows = query
                .query_map([event], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            rows.into_iter()
                .map(|raw| serde_json::from_str(&raw).map_err(Into::into))
                .collect()
        })
        .unwrap()
}

async fn until<T>(note: &str, mut observe: impl FnMut() -> Option<T>) -> T {
    tokio::time::timeout(Duration::from_secs(14), async {
        loop {
            if let Some(observed) = observe() {
                break observed;
            }
            tokio::time::sleep(Duration::from_millis(35)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("external job fixture: {note}"))
}

pub(super) async fn wait_open(store: &Store) -> Value {
    until("no open wait followed by a settled engine turn", || {
        rows(store, "WORKER_WAIT_CHANGED")
            .into_iter()
            .find(|candidate| {
                candidate["status"] == "open"
                    && store
                        .read(|db| {
                            Ok(db.query_row(
                                "SELECT EXISTS(SELECT 1 FROM runtime_events w JOIN runtime_events t
                             ON w.task_id=t.task_id AND t.id>w.id
                             WHERE w.type='WORKER_WAIT_CHANGED' AND t.type='NATIVE_TURN_SETTLED'
                             AND json_extract(w.payload_json,'$.wait_id')=?
                             AND json_extract(t.payload_json,'$.channel_id')=?)",
                                (
                                    candidate["wait_id"].as_str(),
                                    candidate["channel_id"].as_str(),
                                ),
                                |row| row.get(0),
                            )?)
                        })
                        .unwrap()
            })
    })
    .await
}

async fn pending_observation(store: &Store, wait: &Value, reason: &str) {
    until("no exact pending observation", || {
        rows(store, "WORKER_WAIT_CHANGED")
            .into_iter()
            .find(|candidate| {
                candidate["wait_id"] == wait["wait_id"]
                    && candidate["status"] == "open"
                    && candidate["last_observation"]["state"] == "pending"
                    && candidate["last_observation"]["reason"] == reason
            })
    })
    .await;
    assert!(rows(store, "WORKER_CONTINUATION_STARTED").is_empty());
}

pub(super) async fn finish_in_session(fixture: &Fixture, store: &Store, scenario: &str) {
    let wait = wait_open(store).await;
    let project = fixture.0.join("project");
    let file = project.join("external-job.json");
    assert!(!project.join("escaped-while-waiting").exists());
    assert!(rows(store, "WORKER_CONTINUATION_STARTED").is_empty());
    let expected = match scenario {
        "external-job-wait-success" => {
            update(&file, &job(RUN, "success").to_string());
            "success"
        }
        "external-job-wait-failure" => {
            let file = project.join("external-job.jsonl");
            // A torn row that resembles success must never be interpreted as terminal.
            update(
                &file,
                &format!(
                    "{}\n{{\"run_id\":\"fixture-run\",\"status\":\"success\"",
                    job(RUN, "running")
                ),
            );
            pending_observation(store, &wait, "external_job_artifact_partial").await;
            update(
                &file,
                &format!("{}\n{}\n", job(RUN, "running"), job(RUN, "failure")),
            );
            "failure"
        }
        "external-job-wait-error" => {
            let outside = fixture.0.join("outside-terminal.json");
            fs::write(&outside, job(RUN, "success").to_string()).unwrap();
            fs::remove_file(&file).unwrap();
            std::os::unix::fs::symlink(&outside, &file).unwrap();
            "error"
        }
        "external-job-wait-mismatch" => {
            update(&file, &job("other-run", "success").to_string());
            pending_observation(store, &wait, "external_job_artifact_run_not_observed").await;
            update(&file, &job(RUN, "failure").to_string());
            "failure"
        }
        "external-job-wait-deadline" => "deadline",
        _ => panic!("unknown fixture scenario: {scenario}"),
    };
    let delivered = until("no terminal continuation", || {
        rows(store, "WORKER_CONTINUATION_STARTED")
            .into_iter()
            .next()
    })
    .await;
    assert_eq!(delivered["wait_id"], wait["wait_id"]);
    assert_eq!(delivered["channel_id"], wait["channel_id"]);
    assert_eq!(delivered["attempt_id"], wait["attempt_id"]);
    assert_eq!(delivered["engine_session_ref"], wait["engine_session_ref"]);
    assert_eq!(delivered["external_job_outcome"]["state"], expected);
    assert_eq!(delivered["external_job_outcome"]["job"]["run_id"], RUN);
    if scenario == "external-job-wait-error" {
        assert_eq!(
            delivered["external_job_outcome"]["reason"],
            "external_job_artifact_unsafe"
        );
    }
    if scenario == "external-job-wait-deadline" {
        assert_eq!(
            delivered["external_job_outcome"]["reason"],
            "external_job_deadline"
        );
        assert!(
            delivered["external_job_outcome"]["observed_at_ms"]
                .as_i64()
                .unwrap()
                >= wait["deadline_ms"].as_i64().unwrap()
        );
    }
    until("fake peer did not consume the terminal continuation", || {
        matches!(fs::read_to_string(project.join("external-job-fixture.delivery")).as_deref(), Ok(s) if s == expected)
            .then_some(())
    }).await;
    until("continuation did not settle", || {
        rows(store, "WORKER_WAIT_CHANGED")
            .into_iter()
            .find(|candidate| {
                candidate["wait_id"] == wait["wait_id"] && candidate["status"] == "resumed"
            })
    })
    .await;
    // The same terminal observation remains available to future runtime ticks.
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(rows(store, "WORKER_CONTINUATION_STARTED").len(), 1);
    assert!(!project.join("escaped-while-waiting").exists());
    println!("{scenario}: exact {expected} receipt continued the same worker once");
}

pub(super) async fn assert_stopped(fixture: &Fixture, store: &Store, wait: &Value) {
    update(
        &fixture.0.join("project/external-job.json"),
        &job(RUN, "success").to_string(),
    );
    until("stopped wait did not terminally settle", || {
        rows(store, "WORKER_WAIT_CHANGED")
            .into_iter()
            .find(|candidate| {
                candidate["wait_id"] == wait["wait_id"]
                    && matches!(candidate["status"].as_str(), Some("cancelled" | "orphaned"))
            })
    })
    .await;
    // Leave the runtime running past a normal observation period after the
    // external producer has published a terminal report.
    tokio::time::sleep(Duration::from_millis(2250)).await;
    assert_not_delivered(fixture, store, wait);
    println!(
        "external-job-wait-stop: the revoked worker was not resumed after terminal publication"
    );
}

pub(super) async fn assert_restarted(fixture: &Fixture, store: &Store, wait: &Value) {
    let recovered = until("restart did not orphan the exact old external wait", || {
        rows(store, "WORKER_WAIT_CHANGED")
            .into_iter()
            .find(|candidate| {
                candidate["wait_id"] == wait["wait_id"]
                    && candidate["status"] == "orphaned"
                    && candidate["reason"] == "native_session_lost"
            })
    })
    .await;
    for field in [
        "assignment_ref",
        "channel_id",
        "attempt_id",
        "engine_session_ref",
        "job",
    ] {
        assert_eq!(recovered[field], wait[field], "recovery replaced {field}");
    }
    assert!(recovered["external_job_outcome"].is_null());
    assert!(recovered["next_probe_ms"].is_null());
    tokio::time::sleep(Duration::from_millis(2250)).await;
    assert_not_delivered(fixture, store, wait);
}

pub(super) fn assert_not_delivered(fixture: &Fixture, store: &Store, wait: &Value) {
    assert!(
        rows(store, "WORKER_CONTINUATION_STARTED")
            .iter()
            .all(|candidate| {
                candidate["wait_id"] != wait["wait_id"]
                    && (candidate["channel_id"] != wait["channel_id"]
                        || candidate["attempt_id"] != wait["attempt_id"]
                        || candidate["engine_session_ref"] != wait["engine_session_ref"])
            }),
        "the obsolete wait or obsolete engine session received a continuation"
    );
    assert!(!fixture
        .0
        .join("project/external-job-fixture.delivery")
        .exists());
    assert!(!fixture.0.join("project/escaped-while-waiting").exists());
}
