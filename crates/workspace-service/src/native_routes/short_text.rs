//! Choose a qualified, enabled native route for one auxiliary model call.
//! An override is exact; Automatic prefers the light Codex Luna route and never
//! promotes to a heavier tier. Plan usage only ranks otherwise eligible routes.
use super::{presentation, Candidate, RouteResolver, SelectedRoute};
use cortex_core::{CoreError, CoreResult};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

const TIER_ORDER: [&str; 4] = ["light", "standard", "deep", "flagship"];
pub const ONE_SHOT_ENGINES: [&str; 2] = ["claude-agent-acp", "codex-acp"];
pub(crate) const FILE: &str = "auxiliary-models.json";
const LUNA: &str = "gpt-6-luna";
const HOT: f64 = 95.0;

/// Non-secret diagnostic identity. An unknown usage reading is never zero.
#[derive(Clone, Debug, PartialEq)]
pub struct ShortTextRoute {
    pub engine: String,
    pub model: String,
    pub connection: String,
    pub tier: &'static str,
    pub used: Option<f64>,
    pub reason: &'static str,
}

fn usage_order(used: Option<f64>) -> (u8, u64) {
    match used {
        Some(n) if n < HOT => (0, n.to_bits()),
        None => (1, 0),
        Some(n) => (2, n.to_bits()),
    }
}

fn effort_rank(value: &str) -> (usize, String) {
    match value {
        "none" => (0, value.into()),
        "minimal" => (1, value.into()),
        _ => {
            let (rank, name) = presentation::effort_rank(value);
            (rank + 2, name)
        }
    }
}

fn candidate_efforts(candidate: &Candidate) -> Vec<String> {
    let mut efforts = presentation::efforts(candidate);
    efforts.sort_by_key(|e| effort_rank(e));
    efforts
}

fn matches_effort(efforts: &[String], effort: &Value) -> bool {
    if effort.is_null() {
        efforts.is_empty()
    } else {
        effort
            .as_str()
            .is_some_and(|v| efforts.iter().any(|e| e == v))
    }
}

pub(crate) fn auxiliary_document(bytes: Option<&[u8]>) -> CoreResult<Value> {
    let invalid = |_| CoreError::Refused("invalid_auxiliary_models");
    let overrides = bytes
        .map(serde_json::from_slice)
        .transpose()
        .map_err(invalid)?
        .unwrap_or_else(|| json!({}));
    workspace_protocol::validate("AuxiliaryModelOverrides", &overrides)
        .map_err(|_| CoreError::Refused("invalid_auxiliary_models"))?;
    Ok(overrides)
}

impl RouteResolver {
    pub(crate) fn auxiliary_overrides(&self) -> CoreResult<Value> {
        let bytes = super::read_bytes(&self.environment.config.join("cortex").join(FILE), true)?;
        auxiliary_document(bytes.as_deref())
    }

    fn auxiliary_candidates(&self) -> impl Iterator<Item = (&Candidate, usize)> {
        self.candidates.iter().filter_map(|c| {
            if !ONE_SHOT_ENGINES.contains(&c.engine())
                || !self.allowed(c, false)
                || c.connection["credential_ref"]["kind"] != "engine_native_dir"
            {
                return None;
            }
            let placed = self.placed(c);
            let tier = TIER_ORDER.iter().position(|t| placed.contains(t))?;
            Some((c, tier))
        })
    }

    pub(crate) fn accepts_auxiliary_choice(&self, choice: &Value) -> bool {
        self.auxiliary_candidates().any(|(c, _)| {
            choice["engine"] == c.engine()
                && choice["model"] == c.model()
                && matches_effort(&candidate_efforts(c), &choice["effort"])
        })
    }

    /// Only choices with an observed candidate. Efforts are merged for the
    /// same engine/model across native accounts; dispatch rechecks the pair.
    pub(crate) fn auxiliary_options(&self) -> Vec<Value> {
        let mut models = BTreeMap::<_, BTreeSet<Option<String>>>::new();
        for (c, _) in self.auxiliary_candidates() {
            let options = models.entry((c.engine(), c.model())).or_default();
            let efforts = candidate_efforts(c);
            if efforts.is_empty() {
                options.insert(None);
            } else {
                options.extend(efforts.into_iter().map(Some));
            }
        }
        models
            .into_iter()
            .map(|((engine, model), efforts)| {
                let mut efforts: Vec<_> = efforts.into_iter().collect();
                efforts.sort_by_key(|e| e.as_deref().map(effort_rank));
                json!({"engine":engine,"model":model,"efforts":efforts})
            })
            .collect()
    }

    pub(crate) fn short_text_route(
        &self,
        choice: &Value,
    ) -> Option<(ShortTextRoute, SelectedRoute)> {
        let automatic = choice.is_null();
        let (c, tier, used, efforts, luna) = self
            .auxiliary_candidates()
            .filter_map(|(c, tier)| {
                let efforts = candidate_efforts(c);
                if automatic {
                    if tier != 0 || self.automatic(c).is_some() {
                        return None;
                    }
                } else if choice["engine"] != c.engine()
                    || choice["model"] != c.model()
                    || !matches_effort(&efforts, &choice["effort"])
                {
                    return None;
                }
                let used = self.usage(c).ok().flatten();
                let luna = c.engine() == "codex-acp" && c.model() == LUNA;
                Some((c, tier, used, efforts, luna))
            })
            .min_by_key(|(c, _, used, efforts, luna)| {
                let effort = if automatic {
                    efforts.first().map_or(usize::MAX, |e| effort_rank(e).0)
                } else {
                    0
                };
                (
                    !luna,
                    effort,
                    usage_order(*used),
                    c.engine(),
                    c.model(),
                    c.connection_id(),
                )
            })?;
        let effort = if automatic {
            efforts.first().map(String::as_str)
        } else {
            choice["effort"].as_str()
        };
        let parameters = effort.map_or_else(|| json!({}), |e| json!({"thought_level":e}));
        let selected = self.selected(c, parameters, "short_text").ok()?;
        let reason = if !automatic {
            "owner_choice"
        } else if luna {
            "preferred_light_luna"
        } else {
            "light_fallback"
        };
        Some((
            ShortTextRoute {
                engine: c.engine().into(),
                model: c.model().into(),
                connection: c.connection_id().into(),
                tier: TIER_ORDER[tier],
                used,
                reason,
            },
            selected,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_routes::RouteEnvironment;

    pub(crate) fn candidate(engine: &str, model: &str, efforts: &[&str]) -> Candidate {
        let pairs: Vec<_> = efforts.iter().map(|e| ["thought_level", *e]).collect();
        Candidate {
            connection: json!({"id":"cn_000000000001","credential_ref":{"kind":"engine_native_dir"}}),
            entry: json!({"route":{"engine":engine,"model":model,"supported_parameters":pairs}}),
        }
    }

    #[test]
    fn short_text_uses_luna_then_a_light_route_but_never_a_heavier_default() {
        let mut resolver = RouteResolver {
            environment: RouteEnvironment {
                home: "/nonexistent".into(),
                config: "/nonexistent".into(),
                state: "/nonexistent".into(),
                routing_override: None,
            },
            rules: json!({
                "enabled":{"claude-agent-acp":["haiku","opus","manual"],"codex-acp":[LUNA]},
                "models":{
                    "claude-agent-acp":{"tiers":{"haiku":["light"],"opus":["flagship"],"manual":["light"]},"auto":["haiku","opus"]},
                    "codex-acp":{"tiers":{"gpt-6-luna":["light"]},"auto":[LUNA]}
                }
            }),
            defaults: json!({}),
            candidates: vec![
                candidate("codex-acp", LUNA, &["high", "medium", "minimal"]),
                candidate("claude-agent-acp", "haiku", &["low"]),
                candidate("claude-agent-acp", "manual", &["low"]),
                candidate("claude-agent-acp", "opus", &["low", "high"]),
                candidate("codex-acp", "disabled", &["low"]),
            ],
        };
        let (route, selected) = resolver.short_text_route(&Value::Null).unwrap();
        assert_eq!(
            (route.model.as_str(), route.reason),
            (LUNA, "preferred_light_luna")
        );
        assert_eq!(selected.parameters["thought_level"], "minimal");

        resolver.rules["deny"] = json!([format!("codex-acp/{LUNA}")]);
        let (route, _) = resolver.short_text_route(&Value::Null).unwrap();
        assert_eq!(
            (route.model.as_str(), route.reason),
            ("haiku", "light_fallback")
        );

        let chosen = json!({"engine":"claude-agent-acp","model":"opus","effort":"high"});
        let (route, selected) = resolver.short_text_route(&chosen).unwrap();
        assert_eq!(
            (route.model.as_str(), route.reason),
            ("opus", "owner_choice")
        );
        assert_eq!(selected.parameters["thought_level"], "high");

        resolver.rules["enabled"]["claude-agent-acp"] = json!(["manual", "opus"]);
        assert!(resolver.short_text_route(&Value::Null).is_none());
        assert!(resolver
            .short_text_route(&json!({"engine":"claude-agent-acp","model":"haiku","effort":"low"}))
            .is_none());
        assert!(resolver
            .short_text_route(
                &json!({"engine":"claude-agent-acp","model":"opus","effort":"medium"})
            )
            .is_none());
        let options = resolver.auxiliary_options();
        assert_eq!(
            options,
            vec![
                json!({"engine":"claude-agent-acp","model":"manual","efforts":["low"]}),
                json!({"engine":"claude-agent-acp","model":"opus","efforts":["low","high"]}),
            ]
        );
    }
}
