use super::*;
use serde_json::json;
use std::cell::RefCell;
use std::collections::VecDeque;

const COMMIT: &str = "0123456789012345678901234567890123456789";
const DIGEST: &str = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";
const ROOT: &str = "repos/example/project";
const WORKFLOW: &str = ".github/workflows/ci.yml";
const REF: &str = "refs/heads/main";
const LIST: &str = "/actions/workflows/2/runs?head_sha=0123456789012345678901234567890123456789&event=push&per_page=100";

struct Fixture(RefCell<VecDeque<(String, Value)>>);

impl ReadApi for Fixture {
    async fn get(&self, endpoint: &str) -> Result<Value, ObserveFailure> {
        let (expected, body) = self
            .0
            .borrow_mut()
            .pop_front()
            .expect("unexpected API request");
        assert_eq!(endpoint, expected);
        Ok(body)
    }
}

fn repo() -> Repository {
    Repository::from_origin("https://github.com/Example/Project.git").unwrap()
}

fn request(artifact: bool) -> Request {
    Request {
        repository_id: 1,
        workflow: Workflow {
            id: 2,
            path: WORKFLOW.into(),
        },
        reference: REF.into(),
        commit: COMMIT.into(),
        job: "Checks (linux)".into(),
        artifact: artifact.then(|| "build-linux".into()),
    }
}

fn run(attempt: u64) -> Value {
    json!({
        "repository":{"id":1}, "head_repository":{"id":1}, "id":3,
        "workflow_id":2, "run_attempt":attempt, "event":"push",
        "path":format!("{WORKFLOW}@{REF}"), "head_sha":COMMIT, "head_branch":"main",
        "status":"completed", "conclusion":"success"
    })
}

fn job() -> Value {
    json!({
        "name":"Checks (linux)", "run_id":3, "id":4, "head_sha":COMMIT,
        "status":"completed", "conclusion":"success"
    })
}

fn artifact() -> Value {
    json!({
        "name":"build-linux", "id":5, "expired":false,
        "size_in_bytes":2000, "digest":format!("sha256:{DIGEST}"),
        "workflow_run":{"id":3, "repository_id":1, "head_repository_id":1, "head_sha":COMMIT}
    })
}

fn pages(key: &str, entries: Vec<Value>) -> Value {
    json!({ "total_count":entries.len(), (key):entries })
}

fn fixture(attempt: u64, with_artifact: bool) -> Vec<(String, Value)> {
    let mut items = vec![
        (String::new(), json!({"id":1,"full_name":"Example/Project"})),
        (
            "/actions/workflows/2".into(),
            json!({"id":2,"path":WORKFLOW,"state":"active"}),
        ),
        (LIST.into(), pages("workflow_runs", vec![run(attempt)])),
        (format!("/actions/runs/3/attempts/{attempt}"), run(attempt)),
        (
            format!("/actions/runs/3/attempts/{attempt}/jobs?per_page=100"),
            pages("jobs", vec![job()]),
        ),
    ];
    if with_artifact {
        items.push((
            "/actions/runs/3/artifacts?per_page=100".into(),
            pages("artifacts", vec![artifact()]),
        ));
    }
    items.extend([
        ("/actions/runs/3".into(), run(attempt)),
        (LIST.into(), pages("workflow_runs", vec![run(attempt)])),
        (
            "/git/ref/heads/main".into(),
            json!({"ref":REF, "object":{"type":"commit", "sha":COMMIT}}),
        ),
        (String::new(), json!({"id":1,"full_name":"Example/Project"})),
    ]);
    items
}

fn transport(items: Vec<(String, Value)>) -> Fixture {
    Fixture(RefCell::new(
        items
            .into_iter()
            .map(|(path, body)| (format!("{ROOT}{path}"), body))
            .collect(),
    ))
}

#[tokio::test]
async fn confirms_exact_run_attempt_job_and_actions_archive_metadata() {
    let api = transport(fixture(1, true));
    assert_eq!(
        repo().observe_using(&api, &request(true)).await,
        Ok(Observation {
            run_id: 3,
            attempt: 1,
            job: String::from("Checks (linux)"),
            job_id: 4,
            artifact: Some(ObservedArtifact {
                id: 5,
                name: String::from("build-linux"),
                actions_archive_sha256: DIGEST.into(),
            }),
        })
    );
    assert!(api.0.borrow().is_empty());
}

#[tokio::test]
async fn checks_reruns_without_reusing_other_attempt_artifacts_or_jobs() {
    let valid = repo()
        .observe_using(&transport(fixture(2, false)), &request(false))
        .await
        .unwrap();
    assert_eq!(valid.attempt, 2);
    assert_eq!(
        repo()
            .observe_using(&transport(fixture(2, true)), &request(true))
            .await,
        Err(ObserveFailure::ArtifactAttemptUnobservable)
    );
    let mut stale_job = fixture(2, false);
    stale_job[4].1["jobs"][0]["run_attempt"] = json!(1);
    assert_eq!(
        repo()
            .observe_using(&transport(stale_job), &request(false))
            .await,
        Err(ObserveFailure::Stale)
    );

    let mut rerunning = fixture(1, false);
    rerunning[5].1 = run(2);
    assert_eq!(
        repo()
            .observe_using(&transport(rerunning), &request(false))
            .await,
        Err(ObserveFailure::Stale)
    );
}

#[tokio::test]
async fn rejects_red_pending_stale_missing_ambiguous_or_truncated_evidence() {
    for (index, field, value, failure) in [
        (
            2,
            "/workflow_runs/0/conclusion",
            json!("failure"),
            ObserveFailure::Unsuccessful,
        ),
        (3, "/status", json!("queued"), ObserveFailure::Pending),
        (3, "/run_attempt", json!(2), ObserveFailure::Stale),
        (
            4,
            "/jobs/0/conclusion",
            json!("failure"),
            ObserveFailure::Unsuccessful,
        ),
        (
            4,
            "/jobs/0/head_sha",
            json!("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
            ObserveFailure::Stale,
        ),
        (4, "/jobs/0/run_id", json!(99), ObserveFailure::Stale),
        (
            4,
            "/jobs/0/name",
            json!("Different job"),
            ObserveFailure::Missing,
        ),
        (4, "/jobs", json!([job(), job()]), ObserveFailure::Ambiguous),
        (4, "/total_count", json!(102), ObserveFailure::Incomplete),
        (
            5,
            "/artifact",
            json!(false),
            ObserveFailure::ArtifactDigestUnobservable,
        ),
        (
            5,
            "/artifacts/0/digest",
            Value::Null,
            ObserveFailure::ArtifactDigestUnobservable,
        ),
        (
            5,
            "/artifacts/0/expired",
            json!(true),
            ObserveFailure::ArtifactDigestUnobservable,
        ),
        (
            5,
            "/artifacts/0/workflow_run/id",
            json!(9),
            ObserveFailure::Stale,
        ),
        (6, "/head_repository/id", json!(99), ObserveFailure::Stale),
        (
            7,
            "/workflow_runs",
            json!([run(1), run(1)]),
            ObserveFailure::Ambiguous,
        ),
        (
            8,
            "/object/sha",
            json!("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
            ObserveFailure::Stale,
        ),
    ] {
        let mut cases = fixture(1, true);
        if field == "/artifact" {
            cases[5].1["artifacts"][0]["size_in_bytes"] = json!(0);
        } else {
            *cases[index].1.pointer_mut(field).unwrap() = value;
        }
        if field == "/jobs" || field == "/workflow_runs" {
            cases[index].1["total_count"] = json!(2);
        }
        assert_eq!(
            repo()
                .observe_using(&transport(cases), &request(true))
                .await,
            Err(failure),
            "{field}"
        );
    }
}

#[tokio::test]
async fn requires_a_fully_qualified_run_reference_and_current_exact_ref() {
    let mut abbreviated = fixture(1, false);
    abbreviated[2].1["workflow_runs"][0]["path"] = json!(format!("{WORKFLOW}@main"));
    assert_eq!(
        repo()
            .observe_using(&transport(abbreviated), &request(false))
            .await,
        Err(ObserveFailure::ReferenceUnobservable)
    );

    let mut tag_collision = fixture(1, false);
    tag_collision[2].1["workflow_runs"][0]["path"] = json!(format!("{WORKFLOW}@refs/tags/main"));
    assert_eq!(
        repo()
            .observe_using(&transport(tag_collision), &request(false))
            .await,
        Err(ObserveFailure::Stale)
    );
}

#[test]
fn binds_one_credential_free_github_origin_and_rejects_unsafe_input() {
    assert_eq!(
        repo(),
        Repository::from_origin("git@github.com:example/project.git\n").unwrap()
    );
    assert_eq!(
        repo(),
        Repository::from_origin("ssh://git@github.com/example/project").unwrap()
    );
    for invalid in [
        "https://login@github.com/example/project",
        "https://github.com.company.com/example/project",
        "git@github.com:example/project\ngit@github.com:other/project",
        "git@github.com:example/project?x",
        "https://github.com/example/%2F",
    ] {
        assert!(Repository::from_origin(invalid).is_none(), "{invalid}");
    }
    for invalid in [
        "refs/heads/main?x",
        "refs/heads/../../x",
        "refs/pull/1/merge",
    ] {
        assert!(exact_ref(invalid).is_none());
    }
    assert!(workflow_file(".github/workflows/folder/ci.yaml").is_none());
}

// Exercises the CLI boundary without authentication, networking, or a production repo.
#[tokio::test]
async fn gh_transport_uses_only_the_explicit_read_and_rejects_incomplete_output() {
    use std::os::unix::fs::PermissionsExt;
    let root =
        std::env::temp_dir().join(format!("cortex-release-gh-fixture-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let script = root.join("gh");
    std::fs::write(
        &script,
        r#"#!/bin/sh
[ "$#" = 10 ] && [ "$1" = api ] && [ "$2" = --hostname ] &&
[ "$3" = github.com ] && [ "$4" = --method ] && [ "$5" = GET ] &&
[ "$6" = --header ] && [ "$7" = 'Accept: application/vnd.github+json' ] &&
[ "$8" = --header ] && [ "$9" = 'X-GitHub-Api-Version: 2022-11-28' ] &&
[ "$GH_PROMPT_DISABLED" = 1 ] && [ -z "$GH_HOST$GH_REPO$GH_DEBUG" ] &&
[ "$PWD" = / ] || exit 2
case "${10}" in
  repos/example/project) printf '%s' '{"id":1,"full_name":"Example/Project"}' ;;
  repos/example/truncated) printf '%s' '{"id":1,' ;;
  repos/example/unavailable) printf '%s' '{"id":1}'; exit 1 ;;
  repos/example/oversized) head -c 8388609 /dev/zero ;;
  *) exit 3 ;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let cli = GitHubCli(script.as_os_str());
    let observe = repo().lookup_using(&cli).await;
    let truncated = cli.get("repos/example/truncated").await;
    let unavailable = cli.get("repos/example/unavailable").await;
    let oversized = cli.get("repos/example/oversized").await;
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!(observe, Ok(1));
    assert_eq!(truncated, Err(ObserveFailure::Incomplete));
    assert_eq!(unavailable, Err(ObserveFailure::Unavailable));
    assert_eq!(oversized, Err(ObserveFailure::Incomplete));
}
