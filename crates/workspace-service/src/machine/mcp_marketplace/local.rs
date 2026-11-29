//! Local-only observation and append. Nothing received from a client is executable
//! until reconstructed from a registry plan and checked against the native loader.
#[cfg(test)]
#[path = "local_tests.rs"]
mod tests;

use super::{
    plan::{is_docker_package, Plan, MAX_ENVIRONMENT_NAMES},
    selected_plan,
};
use crate::machine::{mcp_discovery, native::*, project_config_save::user_mcp};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const PROBE_TTL: Duration = Duration::from_secs(600);
const MAX_PROBES: usize = 16;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Draft {
    id: Value,
    package_index: usize,
    package: Value,
    plan_revision: String,
    server_name: String,
    isolation: String,
    none_confirmed: bool,
    #[serde(default)]
    environment: BTreeMap<String, String>,
    #[serde(default)]
    arguments: BTreeMap<usize, String>,
}

impl Draft {
    fn reject_docker(&self) -> Result<()> {
        if is_docker_package(&self.package) {
            // Cached client selections and probe proofs cannot authorize an
            // installation that the current catalog policy no longer permits.
            return Err(plan_changed());
        }
        Ok(())
    }

    fn validate(&self) -> Result<()> {
        self.reject_docker()?;
        if !crate::config_read_model::matches(
            r"^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$",
            &self.server_name,
        ) || ["cortex", "coordinator", "worker"].contains(&self.server_name.as_str())
            || !revision(&self.plan_revision)
            || self.package_index >= 32
            || self.environment.len() > MAX_ENVIRONMENT_NAMES
            || self.arguments.len() > 32
            || !matches!(self.isolation.as_str(), "contained" | "none")
        {
            return Err(invalid());
        }
        if self.isolation == "none" && !self.none_confirmed {
            return Err(consent());
        }
        Ok(())
    }

    fn digest(&self) -> String {
        digest(&serde_json::to_value(self).expect("serializable draft"))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProbeRequest {
    draft: Draft,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InstallRequest {
    draft: Draft,
    probe_id: String,
    expected_revision: String,
    allowed_tools: Vec<String>,
    read_only_tools: Vec<String>,
    allowed_tools_confirmed: bool,
    read_only_tools_confirmed: bool,
}

struct Proof {
    created: Instant,
    draft_digest: String,
    resolved_digest: String,
    plan: Plan,
    tools: BTreeSet<String>,
}

#[derive(Default)]
pub(in crate::machine) struct Probes(Mutex<BTreeMap<String, Arc<Proof>>>);

pub(super) fn digest(value: &Value) -> String {
    let mut canonical = value.clone();
    canonical.sort_all_objects();
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&canonical).expect("serializable draft"))
    )
}

fn revision(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn invalid() -> Refused {
    refuse(
        "mcp_marketplace_invalid_request",
        "Invalid Marketplace draft or install request.",
    )
}

fn consent() -> Refused {
    refuse(
        "mcp_marketplace_none_consent_required",
        "Explicit consent is required before using containment none.",
    )
}

fn plan_changed() -> Refused {
    refuse(
        "mcp_marketplace_plan_changed",
        "The selected catalog plan changed. Read the card again.",
    )
}

fn probe_required() -> Refused {
    refuse(
        "mcp_marketplace_probe_required",
        "A current, successful probe for this exact draft is required.",
    )
}

fn unavailable() -> Refused {
    refuse(
        "mcp_marketplace_cache_unavailable",
        "A private package cache could not be prepared.",
    )
}

fn expired() -> Refused {
    refuse(
        "mcp_marketplace_probe_timeout",
        "The draft probe deadline expired.",
    )
}

fn launcher_missing(command: &str) -> Refused {
    // command is from the fixed plan launcher/requirement list, not the request.
    refuse(
        "mcp_marketplace_executable_missing",
        format!("Required executable '{command}' was not found on the owner tool path."),
    )
}

fn locate(command: &str) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").unwrap_or_default();
    std::env::split_paths(&crate::native_mcp::owner_path(
        Path::new(command),
        Path::new(&home),
    ))
    .filter(|dir| dir.is_absolute())
    .map(|dir| dir.join(command))
    .find(|p| {
        p.to_str().is_some()
            && std::fs::metadata(p)
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

fn cache_root(config: &crate::Config) -> Result<PathBuf> {
    let home = std::env::var_os("HOME").unwrap_or_default();
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(&home).join(".cache"));
    let root = base.join(&workspace_protocol::channel::current().state_namespace);
    if !root.is_absolute()
        || root.starts_with(&config.state_dir)
        || root.starts_with(&config.runtime_dir)
    {
        return Err(unavailable());
    }
    Ok(root)
}

fn resolve(
    draft: &Draft,
    plan: &Plan,
    cache: &Path,
    executable: &impl Fn(&str) -> Option<PathBuf>,
) -> Result<Value> {
    let mut entry = plan
        .resolve(&draft.isolation, draft.none_confirmed, &draft.environment, &draft.arguments, cache)
        .map_err(|code| match code {
            "containment_none_consent_required" => consent(),
            "unsupported_containment" => refuse(
                "mcp_marketplace_unsupported_containment",
                "This package cannot use the selected isolation mode.",
            ),
            "invalid_cache_path" => unavailable(),
            "directory_overlaps_cache" => refuse(
                "mcp_marketplace_invalid_draft",
                "The read-only directory must not overlap the writable package cache.",
            ),
            _ => refuse("mcp_marketplace_invalid_draft", "Supply the required plan inputs without changing the launcher or its reserved settings."),
        })?;
    // The input boxes for args are not a way to accidentally copy an env
    // credential into a launcher's command line.
    if draft.environment.values().any(|v| {
        !v.is_empty()
            && (draft.server_name.contains(v)
                || draft.arguments.values().any(|arg| arg.contains(v)))
    }) {
        return Err(refuse(
            "mcp_marketplace_invalid_draft",
            "Do not copy environment values into the server name or arguments.",
        ));
    }
    // A repeated directory argument becomes a read grant (never a write grant): it
    // must already be a canonical directory (no symbolic link, no trailing slash)
    // outside private and Cortex state. Checked again at install; the attachment
    // loader withholds the server if it later disappears or turns into a link.
    let home = std::env::var_os("HOME").unwrap_or_default();
    for root in plan.roots(&draft.arguments) {
        let path = Path::new(root);
        // Compared as text: `Path` equality would accept a trailing slash or `.` part.
        if !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
            || path.canonicalize().ok().as_deref().and_then(Path::to_str) != Some(root)
            || crate::native_mcp::guard_grant(path, Path::new(&home)).is_err()
        {
            return Err(refuse(
                "mcp_marketplace_invalid_draft",
                "Name one existing directory by its absolute path, without symbolic links, outside private and Cortex folders.",
            ));
        }
    }

    let mut required = match entry["command"].as_str() {
        Some("npx") => ["npx", "node"].as_slice().iter(),
        Some("uvx") => ["uvx", "python3"].as_slice().iter(),
        _ => return Err(invalid()),
    };
    let launcher = required.next().expect("launcher");
    let command = executable(launcher).ok_or_else(|| launcher_missing(launcher))?;
    for name in required {
        executable(name).ok_or_else(|| launcher_missing(name))?;
    }
    entry["command"] = json!(command);
    Ok(entry)
}

fn prepare_cache(plan: &Plan, cache: &Path, create: bool) -> Result<()> {
    let path = plan.cache_path(cache).map_err(|_| unavailable())?;
    let home = std::env::var_os("HOME").unwrap_or_default();
    for folder in [cache, path.parent().expect("cache parent"), &path] {
        crate::native_mcp::guard_grant(folder, Path::new(&home)).map_err(|_| unavailable())?;
        if create {
            crate::local::private_tree(folder).map_err(|_| unavailable())?;
        } else {
            if !std::fs::symlink_metadata(folder).is_ok_and(|m| {
                use std::os::unix::fs::MetadataExt;
                m.is_dir() && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o077 == 0
            }) {
                return Err(unavailable());
            }
        }
    }
    Ok(())
}

fn validate_entry(name: &str, entry: &Value) -> Result<()> {
    crate::native_mcp::Registry::validate_marketplace(name, entry).map_err(|_| {
        refuse(
            "mcp_marketplace_invalid_draft",
            "The resolved entry is not accepted by the MCP loader.",
        )
    })
}

impl Probes {
    pub(in crate::machine) async fn probe(
        &self,
        config: &crate::Config,
        scoped: bool,
        params: &Value,
        deadline: Instant,
    ) -> Result<Value> {
        if scoped {
            return Err(invalid());
        }
        let request: ProbeRequest =
            serde_json::from_value(params.clone()).map_err(|_| invalid())?;
        let draft = request.draft;
        draft.validate()?;
        let plan = selected_plan(&draft.id, draft.package_index, &draft.package, deadline).await?;
        self.observe(draft, plan, &cache_root(config)?, &locate, deadline)
            .await
    }

    async fn observe(
        &self,
        draft: Draft,
        plan: Plan,
        cache: &Path,
        executable: &impl Fn(&str) -> Option<PathBuf>,
        deadline: Instant,
    ) -> Result<Value> {
        draft.validate()?;
        if plan.preview()["planRevision"] != draft.plan_revision {
            return Err(plan_changed());
        }
        let entry = resolve(&draft, &plan, cache, executable)?;
        let mut candidate = entry.clone();
        // Loader validation requires at least one grant. This placeholder is
        // used only for validation; neither the peer nor the writer sees it.
        candidate["allowed_tools"] = json!(["validate-only"]);
        validate_entry(&draft.server_name, &candidate)?;
        if Instant::now() >= deadline {
            return Err(expired());
        }
        prepare_cache(&plan, cache, true)?;
        let listed = mcp_discovery::marketplace(&entry, deadline).await?;
        if Instant::now() >= deadline {
            return Err(expired());
        }
        let proof_id = crate::native_effects::identity().map_err(|_| {
            refuse(
                "mcp_marketplace_probe_failed",
                "A probe receipt could not be created.",
            )
        })?;
        let proof = Proof {
            created: Instant::now(),
            draft_digest: draft.digest(),
            resolved_digest: digest(&entry),
            plan,
            tools: listed
                .iter()
                .map(|tool| tool["name"].as_str().unwrap().to_owned())
                .collect(),
        };
        let mut proofs = self.0.lock().unwrap_or_else(|e| e.into_inner());
        proofs.retain(|_, p| p.created.elapsed() < PROBE_TTL);
        if proofs.len() >= MAX_PROBES {
            if let Some(old) = proofs
                .iter()
                .min_by_key(|(_, p)| p.created)
                .map(|(id, _)| id.clone())
            {
                proofs.remove(&old);
            }
        }
        proofs.insert(proof_id.clone(), Arc::new(proof));
        Ok(json!({"probeId":proof_id,"expiresInSeconds":PROBE_TTL.as_secs(),"tools":listed}))
    }

    pub(in crate::machine) fn install(
        &self,
        config: &crate::Config,
        scoped: bool,
        params: &Value,
        deadline: Instant,
    ) -> Result<Value> {
        if scoped {
            return Err(invalid());
        }
        let request: InstallRequest =
            serde_json::from_value(params.clone()).map_err(|_| invalid())?;
        request.draft.reject_docker()?;
        self.commit(config, request, &cache_root(config)?, &locate, deadline)
    }

    fn commit(
        &self,
        config: &crate::Config,
        request: InstallRequest,
        cache: &Path,
        executable: &impl Fn(&str) -> Option<PathBuf>,
        deadline: Instant,
    ) -> Result<Value> {
        let draft = request.draft;
        draft.validate()?;
        if request.expected_revision != "absent"
            && !request
                .expected_revision
                .strip_prefix("sha256:")
                .is_some_and(revision)
        {
            return Err(refuse(
                "invalid_expected_revision",
                "Use the exact revision from the machine MCP registry read.",
            ));
        }
        if !request.allowed_tools_confirmed || !request.read_only_tools_confirmed {
            return Err(refuse(
                "mcp_marketplace_grants_unconfirmed",
                "Confirm the allowed tools and the read-only subset separately.",
            ));
        }
        let proof = self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&request.probe_id)
            .filter(|p| p.created.elapsed() < PROBE_TTL)
            .cloned()
            .ok_or_else(probe_required)?;
        if proof.draft_digest != draft.digest() {
            return Err(probe_required());
        }
        let allowed: BTreeSet<_> = request.allowed_tools.iter().cloned().collect();
        let readonly: BTreeSet<_> = request.read_only_tools.iter().cloned().collect();
        if allowed.is_empty()
            || allowed.len() != request.allowed_tools.len()
            || readonly.len() != request.read_only_tools.len()
            || !readonly.is_subset(&allowed)
            || !allowed.is_subset(&proof.tools)
        {
            return Err(refuse(
                "mcp_marketplace_grants_invalid",
                "Choose unique tools from this probe and a read-only subset of the allowed tools.",
            ));
        }

        let mut entry = resolve(&draft, &proof.plan, cache, executable)?;
        if proof.resolved_digest != digest(&entry) {
            return Err(probe_required());
        }
        prepare_cache(&proof.plan, cache, false)?;
        entry["allowed_tools"] = json!(request.allowed_tools);
        entry["read_only_tools"] = json!(request.read_only_tools);
        validate_entry(&draft.server_name, &entry)?;
        let env: BTreeMap<String, String> =
            serde_json::from_value(entry["env"].take()).map_err(|_| invalid())?;
        let env = env
            .into_iter()
            .map(|(name, value)| json!({"name":name,"action":"set","value":value}))
            .collect::<Vec<_>>();
        let server = json!({
            "name": draft.server_name, "enabled":true, "command":entry["command"],
            "args":entry["args"], "env":env, "containment":entry["containment"],
            "readPaths":entry["read_paths"], "writePaths":entry["write_paths"],
            "allowedTools":entry["allowed_tools"], "readOnlyTools":entry["read_only_tools"],
        });
        let saved =
            user_mcp::append_marketplace(config, &server, &request.expected_revision, deadline)
                .map_err(|error| match error.code {
                    "revision_conflict"
                    | "machine_outcome_unknown"
                    | "machine_busy"
                    | "machine_tool_timeout"
                    | "mcp_marketplace_name_taken" => error,
                    _ => refuse(
                        "mcp_marketplace_install_failed",
                        "The MCP registry could not be safely updated.",
                    ),
                })?;
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&request.probe_id);
        Ok(
            json!({"name":draft.server_name,"revision":saved["revision"],"changed":saved["changed"]}),
        )
    }
}
