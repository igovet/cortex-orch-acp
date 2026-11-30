//! Machine-owned auxiliary model choices, separate from presets and routing profiles.
use super::*;
use crate::native_routes::{
    read_bytes,
    short_text::{auxiliary_document, FILE},
    RouteEnvironment, RouteResolver,
};

const SURFACE: &str = "auxiliary_models";

pub(in crate::machine) fn project(environment: &RouteEnvironment, view: &mut Value) {
    let path = environment.config.join("cortex").join(FILE);
    let overrides = read_bytes(&path, true).and_then(|bytes| {
        let value = auxiliary_document(bytes.as_deref())?;
        Ok((value, token(bytes.as_deref())))
    });
    // A broken optional document doesn't hide all Settings and is never
    // presented as a writable empty one.
    let Ok((overrides, revision)) = overrides else {
        view["config"]["auxiliaryModels"] = json!({
            "options": [], "automatic": null,
            "problem": "Auxiliary model settings could not be read safely. No choices were changed."
        });
        return;
    };
    let resolver = RouteResolver::load_machine(environment.clone()).ok();
    let automatic = resolver
        .as_ref()
        .and_then(|r| r.short_text_route(&Value::Null))
        .map(|(route, selected)| {
            json!({"engine": route.engine, "model": route.model,
            "effort": selected.parameters.get("thought_level")})
        });
    let options = resolver
        .as_ref()
        .map(RouteResolver::auxiliary_options)
        .unwrap_or_default();
    let revision_number = revision
        .get(7..19)
        .and_then(|hex| u64::from_str_radix(hex, 16).ok())
        .unwrap_or(0);
    view["tokens"][SURFACE] = json!(revision);
    view["config"]["revisions"][SURFACE] = json!(revision_number);
    view["config"]["surfaces"][SURFACE] = overrides;
    view["config"]["auxiliaryModels"] = json!({"options":options,"automatic":automatic});
}

pub(in crate::machine) fn save(config: &crate::Config, params: &Value) -> Result<Value> {
    let resolver = std::cell::OnceCell::new();
    save_with(config, params, |environment, choice| {
        resolver
            .get_or_init(|| RouteResolver::load_machine(environment.clone()).ok())
            .as_ref()
            .is_some_and(|resolver| resolver.accepts_auxiliary_choice(choice))
    })
}

pub(super) fn save_with(
    config: &crate::Config,
    params: &Value,
    accepts: impl Fn(&RouteEnvironment, &Value) -> bool,
) -> Result<Value> {
    let value = &params["value"];
    workspace_protocol::validate("AuxiliaryModelOverrides", value).map_err(|_| {
        refuse(
            "invalid_auxiliary_models",
            "Choose an exact engine, model and effort for a known auxiliary job.",
        )
    })?;
    if !params["tokens"][SURFACE].is_string() {
        return Err(refuse(
            "invalid_expected_revision",
            "Read the auxiliary settings before saving.",
        ));
    }
    let expected = expected(params, SURFACE)?;
    let environment = super::super::config_read::environment(config)?;
    environment
        .validate()
        .map_err(|e| refuse(e.code(), "Settings roots unavailable."))?;
    let folder = environment.config.join("cortex");
    let _lock = owner_lock(&folder)?;
    let path = folder.join(FILE);
    let before = read_bytes(&path, true).map_err(|e| {
        refuse(
            e.code(),
            "Auxiliary model settings could not be read safely.",
        )
    })?;
    check(SURFACE, &expected, &token(before.as_deref()))?;
    let current = auxiliary_document(before.as_deref())
        .map_err(|e| refuse(e.code(), "Saved auxiliary model settings are invalid."))?;
    for (purpose, choice) in value.as_object().unwrap() {
        if current[purpose] != *choice && !accepts(&environment, choice) {
            return Err(refuse(
                "auxiliary_route_unavailable",
                "Choose an enabled model and an effort advertised by its native connection. Nothing was saved.",
            ));
        }
    }
    if current == *value {
        return Ok(json!({"surface":SURFACE,"revision":expected,"changed":false}));
    }
    // Recheck the read before replacement; other Settings writers use the
    // same owner lock, and an out-of-band edit must not be overwritten.
    let observed = read_bytes(&path, true).map_err(|e| {
        refuse(
            e.code(),
            "Auxiliary model settings could not be reread safely.",
        )
    })?;
    check(SURFACE, &expected, &token(observed.as_deref()))?;
    let body = serde_json::to_vec_pretty(value).map_err(|_| {
        refuse(
            "invalid_auxiliary_models",
            "Invalid auxiliary model settings.",
        )
    })?;
    replace(&path, &body)?;
    Ok(json!({"surface":SURFACE,"revision":token(Some(&body)),"changed":true}))
}
