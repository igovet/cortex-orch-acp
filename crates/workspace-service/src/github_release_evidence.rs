//! Read-only GitHub Actions evidence. The owner action binds this reader to the
//! registered project's effective origin and an approved release policy.
use serde_json::Value;
use std::{collections::HashSet, ffi::OsStr, process::Stdio, time::Duration};
use tokio::{io::AsyncReadExt, process::Command, time::timeout};

const MAX_API_BYTES: u64 = 8 * 1024 * 1024;
const API_VERSION: &str = "X-GitHub-Api-Version: 2022-11-28";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Repository {
    slug: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Workflow {
    pub id: u64,
    pub path: String,
}

#[derive(Debug)]
pub(crate) struct Request {
    pub repository_id: u64,
    pub workflow: Workflow,
    pub reference: String,
    pub commit: String,
    pub job: String,
    pub artifact: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Observation {
    pub run_id: u64,
    pub attempt: u64,
    pub job: String,
    pub job_id: u64,
    pub artifact: Option<ObservedArtifact>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ObservedArtifact {
    pub id: u64,
    pub name: String,
    /// GitHub's Actions archive digest, excluding individual files as separate evidence.
    pub actions_archive_sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ObserveFailure {
    InvalidRequest,
    Unavailable,
    TimedOut,
    Incomplete,
    Missing,
    Ambiguous,
    Stale,
    ReferenceUnobservable,
    Pending,
    Unsuccessful,
    ArtifactAttemptUnobservable,
    ArtifactDigestUnobservable,
}

impl ObserveFailure {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::InvalidRequest => "ci_invalid_request",
            Self::Unavailable => "ci_unavailable",
            Self::TimedOut => "ci_timed_out",
            Self::Incomplete => "ci_incomplete",
            Self::Missing => "ci_missing",
            Self::Ambiguous => "ci_ambiguous",
            Self::Stale => "ci_stale",
            Self::ReferenceUnobservable => "ci_ref_unobservable",
            Self::Pending => "ci_pending",
            Self::Unsuccessful => "ci_unsuccessful",
            Self::ArtifactAttemptUnobservable => "ci_artifact_attempt_unobservable",
            Self::ArtifactDigestUnobservable => "ci_artifact_digest_unobservable",
        }
    }
}

trait ReadApi {
    async fn get(&self, endpoint: &str) -> Result<Value, ObserveFailure>;
}

struct GitHubCli<'a>(&'a OsStr);

fn github_cli() -> GitHubCli<'static> {
    GitHubCli(OsStr::new("gh"))
}

impl ReadApi for GitHubCli<'_> {
    async fn get(&self, endpoint: &str) -> Result<Value, ObserveFailure> {
        let mut command = Command::new(self.0);
        command
            .args([
                "api",
                "--hostname",
                "github.com",
                "--method",
                "GET",
                "--header",
                "Accept: application/vnd.github+json",
                "--header",
                API_VERSION,
                endpoint,
            ])
            .current_dir("/")
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env_remove("GH_HOST")
            .env_remove("GH_REPO")
            .env_remove("GH_DEBUG")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        timeout(Duration::from_secs(20), async {
            let mut child = command.spawn().map_err(|_| ObserveFailure::Unavailable)?;
            let stdout = child.stdout.take().ok_or(ObserveFailure::Unavailable)?;
            let mut bytes = Vec::new();
            stdout
                .take(MAX_API_BYTES + 1)
                .read_to_end(&mut bytes)
                .await
                .map_err(|_| ObserveFailure::Incomplete)?;
            if bytes.len() as u64 > MAX_API_BYTES {
                return Err(ObserveFailure::Incomplete);
            }
            if !child
                .wait()
                .await
                .map_err(|_| ObserveFailure::Unavailable)?
                .success()
            {
                return Err(ObserveFailure::Unavailable);
            }
            serde_json::from_slice(&bytes).map_err(|_| ObserveFailure::Incomplete)
        })
        .await
        .map_err(|_| ObserveFailure::TimedOut)?
    }
}

impl Repository {
    /// Parse one effective origin; additional URLs, credentials and other hosts
    /// cannot select the destination of the GitHub CLI's authenticated GET.
    pub(crate) fn from_origin(remote: &str) -> Option<Self> {
        let remote = remote.strip_suffix('\n').unwrap_or(remote);
        let slug = remote
            .strip_prefix("https://github.com/")
            .or_else(|| remote.strip_prefix("git@github.com:"))
            .or_else(|| remote.strip_prefix("ssh://git@github.com/"))?;
        let (owner, repo) = slug.split_once('/')?;
        let repo = repo.strip_suffix(".git").unwrap_or(repo);
        if !safe_name(owner, 39) || !safe_name(repo, 100) {
            return None;
        }
        Some(Self {
            slug: format!("{owner}/{repo}").to_ascii_lowercase(),
        })
    }

    fn endpoint(&self, suffix: &str) -> String {
        format!("repos/{}{suffix}", self.slug)
    }

    pub(crate) async fn lookup(&self) -> Result<u64, ObserveFailure> {
        self.lookup_using(&github_cli()).await
    }

    async fn lookup_using(&self, api: &impl ReadApi) -> Result<u64, ObserveFailure> {
        let repo = api.get(&self.endpoint("")).await?;
        if !repo["full_name"]
            .as_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(&self.slug))
        {
            return Err(ObserveFailure::Stale);
        }
        id(&repo["id"])
    }

    pub(crate) async fn workflow(
        &self,
        repository_id: u64,
        path: &str,
    ) -> Result<Workflow, ObserveFailure> {
        let file = workflow_file(path).ok_or(ObserveFailure::InvalidRequest)?;
        if self.lookup().await? != repository_id {
            return Err(ObserveFailure::Stale);
        }
        self.workflow_at(&github_cli(), file, path).await
    }

    async fn workflow_at(
        &self,
        api: &impl ReadApi,
        key: &str,
        path: &str,
    ) -> Result<Workflow, ObserveFailure> {
        let workflow = api
            .get(&self.endpoint(&format!("/actions/workflows/{key}")))
            .await?;
        if workflow["path"] != path || workflow["state"] != "active" {
            return Err(ObserveFailure::Stale);
        }
        Ok(Workflow {
            id: id(&workflow["id"])?,
            path: path.to_owned(),
        })
    }

    pub(crate) async fn observe(&self, request: &Request) -> Result<Observation, ObserveFailure> {
        timeout(
            Duration::from_secs(50),
            self.observe_using(&github_cli(), request),
        )
        .await
        .map_err(|_| ObserveFailure::TimedOut)?
    }

    async fn observe_using(
        &self,
        api: &impl ReadApi,
        request: &Request,
    ) -> Result<Observation, ObserveFailure> {
        let (kind, name) = exact_ref(&request.reference).ok_or(ObserveFailure::InvalidRequest)?;
        if request.repository_id == 0
            || request.workflow.id == 0
            || workflow_file(&request.workflow.path).is_none()
            || !hex_id(&request.commit, 40)
            || !display_name(&request.job)
            || request
                .artifact
                .as_deref()
                .is_some_and(|name| !display_name(name))
        {
            return Err(ObserveFailure::InvalidRequest);
        }
        if self.lookup_using(api).await? != request.repository_id {
            return Err(ObserveFailure::Stale);
        }
        let workflow = self
            .workflow_at(
                api,
                &request.workflow.id.to_string(),
                &request.workflow.path,
            )
            .await?;
        if workflow != request.workflow {
            return Err(ObserveFailure::Stale);
        }

        // The run list is not status-filtered. A red or pending record and a
        // duplicate run must remain visible when deciding whether CI passed.
        let list_endpoint = self.endpoint(&format!(
            "/actions/workflows/{}/runs?head_sha={}&event=push&per_page=100",
            workflow.id, request.commit,
        ));
        let listed = api.get(&list_endpoint).await?;
        let mut candidates = complete(&listed, "workflow_runs")?
            .iter()
            .filter(|run| run["head_branch"] == name);
        let run = unique(&mut candidates)?;
        let run_id = id(&run["id"])?;
        let attempt = id(&run["run_attempt"])?;
        verify_run(run, request, name, run_id, attempt)?;
        let run_endpoint = self.endpoint(&format!("/actions/runs/{run_id}"));
        let attempt_endpoint = format!("{run_endpoint}/attempts/{attempt}");
        verify_run(
            &api.get(&attempt_endpoint).await?,
            request,
            name,
            run_id,
            attempt,
        )?;

        let jobs = api
            .get(&format!("{attempt_endpoint}/jobs?per_page=100"))
            .await?;
        let mut matches = complete(&jobs, "jobs")?
            .iter()
            .filter(|job| job["name"] == request.job);
        let job = unique(&mut matches)?;
        let job_id = id(&job["id"])?;
        if job["run_id"] != run_id || job["head_sha"] != request.commit {
            return Err(ObserveFailure::Stale);
        }
        // The response schema may omit run_attempt. The immutable attempt URL
        // selects the job set; a conflicting explicit attempt is always stale.
        if job
            .get("run_attempt")
            .is_some_and(|number| number != attempt)
        {
            return Err(ObserveFailure::Stale);
        }
        successful(job)?;
        let artifact = match request.artifact.as_deref() {
            Some(name) => {
                Some(observe_artifact(api, &run_endpoint, request, name, run_id, attempt).await?)
            }
            None => None,
        };

        // A re-run or another run may have appeared during the job/artifact reads.
        verify_run(
            &api.get(&run_endpoint).await?,
            request,
            name,
            run_id,
            attempt,
        )?;
        let latest = api.get(&list_endpoint).await?;
        let mut candidates = complete(&latest, "workflow_runs")?
            .iter()
            .filter(|run| run["head_branch"] == name);
        verify_run(unique(&mut candidates)?, request, name, run_id, attempt)?;
        let remote = api
            .get(&self.endpoint(&format!("/git/ref/{kind}/{name}")))
            .await?;
        if remote["ref"] != request.reference
            || remote["object"]["sha"] != request.commit
            || remote["object"]["type"] != "commit"
            || self.lookup_using(api).await? != request.repository_id
        {
            return Err(ObserveFailure::Stale);
        }

        Ok(Observation {
            run_id,
            attempt,
            job: request.job.clone(),
            job_id,
            artifact,
        })
    }
}

async fn observe_artifact(
    api: &impl ReadApi,
    run_endpoint: &str,
    request: &Request,
    name: &str,
    run_id: u64,
    attempt: u64,
) -> Result<ObservedArtifact, ObserveFailure> {
    // GitHub's artifact REST record carries a run ID but no attempt number.
    if attempt != 1 {
        return Err(ObserveFailure::ArtifactAttemptUnobservable);
    }
    let artifacts = api
        .get(&format!("{run_endpoint}/artifacts?per_page=100"))
        .await?;
    let mut matches = complete(&artifacts, "artifacts")?
        .iter()
        .filter(|artifact| artifact["name"] == name);
    let artifact = unique(&mut matches)?;
    let source = &artifact["workflow_run"];
    if source["id"] != run_id
        || source["repository_id"] != request.repository_id
        || source["head_repository_id"] != request.repository_id
        || source["head_sha"] != request.commit
    {
        return Err(ObserveFailure::Stale);
    }
    if artifact["expired"].as_bool() != Some(false)
        || artifact["size_in_bytes"]
            .as_u64()
            .is_none_or(|size| size == 0)
    {
        return Err(ObserveFailure::ArtifactDigestUnobservable);
    }
    let digest = artifact["digest"]
        .as_str()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .filter(|digest| hex_id(digest, 64))
        .ok_or(ObserveFailure::ArtifactDigestUnobservable)?;
    Ok(ObservedArtifact {
        id: id(&artifact["id"])?,
        name: name.to_owned(),
        actions_archive_sha256: digest.to_owned(),
    })
}

fn verify_run(
    run: &Value,
    request: &Request,
    name: &str,
    run_id: u64,
    attempt: u64,
) -> Result<(), ObserveFailure> {
    if run["repository"]["id"] != request.repository_id
        || run["head_repository"]["id"] != request.repository_id
        || run["workflow_id"] != request.workflow.id
        || run["id"] != run_id
        || run["run_attempt"] != attempt
        || run["head_sha"] != request.commit
        || run["head_branch"] != name
        || run["event"] != "push"
    {
        return Err(ObserveFailure::Stale);
    }
    let path = run["path"]
        .as_str()
        .ok_or(ObserveFailure::ReferenceUnobservable)?;
    let (path, reference) = path
        .split_once('@')
        .ok_or(ObserveFailure::ReferenceUnobservable)?;
    if path != request.workflow.path {
        return Err(ObserveFailure::Stale);
    }
    if !reference.starts_with("refs/") {
        return Err(ObserveFailure::ReferenceUnobservable);
    }
    if reference != request.reference {
        return Err(ObserveFailure::Stale);
    }
    successful(run)
}

fn id(value: &Value) -> Result<u64, ObserveFailure> {
    value
        .as_u64()
        .filter(|id| *id > 0)
        .ok_or(ObserveFailure::Incomplete)
}

fn complete<'a>(value: &'a Value, key: &str) -> Result<&'a [Value], ObserveFailure> {
    let entries = value[key].as_array().ok_or(ObserveFailure::Incomplete)?;
    if entries.len() > 100 || value["total_count"].as_u64() != Some(entries.len() as u64) {
        return Err(ObserveFailure::Incomplete);
    }
    let mut ids = HashSet::with_capacity(entries.len());
    for entry in entries {
        if !ids.insert(id(&entry["id"])?) {
            return Err(ObserveFailure::Ambiguous);
        }
        let identity = match key {
            "workflow_runs" => "head_branch",
            _ => "name",
        };
        if !entry[identity]
            .as_str()
            .is_some_and(|name| !name.is_empty())
        {
            return Err(ObserveFailure::Incomplete);
        }
    }
    Ok(entries)
}

fn unique<'a>(entries: &mut impl Iterator<Item = &'a Value>) -> Result<&'a Value, ObserveFailure> {
    let first = entries.next().ok_or(ObserveFailure::Missing)?;
    if entries.next().is_some() {
        return Err(ObserveFailure::Ambiguous);
    }
    Ok(first)
}

fn successful(record: &Value) -> Result<(), ObserveFailure> {
    match (record["status"].as_str(), record["conclusion"].as_str()) {
        (Some("completed"), Some("success")) => Ok(()),
        (Some("completed"), Some(_)) => Err(ObserveFailure::Unsuccessful),
        (Some("completed") | None, _) => Err(ObserveFailure::Incomplete),
        (Some(_), _) => Err(ObserveFailure::Pending),
    }
}

fn safe_name(value: &str, limit: usize) -> bool {
    !value.is_empty()
        && value.len() <= limit
        && !value.starts_with('.')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn workflow_file(path: &str) -> Option<&str> {
    let file = path.strip_prefix(".github/workflows/")?;
    (safe_name(file, 255) && (file.ends_with(".yml") || file.ends_with(".yaml"))).then_some(file)
}

fn exact_ref(reference: &str) -> Option<(&str, &str)> {
    let (kind, name) = reference.strip_prefix("refs/")?.split_once('/')?;
    (matches!(kind, "heads" | "tags")
        && name.len() <= 200
        && !name.contains("..")
        && name
            .split('/')
            .all(|part| safe_name(part, 200) && !part.ends_with(".lock") && !part.ends_with('.')))
    .then_some((kind, name))
}

fn hex_id(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn display_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 255 && !name.chars().any(char::is_control)
}

#[cfg(test)]
mod tests;
