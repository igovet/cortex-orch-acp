//! `release_verification_set`: the coordinator chooses the task's release-verification
//! level from the task content. The argument contract lives in the advertised schema.
//! The first choice is final: the runtime binds it once and refuses a second one, so
//! a level the owner or an earlier call already set is never changed by a model.
use cortex_core::{
    channels::{self, Credential},
    lifecycle::{self, release_qualification::{self, Channel, Policy, Profile}},
    store::executor::StoreExecutor,
    CoreError, CoreResult, TaskState,
};
use serde_json::{json, Value};
use std::sync::Arc;

pub(super) const TOOL: &str = "release_verification_set";

fn channel(arguments: &Value) -> CoreResult<Channel> {
    match arguments["channel"].as_str() {
        Some("dev") => Ok(Channel::Dev),
        Some("release") => Ok(Channel::Release),
        _ => Err(CoreError::Refused("invalid_arguments")),
    }
}

pub(super) async fn execute(
    executor: Arc<StoreExecutor>,
    credential: Credential,
    arguments: Value,
) -> CoreResult<Value> {
    let c = credential;
    executor
        .write(move |db| {
            let i = channels::authenticate(db, &c.channel_id, c.secret(), true)?;
            if i.role != "coordinator" || i.stage.is_some() {
                return Err(CoreError::Refused("tool_refused"));
            }
            let tools = cortex_engine::schema::catalogue(&i.role, i.profile.as_deref(), i.stage.as_deref())
                .map_err(|_| CoreError::Refused("tool_refused"))?;
            let tool = tools
                .iter()
                .find(|t| t["name"] == TOOL)
                .ok_or(CoreError::Refused("tool_refused"))?;
            cortex_engine::schema::validate(&tool["inputSchema"], &arguments)
                .map_err(|_| CoreError::Refused("invalid_arguments"))?;
            if lifecycle::domain::task_tx(db, &i.task)?.0 != TaskState::Planning
                || lifecycle::sprint_planning::enabled(db, &i.task)?
            {
                return Err(CoreError::Refused("release_qualification_not_expected"));
            }
            if arguments["reason"].as_str().is_none_or(|reason| reason.trim().is_empty()) {
                return Err(CoreError::Refused("invalid_arguments"));
            }
            let selected = channel(&arguments)?;
            let policy = Policy { profile: Profile::CortexDesktopDebV1, channel: selected };
            release_qualification::bind_tx(db, &i.task, policy)?;
            Ok(json!({
                "ok": true,
                "channel": arguments["channel"],
                "note": "The level is recorded for this task and cannot be changed by a model.",
            }))
        })?
        .await
        .map_err(|_| CoreError::Refused("native_host_closed"))?
}
