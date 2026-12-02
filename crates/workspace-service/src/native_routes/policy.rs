//! Settings-only route menu and deterministic policy ranking (Python rank v15).
use super::{contains, read, refuse, Candidate, RouteResolver, SelectedRoute, WorkerRouteContext};
use cortex_core::{routing::Evidence, CoreError, CoreResult};
use serde_json::{json, Value};
use std::collections::BTreeSet;

const TIERS: [&str; 4] = ["flagship", "deep", "standard", "light"];
const EFFORTS: [&str; 6] = ["low", "medium", "high", "xhigh", "max", "ultra"];
const KINDS: [&str; 13] = [
    "implementation_backend",
    "implementation_frontend",
    "implementation_frontend_design",
    "operations",
    "debugging",
    "testing",
    "investigation",
    "review",
    "design",
    "writing",
    "planning",
    "analysis",
    "consultation",
];
const ROLES: [&str; 23] = [
    "accessibility-auditor",
    "accessibility-fixer",
    "architect",
    "backend-dev",
    "build-verification",
    "code-reviewer",
    "data-engineer",
    "database-architect",
    "debugger",
    "devops-engineer",
    "explorer",
    "frontend-dev",
    "fullstack-dev",
    "general",
    "mobile-dev",
    "performance-engineer",
    "planner",
    "qa-engineer",
    "refactorer",
    "security-auditor",
    "senior-consultant",
    "technical-writer",
    "ux-designer",
];
pub(super) use cortex_core::scheduler::role_kind;
/// Rank independence and reruns only after the routing policy has selected the
/// authorized review pool. The dominant author is the one with the most changed
/// files (first in plan order on a tie).
fn review_candidates<'a>(
    usable: &mut Vec<(&'a Candidate, Option<f64>)>,
    node: &Value,
    listed_pool: bool,
) -> Value {
    let authors: Vec<&Value> = node["avoid_routes"]
        .as_array()
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    let models: BTreeSet<&str> = authors.iter().filter_map(|a| a["model"].as_str()).collect();
    // The first author with the most changed files (`max_by_key` keeps the last of equals).
    let dominant = authors
        .iter()
        .enumerate()
        .max_by_key(|(i, a)| (a["changes"].as_i64().unwrap_or(0), usize::MAX - i))
        .map(|(_, a)| *a);
    let previous: BTreeSet<&str> = node["previous_reviewers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r["model"].as_str())
        .collect();
    let rule = if !listed_pool {
        // This can only be non-mandatory work classified as review with no list.
        if !models.is_empty() && usable.iter().any(|(c, _)| !models.contains(c.model())) {
            usable.retain(|(c, _)| !models.contains(c.model()));
            let engines: BTreeSet<_> = authors
                .iter()
                .filter_map(|a| a["engine"].as_str())
                .collect();
            if usable.iter().any(|(c, _)| !engines.contains(c.engine())) {
                usable.retain(|(c, _)| !engines.contains(c.engine()));
            }
        }
        "no_review_preferred_model"
    } else if usable.iter().any(|(c, _)| !models.contains(c.model())) {
        usable.retain(|(c, _)| !models.contains(c.model()));
        if models.is_empty() {
            "no_authors"
        } else {
            "different_from_all_authors"
        }
    } else if let Some(d) = dominant.filter(|d| {
        usable
            .iter()
            .any(|(c, _)| Some(c.model()) != d["model"].as_str())
    }) {
        usable.retain(|(c, _)| Some(c.model()) != d["model"].as_str());
        if usable
            .iter()
            .any(|(c, _)| Some(c.engine()) != d["engine"].as_str())
        {
            usable.retain(|(c, _)| Some(c.engine()) != d["engine"].as_str());
        }
        "different_from_dominant_author"
    } else {
        "same_model_fresh_session"
    };
    let avoided_previous = !previous.is_empty()
        && usable.iter().any(|(c, _)| !previous.contains(c.model()))
        && usable.iter().any(|(c, _)| previous.contains(c.model()));
    if avoided_previous {
        usable.retain(|(c, _)| !previous.contains(c.model()));
    }
    let (rerun, effort) = review_effort(node);
    json!({
        "rule": rule,
        "authors": authors.iter().map(|a| json!({"node":a["node"],"engine":a["engine"],"model":a["model"],"changes":a["changes"]})).collect::<Vec<_>>(),
        "dominant_author": dominant.map(|d| json!({"node":d["node"],"engine":d["engine"],"model":d["model"]})),
        "kept": usable.iter().map(|(c, _)| format!("{}/{}", c.engine(), c.model())).collect::<Vec<_>>(),
        "rerun": rerun,
        "avoided_previous_reviewer": avoided_previous,
        "effort_target": effort,
    })
}
fn review_effort(node: &Value) -> (u64, &'static str) {
    let rerun = node["review_rerun"].as_u64().unwrap_or(0);
    let base = if node["complexity"] == "high" { 3 } else { 2 };
    (
        rerun,
        EFFORTS[base + rerun.min((EFFORTS.len() - 1 - base) as u64) as usize],
    )
}
fn base_tier(role: &str) -> usize {
    match role.trim_start_matches("worker-") {
        "architect" | "database-architect" | "security-auditor" | "senior-consultant" => 1,
        "explorer" => 3,
        _ => 2,
    }
}
fn role_tier(role: &str, complexity: &str, escalated: bool) -> usize {
    if role.trim_start_matches("worker-") == "explorer" {
        // Escalation increases effort, not the explorer's complexity tier.
        return if complexity == "high" { 2 } else { 3 };
    }
    let shift = match complexity {
        "low" => 1,
        "high" => -1,
        _ => 0,
    };
    let i = base_tier(role) as i32 + shift - i32::from(escalated);
    i.clamp(if escalated { 0 } else { 1 }, 3) as usize
}

fn node_tier(node: &Value, role: &str, complexity: &str, escalated: bool) -> usize {
    if !cortex_core::lifecycle::plan::PLANNABLE_ROLES.contains(&role.trim_start_matches("worker-"))
        && node["competencies"].as_array().is_none_or(Vec::is_empty)
    {
        return role_tier(role, complexity, escalated);
    }
    let target: usize = match complexity {
        "low" => 3,
        "high" => 1,
        _ => 2,
    };
    target - usize::from(escalated)
}
fn kind_in(v: &Value, kind: &str) -> bool {
    contains(v, kind) || (kind.starts_with("implementation_") && contains(v, "implementation"))
}
fn kinds(v: &Value) -> Vec<String> {
    let mut result = BTreeSet::new();
    for k in v.as_array().into_iter().flatten().filter_map(Value::as_str) {
        if k == "implementation" {
            result.extend(KINDS[..3].iter().map(|s| s.to_string()));
        } else {
            result.insert(k.into());
        }
    }
    result.into_iter().collect()
}
fn label(c: &Candidate) -> String {
    format!("{}/{}", c.engine(), c.model())
}
fn tiers(v: &Value) -> Vec<&str> {
    TIERS
        .into_iter()
        .filter(|t| v.as_str() == Some(t) || contains(v, t))
        .collect()
}
/// The consultant has its own `consultation` work kind. Until an owner list names
/// it, the consultant keeps using the `design` list so older settings still work.
fn effective_kind<'a>(rules: &Value, role: &str, node: &'a Value) -> &'a str {
    match role.trim_start_matches("worker-") {
        "code-reviewer" => "review",
        "senior-consultant" => {
            let listed = rules["models"].as_object().is_some_and(|engines| {
                engines.values().any(|engine| {
                    engine["policy"].as_object().is_some_and(|models| {
                        models.values().any(|p| kind_in(&p["preferred_for"], "consultation"))
                    })
                })
            });
            if listed { "consultation" } else { "design" }
        }
        _ => node["work_kind"].as_str().unwrap_or(role_kind(role)),
    }
}

fn tier_order(tier: usize) -> &'static [&'static str] {
    match tier {
        0 => &TIERS,
        1 => &["deep", "standard", "light"],
        2 => &["standard", "deep", "light"],
        _ => &["light", "standard", "deep"],
    }
}

fn provider_unavailability(event: &Value) -> Option<&'static str> {
    match event["reason"].as_str()? {
        "engine_authentication_required" => Some("engine_authentication_required"),
        "engine_quota_exhausted" | "provider_quota_limited" => Some("quota_exhausted"),
        "provider_rate_limited" | "native_provider_temporarily_limited" => Some("provider_hold"),
        "route_failure" | "provider_error" | "provider_outage" | "provider_unavailable" => {
            Some("provider_route_failure")
        }
        _ => None,
    }
}

pub(super) fn hot(used: Option<f64>) -> bool {
    used.is_some_and(|n| n >= 95.0)
}
/// The provider's purchased-credit state in one observation: `Some((available,
/// observed_at))`, or `None` when the observation carries no credit signal.
fn credits_in(observation: &Value) -> Option<(bool, f64)> {
    let k = &observation["credits"];
    let (Some(has), Some(unlimited)) = (k["has_credits"].as_bool(), k["unlimited"].as_bool())
    else {
        return None;
    };
    Some((has || unlimited, k["observed_at"].as_f64().unwrap_or(0.0)))
}
fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}
fn effort_index(e: &str) -> Option<usize> {
    EFFORTS[..5].iter().position(|v| *v == e)
}
/// An owner effort range for one tier: `{"min","max"}` from low..max, min not above max.
fn tier_range(v: &Value) -> Option<(usize, usize)> {
    let m = v.as_object()?;
    if m.len() != 2 {
        return None;
    }
    let min = effort_index(m.get("min")?.as_str()?)?;
    let max = effort_index(m.get("max")?.as_str()?)?;
    (min <= max).then_some((min, max))
}
/// The routing key naming the models a coordinator may use, apart from worker tiers.
pub(crate) const COORDINATOR_MODELS: &str = "coordinator_models";
/// `coordinator_models` is absent (or null) or a non-empty list of at most 64
/// unique `{engine, model, tiers}` entries, each placing an exact model of a
/// supported engine in at least one tier with a valid `{min, max}` effort range.
pub(crate) fn coordinator_models_valid(v: &Value) -> bool {
    if v.is_null() {
        return true;
    }
    let Some(entries) = v.as_array().filter(|a| !a.is_empty() && a.len() <= 64) else {
        return false;
    };
    let mut seen = BTreeSet::new();
    entries.iter().all(|e| {
        let Some(m) = e.as_object() else { return false };
        let engine = e["engine"].as_str();
        let model = e["model"].as_str();
        m.len() == 3
            && engine.is_some_and(|s| ["codex-acp", "claude-agent-acp", "opencode"].contains(&s))
            && model.is_some_and(|s| {
                !s.is_empty()
                    && s.chars().count() <= 256
                    && !s.chars().any(|c| c.is_whitespace() || c.is_control())
            })
            && seen.insert((engine, model))
            && e["tiers"].as_object().is_some_and(|t| {
                !t.is_empty()
                    && t.iter()
                        .all(|(k, r)| TIERS.contains(&k.as_str()) && tier_range(r).is_some())
            })
    })
}
/// `tier_efforts` is absent or a non-empty map of placed tiers to valid ranges.
pub(crate) fn tier_efforts_valid(v: &Value, placed: &[&str]) -> bool {
    if v.is_null() {
        return true;
    }
    v.as_object().is_some_and(|m| {
        !m.is_empty()
            && m.iter()
                .all(|(t, r)| placed.contains(&t.as_str()) && tier_range(r).is_some())
    })
}
pub(super) fn validate_policy(r: &Value) -> CoreResult<()> {
    if !coordinator_models_valid(&r[COORDINATOR_MODELS]) {
        return refuse("invalid_routing_overrides");
    }
    if let Some(engines) = r["models"].as_object() {
        for engine in engines.values() {
            if let Some(policy) = engine.get("policy").filter(|v| !v.is_null()) {
                let entries = policy
                    .as_object()
                    .ok_or(CoreError::Refused("invalid_routing_overrides"))?;
                for (model, p) in entries {
                    let attrs = p
                        .as_object()
                        .ok_or(CoreError::Refused("invalid_routing_overrides"))?;
                    if !tier_efforts_valid(&p["tier_efforts"], &tiers(&engine["tiers"][model])) {
                        return refuse("invalid_routing_overrides");
                    }
                    if attrs.keys().any(|k| {
                        ![
                            "effort_floor",
                            "max_effort",
                            "effort_ladder",
                            "tier_efforts",
                            "also_standard_for",
                            "preferred_for",
                            "preferred_when",
                            "request_names",
                        ]
                        .contains(&k.as_str())
                    }) {
                        return refuse("invalid_routing_overrides");
                    }
                    for key in ["effort_floor", "max_effort"] {
                        if !p[key].is_null()
                            && !p[key].as_str().is_some_and(|s| EFFORTS[..5].contains(&s))
                        {
                            return refuse("invalid_routing_overrides");
                        }
                    }
                    for key in [
                        "preferred_for",
                        "also_standard_for",
                        "effort_ladder",
                        "request_names",
                    ] {
                        if p[key].is_null() {
                            continue;
                        }
                        let a = super::strings(&p[key])?;
                        if a.len() > 1000 || a.iter().collect::<BTreeSet<_>>().len() != a.len() {
                            return refuse("invalid_routing_overrides");
                        }
                        if ["preferred_for", "also_standard_for"].contains(&key)
                            && a.iter()
                                .any(|s| s != "implementation" && !KINDS.contains(&s.as_str()))
                        {
                            return refuse("invalid_routing_overrides");
                        }
                        if key == "effort_ladder"
                            && (a.iter().any(|s| !EFFORTS[..5].contains(&s.as_str()))
                                || a.windows(2).any(|w| {
                                    EFFORTS.iter().position(|s| *s == w[0])
                                        >= EFFORTS.iter().position(|s| *s == w[1])
                                }))
                        {
                            return refuse("invalid_routing_overrides");
                        }
                        if key == "request_names"
                            && (a.len() > 16
                                || a.iter().any(|s| {
                                    s.chars().count() < 2
                                        || s.chars().count() > 32
                                        || !s
                                            .chars()
                                            .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
                                }))
                        {
                            return refuse("invalid_routing_overrides");
                        }
                    }
                    if !p["preferred_when"].is_null()
                        && !p["preferred_when"].as_str().is_some_and(|s| {
                            !s.trim().is_empty()
                                && s.chars().count() <= 500
                                && !s.chars().any(char::is_control)
                        })
                    {
                        return refuse("invalid_routing_overrides");
                    }
                    if let (Some(f), Some(m)) =
                        (p["effort_floor"].as_str(), p["max_effort"].as_str())
                    {
                        if EFFORTS.iter().position(|s| *s == f)
                            > EFFORTS.iter().position(|s| *s == m)
                        {
                            return refuse("invalid_routing_overrides");
                        }
                    }
                }
            }
        }
    }
    Ok(())
}
impl RouteResolver {
    fn config(&self, c: &Candidate) -> &Value {
        &self.rules["models"][c.engine()]
    }
    fn policy(&self, c: &Candidate) -> &Value {
        &self.config(c)["policy"][c.model()]
    }
    pub(super) fn placed(&self, c: &Candidate) -> Vec<&str> {
        tiers(&self.config(c)["tiers"][c.model()])
    }
    pub(super) fn automatic(&self, c: &Candidate) -> Option<&'static str> {
        if !contains(&self.config(c)["auto"], c.model()) {
            Some("not_selected")
        } else if self.placed(c).is_empty() {
            Some("policy_missing")
        } else {
            None
        }
    }
    fn affinity(&self, kind: &str) -> (Option<&str>, bool) {
        let a = &self.rules["engine_affinity"];
        let configured = a
            .get(kind)
            .or_else(|| {
                if kind.starts_with("implementation_") {
                    a.get("implementation")
                } else {
                    None
                }
            })
            .or_else(|| a.get("*"));
        if let Some(value) = configured {
            return (value.as_str(), true);
        }
        (
            match kind {
                "implementation_backend" | "implementation_frontend" | "operations" => {
                    Some("codex-acp")
                }
                "debugging" | "testing" => None,
                _ => Some("claude-agent-acp"),
            },
            false,
        )
    }
    fn permitted(&self, c: &Candidate, tier: &str) -> CoreResult<Vec<String>> {
        let p = self.policy(c);
        let offered: BTreeSet<_> = c.entry["route"]["supported_parameters"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| p[0] == "thought_level")
            .filter_map(|p| p[1].as_str())
            .collect();
        // An owner range for this tier replaces the floor, maximum and the
        // light-only `max` rule; both of its bounds must be offered by the route.
        if let Some((min, max)) = tier_range(&p["tier_efforts"][tier]) {
            if !offered.contains(EFFORTS[min]) || !offered.contains(EFFORTS[max]) {
                return refuse("model_effort_policy_unsupported");
            }
            return Ok(EFFORTS[min..=max]
                .iter()
                .filter(|e| offered.contains(**e))
                .map(|e| e.to_string())
                .collect());
        }
        let floor = p["effort_floor"].as_str();
        let ladder: Vec<_> = p["effort_ladder"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        if floor.is_some_and(|f| !offered.contains(f))
            || ladder.iter().any(|e| !offered.contains(e))
        {
            return refuse("model_effort_policy_unsupported");
        }
        let max = p["max_effort"].as_str().or(if tier == "flagship" {
            Some("high")
        } else {
            None
        });
        let mut result = Vec::new();
        for (i, e) in EFFORTS.iter().enumerate() {
            if offered.contains(e)
                && *e != "ultra"
                && (tier == "light" || *e != "max" || ladder.contains(e))
                && max.is_none_or(|m| i <= EFFORTS.iter().position(|v| *v == m).unwrap_or(0))
                && floor.is_none_or(|f| i >= EFFORTS.iter().position(|v| *v == f).unwrap_or(6))
            {
                result.push(e.to_string());
            }
        }
        if result.is_empty()
            && (floor.is_some()
                || max.is_some() && !p["max_effort"].is_null()
                || !ladder.is_empty())
        {
            return refuse("model_effort_policy_unsupported");
        }
        Ok(result)
    }
    fn efforts_any(&self, c: &Candidate) -> CoreResult<Vec<String>> {
        let mut result = BTreeSet::new();
        for tier in self.placed(c) {
            result.extend(self.permitted(c, tier)?);
        }
        Ok(EFFORTS
            .iter()
            .filter(|e| result.contains(**e))
            .map(|s| s.to_string())
            .collect())
    }
    /// The owner's explicit coordinator list (`coordinator_models`), when the
    /// profile has one. Without it, the coordinator falls back to the worker
    /// tiers (the legacy coupling of profiles written before the list).
    fn coordinator_list(&self) -> Option<&Vec<Value>> {
        self.rules[COORDINATOR_MODELS].as_array()
    }
    /// This route's entry in the coordinator list.
    fn coordinator_entry(&self, c: &Candidate) -> Option<&Value> {
        self.coordinator_list()?
            .iter()
            .find(|e| e["engine"] == c.engine() && e["model"] == c.model())
    }
    /// The tiers this route may coordinate at: its coordinator-list tiers, or
    /// (legacy profile without the list) its worker tiers.
    fn coordinator_placed(&self, c: &Candidate) -> Vec<&'static str> {
        if self.coordinator_list().is_some() {
            let tiers = self.coordinator_entry(c).map(|e| &e["tiers"]);
            return TIERS
                .into_iter()
                .filter(|t| tiers.is_some_and(|m| m.get(*t).is_some()))
                .collect();
        }
        TIERS
            .into_iter()
            .filter(|t| self.placed(c).contains(t))
            .collect()
    }
    /// The offered efforts of one coordinator tier: inside the list's range for
    /// it (both bounds must be offered by the route), or the worker policy of
    /// that tier for a legacy profile.
    fn coordinator_permitted(&self, c: &Candidate, tier: &str) -> CoreResult<Vec<String>> {
        if self.coordinator_list().is_none() {
            return self.permitted(c, tier);
        }
        let range = self
            .coordinator_entry(c)
            .and_then(|e| tier_range(&e["tiers"][tier]))
            .ok_or(CoreError::Refused("model_effort_policy_unsupported"))?;
        let offered: BTreeSet<_> = c.entry["route"]["supported_parameters"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| p[0] == "thought_level")
            .filter_map(|p| p[1].as_str())
            .collect();
        let (min, max) = range;
        if !offered.contains(EFFORTS[min]) || !offered.contains(EFFORTS[max]) {
            return refuse("model_effort_policy_unsupported");
        }
        Ok(EFFORTS[min..=max]
            .iter()
            .filter(|e| offered.contains(**e))
            .map(|e| e.to_string())
            .collect())
    }
    /// The profile names its coordinator models: explicitly with a coordinator
    /// list, or (legacy) once any engine places a model in a worker tier.
    pub(super) fn profile_constrained(&self) -> bool {
        self.coordinator_list().is_some()
            || self.rules["models"].as_object().is_some_and(|engines| {
                engines.values().any(|e| {
                    e["tiers"]
                        .as_object()
                        .is_some_and(|m| m.values().any(|t| !tiers(t).is_empty()))
                })
            })
    }
    /// The efforts a coordinator on this route may use: the union of the
    /// model's coordinator ranges (tiers whose range the route cannot honour
    /// add nothing). `None` when the profile names no coordinator models at
    /// all, or when this listed model's route offers no effort setting (no
    /// effort to constrain); an empty list when this model is outside the
    /// coordinator list or none of its ranges can be honoured.
    pub(super) fn coordinator_efforts(&self, c: &Candidate) -> Option<Vec<String>> {
        if !self.profile_constrained() {
            return None;
        }
        let mut result = BTreeSet::new();
        let placed = self.coordinator_placed(c);
        let mut honoured = false;
        for tier in &placed {
            if let Ok(efforts) = self.coordinator_permitted(c, tier) {
                honoured = true;
                result.extend(efforts);
            }
        }
        let offers_effort = c.entry["route"]["supported_parameters"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|p| p[0] == "thought_level");
        if !offers_effort && !placed.is_empty() && (honoured || self.coordinator_list().is_some()) {
            return None;
        }
        Some(
            EFFORTS
                .iter()
                .filter(|e| result.contains(**e))
                .map(|s| s.to_string())
                .collect(),
        )
    }
    /// Whether this route may coordinate under the profile.
    pub(super) fn coordinator_eligible(&self, c: &Candidate) -> bool {
        self.coordinator_efforts(c).is_none_or(|e| !e.is_empty())
    }
    /// The automatic route of one sprint task: its complexity names a tier
    /// (low: light, normal: standard, high: flagship, then the next tiers),
    /// that tier's coordinator models are ranked by provider usage (an
    /// exhausted route is skipped, a hot one goes last, and a known cool route
    /// outranks unknown usage. Equal readings follow configured order. The
    /// effort is the tier target inside that
    /// tier's coordinator range. The models come from the coordinator list, or
    /// from the worker tiers for a legacy profile without one. `None` when no
    /// model of any of those tiers is usable.
    pub fn sprint_route(&self, complexity: &str) -> CoreResult<Option<Value>> {
        let order: &[&str] = match complexity {
            "low" => &["light", "standard"],
            "high" => &["flagship", "deep"],
            _ => &["standard", "deep", "light"],
        };
        for tier in order {
            let mut options = Vec::new();
            for c in self.candidates.iter().filter(|c| {
                self.allowed(c, false)
                    && !c.route_id().is_empty()
                    && self.coordinator_placed(c).contains(tier)
            }) {
                let Ok(efforts) = self.coordinator_permitted(c, tier) else {
                    continue;
                };
                if efforts.is_empty() {
                    continue;
                }
                let (usage, exhausted) = self.usage_state(c)?;
                if exhausted {
                    continue;
                }
                options.push((c, usage, efforts));
            }
            options.sort_by(|a, b| {
                hot(a.1)
                    .cmp(&hot(b.1))
                    .then_with(|| match (a.1, b.1) {
                        (Some(a), Some(b)) => a.total_cmp(&b),
                        (Some(_), None) => std::cmp::Ordering::Less,
                        (None, Some(_)) => std::cmp::Ordering::Greater,
                        (None, None) => std::cmp::Ordering::Equal,
                    })
                    .then_with(|| {
                        let position = |c: &Candidate| {
                            self.coordinator_list().and_then(|list| {
                                list.iter().position(|entry| {
                                    entry["engine"] == c.engine() && entry["model"] == c.model()
                                })
                            })
                        };
                        position(a.0).cmp(&position(b.0))
                    })
            });
            if let Some((c, usage, efforts)) = options.into_iter().next() {
                let target = match *tier {
                    "light" => "low",
                    "standard" => "medium",
                    _ => "high",
                };
                let effort = super::presentation::nearest_effort(&efforts, Some(target))
                    .unwrap_or(target)
                    .to_owned();
                return Ok(Some(json!({"routeId":c.route_id(),"engine":c.engine(),
                    "model":c.model(),"connectionId":c.connection_id(),"tier":tier,
                    "effort":effort,"complexity":complexity,"usedPercent":usage})));
            }
        }
        Ok(None)
    }
    /// Provider-reported purchased credits for a route's connection: `Some(true)`
    /// when the provider says credits are available (or unlimited) and `Some(false)`
    /// when it says none; `None` is unknown (no observation, or an engine that
    /// exposes no credit signal; only Codex rollouts carry one today). Returns the
    /// observation time with the state.
    pub(super) fn credits(&self, c: &Candidate) -> CoreResult<Option<(bool, f64)>> {
        if c.engine() != "codex-acp" {
            return Ok(None);
        }
        Ok(credits_in(&self.cached_windows(c)?))
    }
    /// One provider observation of a route's connection, read once for a decision:
    /// the plan usage and whether the route is exhausted (at or above 100% usage
    /// with no provider credits available; credits that are available are spent
    /// instead of blocking). Credits come from the same observation as the usage,
    /// so a decision never reads the provider state twice.
    pub(super) fn usage_state(&self, c: &Candidate) -> CoreResult<(Option<f64>, bool)> {
        let cached = self.cached_windows(c)?;
        let usage = self.usage_in(c, &cached);
        let covered = c.engine() == "codex-acp"
            && credits_in(&cached).is_some_and(|(available, _)| available);
        Ok((usage, usage.is_some_and(|u| u >= 100.0) && !covered))
    }
    fn cached_windows(&self, c: &Candidate) -> CoreResult<Value> {
        let cache = read(
            &self.environment.state.join("cortex/quota")
                .join(format!("{}.json", c.connection_id())),
            true,
        )?
        .unwrap_or(json!({}));
        let cached = if c.engine() == "codex-acp" {
            c.connection["credential_ref"]["path"]
                .as_str()
                .map(std::path::Path::new)
                .map(|home| super::codex_quota(&self.environment, c.connection_id(), home, &cache))
                .unwrap_or(json!({}))
        } else {
            cache
        };
        Ok(cached)
    }
    pub(super) fn usage(&self, c: &Candidate) -> CoreResult<Option<f64>> {
        Ok(self.usage_in(c, &self.cached_windows(c)?))
    }
    fn usage_in(&self, c: &Candidate, cached: &Value) -> Option<f64> {
        let mut used: Option<f64> = None;
        if let Some(windows) = cached.as_object() {
            for (name, w) in windows {
                if name.contains("overage")
                    || c.engine() == "claude-agent-acp" && name == "five_hour"
                {
                    continue;
                }
                if w["resets_at"].as_f64().is_some_and(|t| t <= now()) {
                    continue;
                }
                let association = self.rules["quota_windows"][c.engine()]
                    .as_array()
                    .and_then(|a| a.iter().find(|v| v["window"] == *name))
                    .map(|v| &v["models"]);
                if association.is_some_and(|a| a.is_array() && !contains(a, c.model())) {
                    continue;
                }
                if let Some(n) = w["used"]
                    .as_f64()
                    .filter(|n| n.is_finite() && *n >= 0.0 && *n <= 100.0)
                {
                    used = Some(used.map_or(n, |old| old.max(n)));
                }
            }
        }
        used
    }
    /// The one availability-hold decision shared by the route menu and every
    /// automatic route choice: the newest unexpired hold that still applies to this
    /// exact route, or `None` when the route is free of holds.
    ///
    /// `evidence.unavailable` carries every unexpired event newest first, so all of
    /// them are evaluated. A quota-limit event is skipped only when the provider's
    /// credits for this connection were observed available after the event (the
    /// credits are spent instead of blocking); that never hides an authentication,
    /// rate-limit or outage hold, which keeps blocking on its own terms. Credits
    /// that are unavailable, unknown or observed before the quota event leave the
    /// quota hold in force.
    fn blocked<'a>(&self, c: &Candidate, evidence: &'a Evidence) -> Option<&'a Value> {
        // The provider observation is read only when a matching quota event needs
        // it (never on the no-hold path), and at most once per decision.
        let mut credits: Option<Option<(bool, f64)>> = None;
        evidence.unavailable.iter().find(|v| {
            if v["connection_id"] != c.connection_id()
                || (!v["model"].is_null() && v["model"] != c.model())
            {
                return false;
            }
            if provider_unavailability(v) == Some("quota_exhausted") {
                let at = v["observed_at_ms"].as_f64().map(|ms| ms / 1000.0);
                let credits = *credits.get_or_insert_with(|| self.credits(c).ok().flatten());
                if let (Some((true, seen)), Some(at)) = (credits, at) {
                    if seen > at {
                        return false;
                    }
                }
            }
            // A successful native login recheck records an observed timestamp on
            // the exact connection. It clears only an older auth hold, never a
            // generic provider outage or an event without a bound observation.
            if v["reason"] == "engine_authentication_required" {
                let checked = c.connection["auth_observed_at_ms"].as_i64();
                let observed = v["observed_at_ms"].as_i64();
                return checked.zip(observed).is_none_or(|(checked, observed)| checked <= observed);
            }
            true
        })
    }
    fn attrs(&self, c: &Candidate) -> Value {
        let p = self.policy(c);
        let mut sources = json!({});
        for key in [
            "effort_floor",
            "max_effort",
            "effort_ladder",
            "tier_efforts",
            "also_standard_for",
            "preferred_for",
            "preferred_when",
            "request_names",
        ] {
            if !p[key].is_null() {
                sources[key] = json!("configured");
            }
        }
        let mut attrs = json!({"effort_floor":p["effort_floor"],"max_effort":p["max_effort"],
            "effort_ladder":p["effort_ladder"].as_array().cloned().unwrap_or_default(),
            "also_standard_for":kinds(&p["also_standard_for"]),"preferred_for":kinds(&p["preferred_for"]),
            "preferred_when":p["preferred_when"],"request_names":p["request_names"].as_array().cloned().unwrap_or_default(),
            "attribute_sources":sources});
        if !p["tier_efforts"].is_null() {
            attrs["tier_efforts"] = p["tier_efforts"].clone();
        }
        attrs
    }
    pub fn previews(&self, plan: &Value, evidence: &Evidence) -> CoreResult<Value> {
        let mut result = Vec::new();
        for n in plan["tasks"]
            .as_array()
            .ok_or(CoreError::Refused("invalid_plan"))?
        {
            let role = n["role"]
                .as_str()
                .ok_or(CoreError::Refused("invalid_plan"))?;
            let role = if role.starts_with("worker-") {
                role.into()
            } else {
                format!("worker-{role}")
            };
            let hint = n["model"].as_str().unwrap_or("auto");
            let kind = effective_kind(&self.rules, &role, n);
            if hint.contains('/')
                && !self.candidates.iter().any(|c| {
                    label(c) == hint && self.allowed(c, true) && !self.placed(c).is_empty()
                })
            {
                return refuse("unknown_model_hint");
            }
            let (grant, changed, _) = self.consent(&role, kind, hint, evidence);
            let tier = TIERS[node_tier(n, &role, n["complexity"].as_str().unwrap_or("normal"), false)];
            let mut item = json!({"node":n["id"],"model":hint,"tier_now":tier,"work_kind":kind,
                "preview_status":if hint=="auto"{"auto"}else{"pending_dispatch"}});
            if let Some(change) = changed {
                item["project_instruction_note"]=json!(format!("{} changed after this task started, so its model requirement for this role's work does not apply to this task; it applies from the next task.",change["path"].as_str().unwrap_or("")));
                item["project_instruction"] = change;
            }
            if let Some(grant) = grant {
                if grant["source"] == "project_instruction" {
                    item["preview_status"] = json!("pending_dispatch:project_instruction");
                    item["project_instruction"] = json!({"route":grant["family"],"path":grant["path"],"line":grant["line"],"matched":grant["matched"]});
                    if hint != grant["family"].as_str().unwrap_or("") {
                        item["preview_note"] = json!("The project's own instruction file requires this route for this role's work. It counts as the owner's request: dispatch uses it instead of this hint, ahead of pins, owner preferred models and usage, and refuses visibly rather than substituting when it cannot run.");
                    }
                } else {
                    item["preview_status"] = json!("pending_dispatch:user_request");
                    item["user_request"] = grant["source_ref"].clone();
                }
            } else if hint.contains('/') {
                let mut context = WorkerRouteContext::default();
                let chosen = match self.choose_with_context(
                    &role,
                    n,
                    evidence,
                    false,
                    None,
                    &mut context,
                ) {
                    Ok(chosen) => chosen,
                    Err(e)
                        if e.code()
                            == cortex_core::lifecycle::automatic::NO_MODEL_LISTED_FOR_WORK_KIND =>
                    {
                        item["preview_status"] = json!(e.code());
                        item["preview_note"] = context.block["message"].clone();
                        result.push(item);
                        continue;
                    }
                    Err(e) => return Err(e),
                };
                item["preview_status"] = chosen.decision["model_hint_status"].clone();
                if item["preview_status"] == "honoured" {
                    item["preview_status"] = json!("pending_dispatch");
                }
                if item["preview_status"] == "ignored:off_kind" {
                    item["preview_note"] = json!("The hinted model is not listed for this kind of work. Dispatch will rank the eligible listed models.");
                }
                if item["preview_status"] == "ignored:owner_preferred" {
                    let mut preferred = chosen.decision["purpose"]["preferred"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    preferred.sort_by_key(Value::to_string);
                    item["owner_preferred"] = json!(preferred);
                    item["preview_note"]=json!("The owner's preferred models for this work outrank this hint, so dispatch will choose one of owner_preferred; that is a legitimate route, not a mismatch to block on. Only a recorded user request for this exact route changes it.");
                }
            }
            result.push(item);
        }
        Ok(json!(result))
    }
    pub fn menu(&self, evidence: &Evidence) -> CoreResult<Value> {
        let mut menu = json!({"tiers":{"flagship":[],"deep":[],"standard":[],"light":[]},"roles":{},"role_work_kinds":{},
            "quota_window_policy":{"unmapped":"conservative_shared","rules":self.rules.get("quota_windows").cloned().unwrap_or(json!({}))},
            "affinity":{},"affinity_not_eligible":{},"affinity_source":{},"preferred":{},"preferred_when":{},
            "flagship":{"routes":[],"request_names":{},"rule":"escalation, or an exact route the user explicitly asked for in this task"},"stretch":[]});
        let mut eligible = BTreeSet::new();
        for c in self.candidates.iter().filter(|c| self.allowed(c, true)) {
            let label = label(c);
            let p = self.policy(c);
            let placed = self.placed(c);
            let reason = self.automatic(c);
            let (usage, exhausted) = self.usage_state(c)?;
            let blocked = self.blocked(c, evidence);
            for tier in &placed {
                let state = blocked
                    .map(|v| {
                        format!(
                            "unavailable_until:{}",
                            v["expires_at"].as_str().unwrap_or("")
                        )
                    })
                    .unwrap_or_else(|| {
                        if exhausted {
                            "exhausted".into()
                        } else {
                            "available".into()
                        }
                    });
                menu["tiers"][*tier].as_array_mut().unwrap().push(json!({"route":label,"engine":c.engine(),"model":c.model(),
                    "connection_id":c.connection_id(),"efforts":self.permitted(c,tier)?,"state":state,
                    "auto_eligible":reason.is_none(),"auto_reason":reason.unwrap_or("eligible"),"superseded_by":null,
                    "tier_source":"configured","tiers":placed,"selection":"listed","policy":self.attrs(c),
                    "quota":{"band":if usage.is_none(){"unknown"}else if hot(usage){"hot"}else{"cool"},"used_percent":usage}}));
            }
            if placed.contains(&"flagship") {
                menu["flagship"]["routes"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!(label));
                if p["request_names"].as_array().is_some_and(|a| !a.is_empty()) {
                    menu["flagship"]["request_names"][&label] = p["request_names"].clone();
                }
            }
            if reason.is_none() {
                eligible.insert(c.engine());
                if !p["preferred_when"].is_null() {
                    menu["preferred_when"][&label] =
                        json!({"when":p["preferred_when"],"work_kinds":kinds(&p["preferred_for"])});
                } else {
                    for kind in kinds(&p["preferred_for"]) {
                        if menu["preferred"].get(&kind).is_none() {
                            menu["preferred"][&kind] = json!([]);
                        }
                        menu["preferred"][&kind]
                            .as_array_mut()
                            .unwrap()
                            .push(json!(label));
                    }
                }
            }
            let ladder = p["effort_ladder"].as_array().cloned().unwrap_or_default();
            if placed.contains(&"light")
                && (!ladder.is_empty() || !kinds(&p["also_standard_for"]).is_empty())
            {
                let efforts = if ladder.is_empty() {
                    Value::Null
                } else {
                    json!({"light":ladder[0],"standard":ladder[1.min(ladder.len()-1)],"standard_escalated":ladder[2.min(ladder.len()-1)]})
                };
                menu["stretch"].as_array_mut().unwrap().push(json!({"route":label,"auto_eligible":reason.is_none(),
                    "effort_floor":p["effort_floor"],"efforts":efforts,"standard_work_kinds":kinds(&p["also_standard_for"]),
                    "standard_candidate_roles":ROLES.iter().map(|r|format!("worker-{r}")).filter(|r|!["worker-code-reviewer","worker-build-verification"].contains(&r.as_str())
                        && base_tier(r)>=2 && kind_in(&p["also_standard_for"],role_kind(r))).collect::<Vec<_>>(),
                    "never":"complexity high, deep or flagship work, deep roles"}));
            }
        }
        for kind in KINDS {
            let (a, configured) = self.affinity(kind);
            menu["affinity"][kind] = json!(a.filter(|a| eligible.contains(a)));
            if let Some(a) = a.filter(|a| !eligible.contains(a)) {
                menu["affinity_not_eligible"][kind] = json!(a);
            }
            menu["affinity_source"][kind] = json!(if configured {
                "routing.json"
            } else {
                "builtin"
            });
        }
        for role in cortex_core::lifecycle::plan::PLANNABLE_ROLES {
            let role = format!("worker-{role}");
            menu["role_work_kinds"][&role] = json!(role_kind(&role));
            menu["roles"][&role] = json!({"low":TIERS[node_tier(&Value::Null,&role,"low",false)],"normal":TIERS[node_tier(&Value::Null,&role,"normal",false)],"high":TIERS[node_tier(&Value::Null,&role,"high",false)]});
        }
        Ok(menu)
    }
    fn resolved(
        &self,
        c: &Candidate,
        tier: &str,
        effort: Option<&str>,
        basis: &'static str,
        mut decision: Value,
        escalated: bool,
        kind: &str,
    ) -> CoreResult<SelectedRoute> {
        let permitted = if effort.is_some() {
            self.efforts_any(c)?
        } else {
            self.permitted(c, tier)?
        };
        if effort.is_some_and(|e| !permitted.iter().any(|v| v == e)) {
            return refuse(if basis == "auto:user_request" {
                "user_requested_effort_unavailable"
            } else {
                "pinned_effort_unavailable"
            });
        }
        let ladder = self.policy(c)["effort_ladder"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let target = if effort.is_some() {
            effort.unwrap()
        } else if !ladder.is_empty()
            && (tier == "light" || kind_in(&self.policy(c)["also_standard_for"], kind))
        {
            ladder[(usize::from(tier != "light") + usize::from(escalated)).min(ladder.len() - 1)]
                .as_str()
                .unwrap()
        } else {
            match tier {
                "light" => "low",
                "standard" => "medium",
                _ => "high",
            }
        };
        // A review asks for at least its own effort target (`review_effort`), within
        // what the model permits (its floor up to its maximum).
        let position = |e: &str| EFFORTS.iter().position(|v| *v == e).unwrap_or(0);
        let target = match decision["review_route"]["effort_target"].as_str() {
            Some(review)
                if effort.is_none() && kind == "review" && position(review) > position(target) =>
            {
                EFFORTS[position(review)]
            }
            _ => target,
        };
        let selected_effort = effort.map(str::to_owned).or_else(|| {
            permitted
                .iter()
                .min_by_key(|e| {
                    let i = EFFORTS.iter().position(|v| v == &e.as_str()).unwrap_or(0);
                    let t = EFFORTS.iter().position(|v| v == &target).unwrap_or(0);
                    i.abs_diff(t)
                })
                .cloned()
        });
        let mut selected = self.selected(
            c,
            selected_effort.map_or(json!({}), |e| json!({"thought_level":e})),
            basis,
        )?;
        decision["chosen"] = json!(label(c));
        decision["chosen_connection_id"] = json!(c.connection_id());
        decision["tier"] = json!(tier);
        decision["rank_version"] = json!(15);
        selected.decision = decision;
        Ok(selected)
    }
    pub fn choose(
        &self,
        role: &str,
        node: &Value,
        evidence: &Evidence,
        escalated: bool,
        previous_engine: Option<&str>,
    ) -> CoreResult<SelectedRoute> {
        self.choose_with_context(
            role,
            node,
            evidence,
            escalated,
            previous_engine,
            &mut WorkerRouteContext::default(),
        )
    }

    pub(super) fn choose_with_context(
        &self,
        role: &str,
        node: &Value,
        evidence: &Evidence,
        escalated: bool,
        previous_engine: Option<&str>,
        context: &mut WorkerRouteContext,
    ) -> CoreResult<SelectedRoute> {
        context.block = Value::Null;
        if !ROLES.contains(&role.trim_start_matches("worker-")) {
            return refuse("unknown_session_role");
        }
        let role_name = role.trim_start_matches("worker-");
        let kind = effective_kind(&self.rules, role, node);
        if !KINDS.contains(&kind) {
            return refuse("invalid_work_kind");
        }
        let complexity = node["complexity"].as_str().unwrap_or("normal");
        if !["low", "normal", "high"].contains(&complexity) {
            return refuse("invalid_complexity");
        }
        let hint = node["model"].as_str().unwrap_or("auto");
        let (grant, changed, revocation) = self.consent(role, kind, hint, evidence);
        let mut decision = json!({"role":role,"model_hint":hint,"model_hint_reason":node["model_reason"],
            "role_tier":TIERS[node_tier(node,role,complexity,escalated)],"escalated":escalated});
        if let Some(changed) = changed {
            decision["project_instruction"] = changed;
        }
        if let Some(revocation) = revocation {
            decision["user_model_request"] = revocation;
        }
        if let Some(mut grant) = grant {
            if grant["effort_ambiguous"] == true {
                return refuse("user_requested_effort_ambiguous");
            }
            let route = grant["family"].as_str().unwrap();
            // Purpose requirements override a hint; non-purpose user consent is exact-hint only.
            let candidates: Vec<_> = self
                .candidates
                .iter()
                .filter(|c| {
                    label(c) == route
                        && self.allowed(c, true)
                        && self.blocked(c, evidence).is_none()
                })
                .collect();
            let mut matches = Vec::new();
            for c in candidates {
                let (u, exhausted) = self.usage_state(c)?;
                if !exhausted {
                    matches.push((c, u));
                }
            }
            matches.sort_by(|a, b| {
                hot(a.1)
                    .cmp(&hot(b.1))
                    .then_with(|| a.1.unwrap_or(0.0).total_cmp(&b.1.unwrap_or(0.0)))
            });
            let (c, _) = matches
                .first()
                .ok_or(CoreError::Refused("user_requested_route_unavailable"))?;
            let placed = self.placed(c);
            let tier = placed
                .first()
                .ok_or(CoreError::Refused("user_requested_route_unavailable"))?;
            let source = if grant["source"] == "project_instruction" {
                "project_instruction"
            } else {
                "user_request"
            };
            grant["status"] = json!("honoured");
            decision["basis"] = json!(source);
            decision["decided_by"] = json!(source);
            decision["model_hint_status"] = json!("honoured");
            decision["user_model_request"] = grant.clone();
            if source == "project_instruction" {
                decision["project_instruction"] = grant.clone();
            }
            return self.resolved(
                c,
                tier,
                grant["effort"].as_str(),
                "auto:user_request",
                decision,
                escalated,
                kind,
            );
        }
        let (affinity, configured) = self.affinity(kind);
        if kind == "implementation_frontend_design" && affinity.is_none() {
            return refuse("no_available_route");
        }
        let has_kind_list = self.rules["models"].as_object().is_some_and(|engines| {
            engines.values().any(|engine| {
                engine["policy"].as_object().is_some_and(|models| {
                    models.values().any(|p| kind_in(&p["preferred_for"], kind))
                })
            })
        });
        let pins = &self.rules["pin"];
        let exact_pin = pins.get(role).or_else(|| pins.get(role_name));
        let mut pin = exact_pin.or_else(|| pins.get("*")).and_then(Value::as_str);
        let mandatory_review = role_name == "code-reviewer";
        let consultant = role_name == "senior-consultant";
        let strict = has_kind_list || mandatory_review || consultant;
        if exact_pin.is_none() && (strict || escalated) {
            if let Some(wildcard) = pin {
                let route = wildcard.rsplit_once(':').map_or(wildcard, |(r, _)| r);
                let listed = route.split_once('/').is_some_and(|(engine, model)| {
                    kind_in(
                        &self.rules["models"][engine]["policy"][model]["preferred_for"],
                        kind,
                    )
                });
                if !listed {
                    decision["wildcard_pin_status"] = json!("ignored:off_kind");
                    pin = None;
                }
            }
        }
        if let Some(pin) = pin {
            let (route, effort) = pin
                .rsplit_once(':')
                .map_or((pin, None), |(r, e)| (r, Some(e)));
            let mut candidates = Vec::new();
            for c in self.candidates.iter().filter(|c| {
                label(c) == route
                    && self.allowed(c, true)
                    && self.blocked(c, evidence).is_none()
                    && (kind != "implementation_frontend_design" || Some(c.engine()) == affinity)
            }) {
                let (usage, exhausted) = self.usage_state(c)?;
                if !exhausted {
                    candidates.push((c, usage));
                }
            }
            candidates.sort_by(|a, b| {
                hot(a.1)
                    .cmp(&hot(b.1))
                    .then_with(|| a.1.unwrap_or(0.0).total_cmp(&b.1.unwrap_or(0.0)))
            });
            let (c, _) = candidates
                .first()
                .ok_or(CoreError::Refused("pinned_route_unavailable"))?;
            let placed = self.placed(c);
            let tier = placed.first().ok_or(CoreError::Refused("policy_missing"))?;
            if *tier == "flagship" && !escalated {
                return refuse("pinned_route_unavailable");
            }
            decision["basis"] = json!("pin");
            decision["decided_by"] = json!("pin");
            decision["model_hint_status"] = json!(if hint == "auto" {
                "auto"
            } else if escalated {
                "ignored:escalated"
            } else {
                "ignored:pinned"
            });
            let permitted = self.efforts_any(c)?;
            let automatic_tier = TIERS[node_tier(node, role, complexity, escalated)];
            let ladder = self.policy(c)["effort_ladder"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let target = if !ladder.is_empty() && placed.contains(&"light") {
                ladder[(usize::from(automatic_tier != "light") + usize::from(escalated))
                    .min(ladder.len() - 1)]
                .as_str()
                .unwrap()
            } else {
                match automatic_tier {
                    "light" => "low",
                    "standard" => "medium",
                    _ => "high",
                }
            };
            let automatic = permitted
                .iter()
                .min_by_key(|e| {
                    EFFORTS
                        .iter()
                        .position(|v| v == &e.as_str())
                        .unwrap_or(0)
                        .abs_diff(EFFORTS.iter().position(|v| *v == target).unwrap_or(0))
                })
                .map(String::as_str);
            if effort.is_none() && !ladder.is_empty() && !permitted.iter().any(|e| e == target) {
                return refuse("model_effort_policy_unsupported");
            }
            decision["effort_basis"] = json!(if effort.is_some() {
                "pin:explicit_effort"
            } else {
                "pin"
            });
            return self.resolved(
                c,
                tier,
                effort.or(automatic),
                "auto:pin",
                decision,
                escalated,
                kind,
            );
        }
        let listed = |c: &Candidate| kind_in(&self.policy(c)["preferred_for"], kind);
        let allowed_automatically =
            |c: &Candidate| self.allowed(c, true) && self.automatic(c).is_none();
        let base_role_tier = node_tier(node, role, complexity, false);
        let mut role_tier = node_tier(node, role, complexity, escalated);
        // The owner names the senior consultant's models explicitly (Preferred work:
        // consultation); their tier never excludes them, so Frontier-only models qualify.
        if consultant && kind == "consultation" {
            role_tier = 0;
        }
        let stretch_allowed = base_tier(role) >= 2 && complexity != "high" && base_role_tier == 2;
        let stretches = |c: &Candidate| {
            stretch_allowed
                && self.placed(c).contains(&"light")
                && kind_in(&self.policy(c)["also_standard_for"], kind)
        };
        let serves = |c: &Candidate, tier: &str| {
            self.placed(c).contains(&tier) || tier == "standard" && stretches(c)
        };
        let supported = |c: &Candidate, tier: &str| self.permitted(c, tier).is_ok();
        let held = |c: &Candidate| {
            context
                .held
                .iter()
                .any(|key| key.0 == c.engine() && key.1 == c.connection_id() && key.2 == c.model())
        };
        let mut usable = Vec::new();
        let mut unavailable = Vec::new();
        let mut non_availability_block = false;
        for c in self
            .candidates
            .iter()
            .filter(|c| allowed_automatically(c) && (!strict || listed(c)))
        {
            let tiers = tier_order(role_tier);
            if !tiers.iter().any(|t| serves(c, t)) {
                continue;
            }
            if strict && !tiers.iter().any(|t| serves(c, t) && supported(c, t)) {
                non_availability_block = true;
                continue;
            }
            // The same hold decision as the route menu: a quota event superseded by
            // newer available credits is skipped, every other hold still blocks.
            let blocked = self.blocked(c, evidence);
            let (usage, availability) = if let Some(event) = blocked {
                (None, provider_unavailability(event))
            } else if strict && held(c) {
                (None, Some("provider_hold"))
            } else {
                let (usage, exhausted) = self.usage_state(c)?;
                (usage, exhausted.then_some("quota_exhausted"))
            };
            if let Some(reason) = availability {
                unavailable.push(
                    json!({"route":label(c),"connection_id":c.connection_id(),"reason":reason}),
                );
            } else if blocked.is_some() {
                non_availability_block = true;
            } else {
                usable.push((c, usage));
            }
        }
        if escalated
            && usable
                .iter()
                .any(|(c, _)| stretches(c) && supported(c, "standard"))
        {
            role_tier = 2;
        }

        let mut order = tier_order(role_tier);
        let target = TIERS[role_tier];
        decision["work_kind_policy"] = json!({
            "work_kind": kind, "target_tier": target,
            "owner_list_exists": has_kind_list,
            "mode": if strict { "listed_only" } else { "no_owner_list" }
        });

        // Availability failover is exceptional, not a quality escalation: an
        // otherwise eligible listed route must have positive availability
        // evidence and no reachable listed route may be blocked for other reasons.
        let mut failover = false;
        if strict
            && usable.is_empty()
            && !consultant
            && !non_availability_block
            && !unavailable.is_empty()
        {
            let mut alternatives = Vec::new();
            for tier in order.iter().copied().filter(|tier| {
                let index = TIERS.iter().position(|t| t == tier).unwrap();
                index.abs_diff(role_tier) <= 1 && (index != 0 || role_tier == 0)
            }) {
                for c in self.candidates.iter().filter(|c| {
                    allowed_automatically(c)
                        && !listed(c)
                        && self.placed(c).contains(&tier)
                        && (target == "flagship" || !self.placed(c).contains(&"flagship"))
                        && supported(c, tier)
                        && self.blocked(c, evidence).is_none()
                        && !held(c)
                }) {
                    let (usage, exhausted) = self.usage_state(c)?;
                    if !exhausted {
                        alternatives.push((tier, c, usage));
                    }
                }
            }
            // Prefer an independent model across the permitted fallback tiers.
            // The remaining order is the existing target-then-adjacent tier order.
            if mandatory_review {
                let authors = node["avoid_routes"].as_array();
                let authored = |c: &Candidate| authors.is_some_and(|routes|
                    routes.iter().any(|r| r["model"].as_str() == Some(c.model())));
                if alternatives.iter().any(|(_, c, _)| !authored(c)) {
                    alternatives.retain(|(_, c, _)| !authored(c));
                }
            }
            if let Some(&(tier, _, _)) = alternatives.first() {
                let index = TIERS.iter().position(|t| *t == tier).unwrap();
                order = &TIERS[index..=index];
                usable.extend(alternatives.into_iter()
                    .filter(|(t, _, _)| *t == tier).map(|(_, c, usage)| (c, usage)));
                failover = true;
                decision["work_kind_policy"]["mode"] = json!("availability_failover");
                decision["availability_failover"] = json!({
                    "work_kind":kind,"target_tier":target,"fallback_tier":tier,
                    "unavailable_listed_routes":unavailable,
                });
            }
        }
        if strict && usable.is_empty() {
            context.block = json!({
                "work_kind":kind,"target_tier":target,"owner_list_exists":has_kind_list,
                "message":format!("No usable model is listed for {kind} work (target tier: {target})."),
            });
            return refuse(cortex_core::lifecycle::automatic::NO_MODEL_LISTED_FOR_WORK_KIND);
        }
        let purpose = |c: &Candidate| {
            let p = self.policy(c);
            if p["preferred_when"].is_null() || kind == "implementation_frontend_design" {
                kind_in(&p["preferred_for"], kind)
            } else {
                !escalated
                    && hint == label(c)
                    && (kinds(&p["preferred_for"]).is_empty() || kind_in(&p["preferred_for"], kind))
            }
        };

        let matches_hint = |c: &Candidate| hint == label(c) || hint == c.engine();
        let off_kind_hint = strict
            && !failover
            && !usable.iter().any(|(c, _)| matches_hint(c))
            && self
                .candidates
                .iter()
                .any(|c| matches_hint(c) && !listed(c));
        let mut review_hint_dropped = None;
        if kind == "review" && failover && !mandatory_review {
            // Keep the required review effort. Independence is reported for
            // the actual choice, but does not diversify an off-list fallback.
            let (rerun, effort) = review_effort(node);
            decision["review_route"] = json!({
                "rule":"availability_failover","rerun":rerun,"effort_target":effort
            });
        } else if kind == "review" {
            let hinted_before = usable.iter().any(|(c, _)| matches_hint(c));
            decision["review_route"] = review_candidates(&mut usable, node, strict);
            if hinted_before && !usable.iter().any(|(c, _)| matches_hint(c)) {
                review_hint_dropped = Some("ignored:review_independence");
            }
        } else if let Some(avoid) = node["avoid_routes"]
            .as_array()
            .filter(|a| !failover && !a.is_empty())
        {
            // Other independence-constrained work: leave only routes on another model when
            // one exists, then prefer another engine among them.
            let models: BTreeSet<&str> = avoid.iter().filter_map(|a| a["model"].as_str()).collect();
            let engines: BTreeSet<&str> =
                avoid.iter().filter_map(|a| a["engine"].as_str()).collect();
            if usable.iter().any(|(c, _)| !models.contains(c.model())) {
                usable.retain(|(c, _)| !models.contains(c.model()));
                if usable.iter().any(|(c, _)| !engines.contains(c.engine())) {
                    usable.retain(|(c, _)| !engines.contains(c.engine()));
                }
            }
        }
        let meaningfully_worse =
            |preferred: &Vec<(&Candidate, Option<f64>)>, all: &Vec<(&Candidate, Option<f64>)>| {
                let p = preferred
                    .iter()
                    .map(|(_, v)| *v)
                    .collect::<Option<Vec<_>>>();
                let all = all.iter().map(|(_, v)| *v).collect::<Option<Vec<_>>>();
                match (p, all) {
                    (Some(p), Some(all)) if !p.is_empty() && !all.is_empty() => {
                        let p = p.into_iter().fold(f64::INFINITY, f64::min);
                        let best = all.into_iter().fold(f64::INFINITY, f64::min);
                        p >= 95.0 && p - best > 10.0
                    }
                    _ => false,
                }
            };
        if kind == "implementation_frontend_design" {
            if usable
                .iter()
                .any(|(c, _)| Some(c.engine()) == affinity && order.iter().any(|t| serves(c, t)))
            {
                usable.retain(|(c, _)| Some(c.engine()) == affinity);
            }
            let preferred: Vec<_> = usable
                .iter()
                .filter(|(c, _)| purpose(c) && order.iter().any(|t| serves(c, t)))
                .cloned()
                .collect();
            if !preferred.is_empty() && !meaningfully_worse(&preferred, &usable) {
                usable = preferred;
            }
        }
        for tier in order {
            let mut candidates: Vec<_> = usable
                .iter()
                .filter(|(c, _)| failover || serves(c, tier) && (!strict || supported(c, tier)))
                .cloned()
                .collect();
            if candidates.is_empty() {
                continue;
            }
            let preferred: Vec<_> = candidates
                .iter()
                .filter(|(c, _)| purpose(c))
                .cloned()
                .collect();
            let purpose_active =
                !preferred.is_empty() && !meaningfully_worse(&preferred, &candidates);
            let hinted: Vec<_> = candidates
                .iter()
                .filter(|(c, _)| hint == label(c) || hint == c.engine())
                .cloned()
                .collect();
            let hint_active = !escalated
                && !hinted.is_empty()
                && !(hinted.iter().all(|(_, u)| hot(*u))
                    && candidates.iter().any(|(_, u)| !hot(*u)));
            let provider = node["provider"].as_str().filter(|s| *s != "auto");
            let provider_candidates: Vec<_> = candidates
                .iter()
                .filter(|(c, _)| Some(c.engine()) == provider)
                .cloned()
                .collect();
            let provider_active = provider.is_some()
                && !provider_candidates.is_empty()
                && !meaningfully_worse(&provider_candidates, &candidates);
            let configured_preferred = !failover
                && self.rules["models"].as_object().is_some_and(|engines| {
                    engines.iter().any(|(engine, config)| {
                        config["tiers"].as_object().is_some_and(|models| {
                            models.iter().any(|(model, ts)| {
                                let p = &config["policy"][model];
                                tiers(ts).contains(tier)
                                    && (!strict || kind_in(&p["preferred_for"], kind))
                                    && if p["preferred_when"].is_null()
                                        || kind == "implementation_frontend_design"
                                    {
                                        kind_in(&p["preferred_for"], kind)
                                    } else {
                                        !escalated
                                            && hint == format!("{engine}/{model}")
                                            && (kinds(&p["preferred_for"]).is_empty()
                                                || kind_in(&p["preferred_for"], kind))
                                    }
                            })
                        })
                    })
                });
            let usage_scope = if purpose_active {
                preferred.clone()
            } else if configured_preferred {
                Vec::new()
            } else {
                candidates.clone()
            };
            let usage_active =
                !usage_scope.is_empty() && usage_scope.iter().all(|(_, u)| u.is_some());
            let key = |(c, u): &(&Candidate, Option<f64>)| {
                (
                    u8::from(!(provider_active && Some(c.engine()) == provider)),
                    u8::from(!(purpose_active && purpose(c))),
                    u8::from(!(hint_active && (hint == label(c) || hint == c.engine()))),
                    u8::from(hot(*u)),
                    u8::from(
                        !(escalated
                            && !failover
                            && previous_engine.is_some_and(|e| e != c.engine())),
                    ),
                    u8::from(Some(c.engine()) != affinity),
                )
            };
            candidates.sort_by(|a, b| {
                key(a)
                    .cmp(&key(b))
                    .then_with(|| {
                        let usage = |x: &(&Candidate, Option<f64>)| {
                            if usage_active
                                && usage_scope
                                    .iter()
                                    .any(|(c, _)| c.route_id() == x.0.route_id())
                            {
                                x.1.unwrap_or(0.0)
                            } else {
                                0.0
                            }
                        };
                        usage(a).total_cmp(&usage(b))
                    })
                    .then_with(|| {
                        self.candidates
                            .iter()
                            .position(|c| c.route_id() == a.0.route_id())
                            .cmp(
                                &self
                                    .candidates
                                    .iter()
                                    .position(|c| c.route_id() == b.0.route_id()),
                            )
                    })
            });
            let c = candidates[0].0;
            let decided_by = if candidates.len() == 1 {
                "only_candidate"
            } else {
                let a = key(&candidates[0]);
                let b = key(&candidates[1]);
                if a.0 != b.0 {
                    "preference"
                } else if a.1 != b.1 {
                    "purpose"
                } else if a.2 != b.2 {
                    "hint"
                } else if a.3 != b.3 {
                    "quota"
                } else if a.4 != b.4 {
                    "diversify"
                } else if a.5 != b.5 {
                    "affinity"
                } else if usage_active && candidates[0].1 != candidates[1].1 {
                    "used_percent"
                } else {
                    "engine_order"
                }
            };
            decision["decided_by"] = json!(decided_by);
            decision["used_percent_compared"] = json!(usage_active);
            decision["role_tier"] = json!(TIERS[role_tier]);
            if hint != "auto"
                && self
                    .candidates
                    .iter()
                    .any(|c| label(c) == hint && self.placed(c).contains(&"flagship"))
                && decision.get("user_model_request").is_none()
            {
                decision["user_model_request"] = json!({"status":"not_requested_by_user"});
            }
            let hint_status = if hint == "auto" {
                "auto"
            } else if escalated {
                "ignored:escalated"
            } else if off_kind_hint && !purpose_active {
                "ignored:off_kind"
            } else if off_kind_hint
                || purpose_active && !hinted.is_empty() && !hinted.iter().any(|(c, _)| purpose(c))
            {
                "ignored:owner_preferred"
            } else if let Some(reason) = review_hint_dropped.filter(|_| hinted.is_empty()) {
                reason
            } else if hint_active {
                "honoured"
            } else if !hinted.is_empty() {
                "ignored:near_quota_limit"
            } else {
                "ignored:tier_mismatch"
            };
            decision["model_hint_status"] = json!(hint_status);
            decision["basis"] = json!(if failover {
                "availability_failover"
            } else {
                "rank"
            });
            decision["affinity"] = json!({"work_kind":kind,"engine":affinity,"source":if configured{"routing.json"}else{"default"}});
            decision["purpose"] = json!({"work_kind":kind,"status":if purpose_active{"honoured"}else if preferred.is_empty(){"none"}else{"ignored:near_quota_limit"},
                "preferred":preferred.iter().map(|(c,_)|label(c)).collect::<Vec<_>>()});
            decision["usage"] = json!({"compared":usage_active,"active":usage_active,"status":if usage_active{"active"}else if configured_preferred{"not_applied:owner_preferred_unavailable"}else{"unavailable"},
                "scope":if purpose_active{"preferred"}else if configured_preferred{"none"}else{"all"},"threshold":95,"role":"tie_breaker"});
            decision["candidates"]=json!(candidates.iter().map(|(c,u)|json!({"route":label(c),"connection_id":c.connection_id(),"used_percent":u})).collect::<Vec<_>>());
            let basis = if failover {
                "auto:availability_failover"
            } else {
                "auto"
            };
            return self.resolved(c, tier, None, basis, decision, escalated, kind);
        }
        refuse("no_available_route")
    }
}
