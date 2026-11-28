//! Calls the current channel's same-user service socket using the desktop transport.
use serde_json::{json, Value};
use std::{io, path::Path, time::Duration};
use workspace_service::{connect, read_frame, write_frame};

const USAGE: &str = "project-release propose|show PROJECT | approve PROJECT REVISION [--acknowledge-unmapped-rules] | run|status PROJECT TASK";

fn command(args: &[String]) -> Option<(&'static str, Value)> {
    let [operation, project, tail @ ..] = args else {
        return None;
    };
    Some(match (operation.as_str(), tail) {
        ("propose", []) => ("projectRelease.propose", json!({"projectId":project})),
        ("show", []) => ("projectRelease.show", json!({"projectId":project})),
        ("approve", [revision]) => (
            "projectRelease.approve",
            json!({"projectId":project,"expectedRevision":revision}),
        ),
        ("approve", [revision, flag]) if flag == "--acknowledge-unmapped-rules" => (
            "projectRelease.approve",
            json!({"projectId":project,"expectedRevision":revision,"acknowledgeUnmappedRules":true}),
        ),
        ("run", [task]) => (
            "projectRelease.run",
            json!({"projectId":project,"taskId":task}),
        ),
        ("status", [task]) => (
            "projectRelease.status",
            json!({"projectId":project,"taskId":task}),
        ),
        _ => return None,
    })
}

pub async fn run(args: &[String]) -> io::Result<i32> {
    if args == ["--help"] {
        println!("{USAGE}");
        return Ok(0);
    }
    let (method, params) = command(args).ok_or_else(|| io::Error::other(USAGE))?;
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|p| Path::new(p).is_absolute())
        .ok_or_else(|| io::Error::other("runtime_directory_unavailable"))?;
    let socket = workspace_protocol::channel::current()
        .runtime_dir(Path::new(&runtime))
        .join("service.sock");
    let reply = tokio::time::timeout(Duration::from_secs(110), async {
        let mut stream = connect(&socket).await?;
        write_frame(
            &mut stream,
            &json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}),
        )
        .await?;
        read_frame(&mut stream).await
    })
    .await
    .map_err(|_| io::Error::other("service_timeout"))??;
    if reply["jsonrpc"] != "2.0" || reply["id"] != 1 {
        return Err(io::Error::other("invalid_service_reply"));
    }
    if let Some(message) = reply["error"]["message"].as_str() {
        return Err(io::Error::other(message.to_owned()));
    }
    let result = reply
        .get("result")
        .ok_or_else(|| io::Error::other("invalid_service_reply"))?;
    println!("{}", serde_json::to_string_pretty(result)?);
    Ok(
        if method == "projectRelease.run"
            && (!result["blocked"].is_null() || result["qualification"]["state"] != "qualified")
        {
            1
        } else {
            0
        },
    )
}

#[test]
fn requires_the_exact_confirmation_and_never_accepts_a_check_or_command() {
    let args = |values: &[&str]| values.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert!(command(&args(&["approve", "project"])).is_none());
    assert!(command(&args(&["approve", "project", "revision", "--publish"])).is_none());
    assert!(command(&args(&["run", "project", "task", "arbitrary command"])).is_none());
    let (_, plain) = command(&args(&["approve", "project", "revision"])).unwrap();
    let (_, explicit) = command(&args(&[
        "approve",
        "project",
        "revision",
        "--acknowledge-unmapped-rules",
    ]))
    .unwrap();
    assert!(plain.get("acknowledgeUnmappedRules").is_none());
    assert_eq!(explicit["acknowledgeUnmappedRules"], true);
}
