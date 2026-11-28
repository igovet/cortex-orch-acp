//! Owner-only local client for the release qualification operations.
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    fs::File,
    io::{self, Read},
    path::Path,
};

const USAGE: &str = "workspace-service release-qualification status SOCKET PROJECT TASK
workspace-service release-qualification run SOCKET PROJECT TASK REQUEST_ID INPUTS.json
workspace-service release-qualification artifact SOCKET PROJECT TASK
workspace-service release-qualification log SOCKET PROJECT TASK LOG_ID

Use the socket of the intended Workspace channel. Inspect status to obtain the current
source digest and the current no-paid diagnostic log ID. INPUTS.json contains sourceDigest, channel, runner, fakePeer and priorArchive.
Each of the last three holds an absolute path and its trusted sha256. The run executes
the selected checkout's checks, builds a package and uses disposable Docker containers.
A repeat after a lost reply starts with status. Use a new request ID for a new run.";

fn parameters(args: &[OsString]) -> io::Result<(&'static str, Value)> {
    let [action, _socket, project, task, more @ ..] = args else {
        return Err(io::Error::other(USAGE));
    };
    let utf8 = |arg: &OsString| {
        arg.clone()
            .into_string()
            .map_err(|_| io::Error::other("invalid UTF-8 identifier"))
    };
    let mut params = json!({"projectId":utf8(project)?, "taskId":utf8(task)?});
    let method = match (action.to_str(), more) {
        (Some("status"), []) => "releaseQualification.status",
        (Some("artifact"), []) => "releaseQualification.artifact",
        (Some("log"), [id]) => {
            params["logId"] = json!(utf8(id)?);
            "releaseQualification.log"
        }
        (Some("run"), [id, path]) => {
            let mut bytes = Vec::new();
            File::open(path)?.take(32_769).read_to_end(&mut bytes)?;
            if bytes.len() > 32_768 {
                return Err(io::Error::other("release inputs file exceeds 32 KiB"));
            }
            params["requestId"] = json!(utf8(id)?);
            params["run"] = serde_json::from_slice(&bytes)?;
            "releaseQualification.run"
        }
        _ => return Err(io::Error::other(USAGE)),
    };
    Ok((method, params))
}

pub(super) async fn execute(args: Vec<OsString>) -> io::Result<()> {
    if args.len() == 1 && args[0] == "--help" {
        println!("{USAGE}");
        return Ok(());
    }
    let (method, params) = parameters(&args)?;
    let mut socket = workspace_service::connect(Path::new(&args[1])).await?;
    workspace_service::write_frame(
        &mut socket,
        &json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}),
    )
    .await?;
    let reply = workspace_service::read_frame(&mut socket).await?;
    if reply["jsonrpc"] != "2.0" || reply["id"] != 1 {
        return Err(io::Error::other(
            "unexpected release qualification response",
        ));
    }
    if let Some(error) = reply.get("error") {
        return Err(io::Error::other(format!(
            "release qualification refused: {error}"
        )));
    }
    let result = reply
        .get("result")
        .ok_or_else(|| io::Error::other("missing release qualification result"))?;
    println!("{}", serde_json::to_string_pretty(result)?);
    Ok(())
}
