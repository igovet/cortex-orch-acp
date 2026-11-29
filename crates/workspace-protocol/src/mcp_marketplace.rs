//! Shared timing for the one machine action that can cold-start a package.
use serde_json::Value;
use std::time::Duration;

pub const PROBE: &str = "config.mcp.marketplace.probe";
/// From service admission through the response frame.
pub const SERVICE_BUDGET: Duration = Duration::from_secs(120);
/// Leave time to encode and send the bounded response.
pub const WORK_BUDGET: Duration = Duration::from_secs(118);
/// Include wire framing and a small transport margin.
pub const CLIENT_BUDGET: Duration = Duration::from_secs(125);

pub fn is_probe(method: &str, params: &Value) -> bool {
    method == "machine.call" && params["op"] == PROBE
}
