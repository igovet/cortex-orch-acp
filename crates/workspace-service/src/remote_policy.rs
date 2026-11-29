//! What a paired remote device (the phone) may call through the remote-access tunnel.
//!
//! The tunnel's connections reach the same local socket as the owner's own windows and
//! carry the same account's credentials, so this allowlist is the only place a remote
//! request is refused. It is closed: a method or machine operation that is not listed
//! here is refused, including every method added to the service later until it is
//! classified on purpose.
//!
//! Refused for remote devices: every `remote.*` method (pairing and device control stay
//! with the owner at the machine), `service.stop`, every `terminal.*` and `voice.*`
//! method, anything that opens a native login, privilege prompt or desktop program on
//! the machine, and every write into a checkout's files or Git state (Code is read-only
//! from the phone in this version). The one privilege-related answer a phone may send is
//! the owner's `sudo` password for an open prompt (`askpass.answer`), and only while the
//! owner allows it; the same setting gates a sign-in token pasted for an owner action
//! (`owner_actions.act` with `token`). `remote.sudo.set`, which changes that setting, is
//! owner-only like every `remote.*` method. The one `notifications.*` method a phone may call is its
//! read-only owner-moment subscription (`notifications.subscribe`, no parameters).
use serde_json::Value;

/// Service methods a remote device may call. `machine.call` is decided per operation by
/// [`machine_operation_allowed`].
const METHODS: &[&str] = &[
    "service.status",
    "service.capabilities",
    "service.subscribe",
    "projects.list",
    "projects.register",
    "projects.rename",
    "projects.remove",
    "projects.activate",
    "projects.status",
    "directories.search",
    "directories.cancel",
    "native.query",
    "native.board",
    "workspace",
    "executions.cancel",
    "executions.prompt",
    "executions.control",
    // Open sudo password prompts (never their answers).
    "askpass.list",
    // Open owner actions (a missing login, sudo) of the machine's tasks.
    "owner_actions.list",
];

/// The phone's own notifications: the owner moments of every project (kind, fingerprint,
/// title and target), read-only and only in this exact shape. The desktop's
/// `notifications.report`, `.opened` and `.take` stay with the windows at the machine.
fn moments_subscription(method: &str, params: &Value) -> bool {
    method == "notifications.subscribe" && params.as_object().is_some_and(|m| m.is_empty())
}

/// `machine.call` operations a remote device may call whatever their parameters.
const MACHINE_OPERATIONS: &[&str] = &[
    // Machine and project settings, read and written.
    "overview",
    "workflow.describe",
    "diagnostics.run",
    "cleanup.run",
    "machine.update",
    "config.read",
    "config.save",
    "config.action",
    "config.mcp.discover",
    // Marketplace metadata only. Probing packages and installing a probed draft stay local.
    "config.mcp.marketplace.search",
    "config.mcp.marketplace.card",
    "project.config.read",
    "project.config.save",
    // Code and Git reads.
    "repo.snapshot",
    "repo.context",
    "repo.file",
    "repo.list",
    "repo.skills",
    // Tasks, sprints, results, history and the owner's actions on them.
    "workers",
    "product.read",
    "product.board",
    "product.facts",
    "product.task",
    "product.integrate",
    "product.sprint",
    "product.message",
    "product.comment",
    // Owner attachments: upload once, read one body back by reference.
    "product.attachment",
];

/// Whether a remote device may call `method` with `params`.
pub fn allowed(method: &str, params: &Value) -> bool {
    if method == "machine.call" {
        return machine_call_allowed(params);
    }
    if method == "workspace" && params["payload"].get("projectReleaseQualification").is_some() {
        return false;
    }
    if matches!(method, "sidebar.read" | "sidebar.markSeen") {
        return workspace_protocol::sidebar::parse(method, params.clone()).is_ok();
    }
    if method == "askpass.answer" {
        return sudo_answer_allowed(params, crate::native_askpass::phone_allowed());
    }
    if method == "owner_actions.act" {
        return owner_action_allowed(params, crate::native_askpass::phone_allowed());
    }
    if method.starts_with("notifications.") {
        return moments_subscription(method, params);
    }
    METHODS.contains(&method)
}

/// A phone answers a `sudo` password prompt: a cancel always, a password only while the
/// owner allows sudo passwords from paired phones (Settings, Remote access). The password
/// then crosses the paired, end-to-end encrypted remote channel.
pub fn sudo_answer_allowed(params: &Value, phone_passwords: bool) -> bool {
    let Some(map) = params.as_object() else {
        return false;
    };
    let id = map.get("promptId").is_some_and(Value::is_string);
    match (map.len(), map.get("cancel"), map.get("password")) {
        (2, Some(Value::Bool(true)), None) => id,
        (2, None, Some(Value::String(_))) => id && phone_passwords,
        _ => false,
    }
}

/// A phone acts on an owner action: a check again or a dismissal always, a pasted
/// sign-in token only while the owner allows passwords and tokens from paired phones (the
/// same setting as sudo passwords), and never `terminal`, which opens the login in the
/// desktop's own terminal. The service checks the exact shape again.
pub fn owner_action_allowed(params: &Value, phone_tokens: bool) -> bool {
    let Some(map) = params.as_object() else {
        return false;
    };
    let named = map.get("projectId").is_some_and(Value::is_string)
        && map.get("actionId").is_some_and(Value::is_string);
    match (map.len(), map.get("action").and_then(Value::as_str)) {
        (3, Some("recheck" | "dismiss")) => named,
        (4, Some("token")) => {
            named && map.get("token").is_some_and(Value::is_string) && phone_tokens
        }
        _ => false,
    }
}

fn machine_call_allowed(params: &Value) -> bool {
    let Some(call) = params.as_object() else {
        return false;
    };
    let Some(op) = call.get("op").and_then(Value::as_str) else {
        return false;
    };
    machine_operation_allowed(op, call.get("params").unwrap_or(&Value::Null))
}

/// Whether a remote device may run machine operation `op` with its `params`.
pub fn machine_operation_allowed(op: &str, params: &Value) -> bool {
    let action = params.get("action").and_then(Value::as_str);
    match op {
        // Only a recheck and an API key entry; `login_command` exists to open a native
        // login terminal on the machine.
        "engine.connection" => matches!(action, Some("recheck" | "add_key")),
        // Update and clone jobs, except installing or rolling back a package (a
        // privilege prompt on the machine's screen) and acknowledging an unconfirmed
        // install (the owner checks the package manager at the machine).
        "maintenance" => match action {
            Some("update.status" | "update.check" | "read" | "cancel") => true,
            Some("start") => matches!(
                params.get("kind").and_then(Value::as_str),
                Some("clone" | "download")
            ),
            _ => false,
        },
        // Checkout-level Git drafts are desktop controls; task drafts retain their existing policy.
        "product.task" => match action {
            Some("draft_checkout_commit" | "draft_push_summary") => false,
            Some("short_text_poll") => params["taskId"].is_string(),
            // The owner's side chat about one task is read-only and never reaches the task, so
            // the phone may ask and read it like the task drafts above; always for one named task.
            Some("side_question" | "side_chat_poll" | "side_chat_history" | "side_chat_clear"
                | "result_question" | "result_qa_poll" | "result_qa_history") => {
                params["taskId"].is_string()
            }
            _ => true,
        },
        "product.sprint" if crate::machine::sprint_live::handles(params) => false,
        "machine.update" => !params["patch"].as_object().is_some_and(|patch|
            ["rustAnalyzerPath", "typescriptLanguageServerPath"].iter().any(|key| patch.contains_key(*key))),
        // Refused on purpose: `repo.lsp.*`, `repo.file.save` and all `repo.file.lease.*`
        // operations, `git` and `git_init` (every Git write: commit, stage, revert,
        // push, pull, fetch, branch, drafts, worktree deletion), `repo.locate` and
        // `logs.folder` (absolute paths for the desktop's own openers).
        _ => MACHINE_OPERATIONS.contains(&op),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn machine(op: &str, params: Value) -> bool {
        allowed(
            "machine.call",
            &json!({"op":op,"projectId":"p","params":params}),
        )
    }

    #[test]
    fn owner_only_and_machine_bound_methods_are_refused() {
        assert!(!machine("command.output", json!({"taskId":"t","attemptId":"a","toolCallRef":"native-command:a"})));
        for method in [
            "remote.status",
            "remote.enable",
            "remote.pairing.start",
            "remote.pairing.cancel",
            "remote.pairing.decide",
            "remote.devices.revoke",
            "remote.relay.set",
            "remote.anything",
            "service.stop",
            "terminal.open",
            "terminal.read",
            "terminal.write",
            "terminal.resize",
            "terminal.close",
            "voice.settings",
            "voice.setLanguage",
            "voice.start",
            "voice.download",
            "voice.read",
            "voice.stop",
            "voice.cancel",
        ] {
            assert!(!allowed(method, &json!({})), "{method}");
        }
    }

    #[test]
    fn unknown_or_malformed_requests_are_refused() {
        for method in [
            "",
            "brand.new",
            "service.status2",
            "native.engine_login",
            "native.open_editor",
        ] {
            assert!(!allowed(method, &json!({})), "{method}");
        }
        assert!(!allowed(
            "native.reveal_file",
            &json!({"projectId":"p","checkoutId":"p:main","file":"a.txt"})
        ));
        assert!(!allowed("machine.call", &Value::Null));
        assert!(!allowed("machine.call", &json!({})));
        assert!(!allowed("machine.call", &json!({"op":7})));
        assert!(!allowed("machine.call", &json!(["op", "overview"])));
        assert!(!machine("brand.new.op", json!({})));
    }

    #[test]
    fn marketplace_exposes_only_metadata_to_paired_devices() {
        for (op, remote) in [
            ("config.mcp.marketplace.search", true),
            ("config.mcp.marketplace.card", true),
            ("config.mcp.marketplace.probe", false),
            ("config.mcp.marketplace.install", false),
        ] {
            assert!(crate::machine::native::supported(op), "{op}");
            assert_eq!(machine(op, json!({})), remote, "{op}");
            assert!(!allowed(op, &json!({})), "{op} is not a top-level method");
        }
        let unclassified = "config.mcp.marketplace.refresh";
        assert!(!crate::machine::native::supported(unclassified));
        assert!(!machine(unclassified, json!({})));
        for op in ["config.mcp.discover", "config.save", "project.config.save"] {
            assert!(machine(op, json!({})), "{op}");
        }
    }

    #[test]
    fn sprint_live_graph_and_mutations_are_desktop_only() {
        for action in ["live_graph", "set_dependency", "move_priority"] {
            assert!(!machine("product.sprint", json!({"action":action,"sprintId":"sp"})));
        }
        assert!(machine("product.sprint", json!({"action":"patch","sprintId":"sp"})));
    }

    #[test]
    fn checkout_drafts_and_their_polls_are_desktop_only() {
        for action in ["draft_checkout_commit", "draft_push_summary", "short_text_poll"] {
            assert!(!machine("product.task", json!({"action":action,"checkoutId":"p:main"})));
        }
        assert!(machine("product.task", json!({"action":"draft_integration_text","taskId":"task"})));
        assert!(machine("product.task", json!({"action":"short_text_poll","taskId":"task"})));
    }

    #[test]
    fn the_side_chat_is_offered_to_the_phone_for_a_named_task_only() {
        for action in ["side_question", "side_chat_poll", "side_chat_history", "side_chat_clear",
            "result_question", "result_qa_poll", "result_qa_history"] {
            assert!(machine("product.task", json!({"action":action,"taskId":"task"})), "{action}");
            assert!(!machine("product.task", json!({"action":action})), "{action}");
        }
    }

    #[test]
    fn checkout_writes_logins_and_desktop_openers_are_refused() {
        assert!(!machine(
            "repo.file.save",
            json!({"file":"a.txt","text":"x","revision":null})
        ));
        for action in [
            "commit",
            "stage",
            "revert",
            "push",
            "pull",
            "fetch",
            "branch",
            "draft",
            "delete_worktree",
        ] {
            assert!(!machine("git", json!({"action":action})), "{action}");
        }
        assert!(!machine("git_init", json!({})));
        assert!(!machine("repo.locate", json!({"file":"a.txt"})));
        assert!(!machine("logs.folder", json!({})));
        assert!(!machine(
            "engine.connection",
            json!({"action":"login_command","engine":"codex-acp"})
        ));
        assert!(!machine("engine.connection", json!({})));
        for kind in ["install", "rollback"] {
            assert!(
                !machine(
                    "maintenance",
                    json!({"action":"start","kind":kind,"id":"a"})
                ),
                "{kind}"
            );
        }
        assert!(!machine(
            "maintenance",
            json!({"action":"acknowledge","id":"a","confirmed":true})
        ));
        assert!(!machine("maintenance", json!({})));
    }

    /// Exactly one new operation: listing prompts, and answering one, a password only
    /// while the owner allows it. Its setting stays owner-only.
    #[test]
    fn a_phone_answers_a_sudo_prompt_only_as_the_owner_allows() {
        assert!(allowed("askpass.list", &json!({})));
        let password = json!({"promptId":"ab12","password":"x"});
        let cancel = json!({"promptId":"ab12","cancel":true});
        assert!(sudo_answer_allowed(&password, true));
        assert!(!sudo_answer_allowed(&password, false));
        assert!(sudo_answer_allowed(&cancel, false));
        for bad in [
            json!({"promptId":"ab12"}),
            json!({"promptId":"ab12","cancel":false}),
            json!({"promptId":"ab12","password":"x","cancel":true}),
            json!({"promptId":"ab12","password":7}),
            json!({"password":"x","other":"y"}),
            json!("x"),
        ] {
            assert!(!sudo_answer_allowed(&bad, true), "{bad}");
        }
        assert!(!allowed("remote.sudo.set", &json!({"allowed":true})));
        for method in ["askpass.other", "askpass", "askpass.list.all"] {
            assert!(!allowed(method, &json!({})), "{method}");
        }
    }

    /// Owner actions: listing, a check again and a dismissal pass; a token only while the
    /// owner allows passwords and tokens from phones; the desktop terminal login never.
    #[test]
    fn a_phone_acts_on_owner_actions_only_as_the_owner_allows() {
        assert!(allowed("owner_actions.list", &json!({})));
        let act = |action: &str| json!({"projectId":"wp_1","actionId":"oa_1","action":action});
        for action in ["recheck", "dismiss"] {
            assert!(owner_action_allowed(&act(action), false), "{action}");
        }
        assert!(!owner_action_allowed(&act("terminal"), true));
        let token = json!({"projectId":"wp_1","actionId":"oa_1","action":"token","token":"t"});
        assert!(owner_action_allowed(&token, true));
        assert!(!owner_action_allowed(&token, false));
        for bad in [
            json!({"projectId":"wp_1","actionId":"oa_1"}),
            json!({"projectId":"wp_1","action":"recheck"}),
            json!({"projectId":"wp_1","actionId":"oa_1","action":"recheck","token":"t"}),
            json!({"projectId":"wp_1","actionId":"oa_1","action":"token","token":7}),
            json!({"projectId":"wp_1","actionId":"oa_1","action":"other"}),
            json!("x"),
        ] {
            assert!(!owner_action_allowed(&bad, true), "{bad}");
        }
        for method in [
            "owner_actions",
            "owner_actions.other",
            "owner_actions.list.all",
        ] {
            assert!(!allowed(method, &json!({})), "{method}");
        }
    }

    #[test]
    fn paired_phone_sidebar_requests_are_allowed_only_in_their_closed_shape() {
        assert!(allowed("sidebar.read", &json!({"projectId":"p"})));
        assert!(allowed("sidebar.markSeen", &json!({"projectId":"p",
            "marks":[{"row":"t:task","code":"0123456789abcdef"}]})));
        assert!(!allowed("sidebar.markSeen", &json!({"projectId":"p",
            "marks":[{"row":"t:task","code":"result contents"}]})));
        assert!(!allowed("sidebar.delete", &json!({"projectId":"p"})));
    }

    /// Exactly one notification method crosses the tunnel: the phone's read-only moments
    /// subscription, with no parameters. A desktop window's report, claim and take do not.
    #[test]
    fn a_phone_subscribes_to_owner_moments_only() {
        assert!(allowed("notifications.subscribe", &json!({})));
        assert!(!allowed("native.history.follow", &json!({})));
        for params in [json!({"projectId":"p"}), json!(null), json!([]), json!("x")] {
            assert!(!allowed("notifications.subscribe", &params), "{params}");
        }
        for method in [
            "notifications.report",
            "notifications.opened",
            "notifications.take",
            "notifications",
            "notifications.subscribe.all",
        ] {
            assert!(!allowed(method, &json!({})), "{method}");
        }
    }

    #[test]
    fn reads_and_owner_actions_pass() {
        for method in [
            "service.status",
            "service.capabilities",
            "service.subscribe",
            "projects.list",
            "projects.register",
            "directories.search",
            "native.query",
            "workspace",
            "executions.prompt",
            "executions.control",
        ] {
            assert!(allowed(method, &json!({})), "{method}");
        }
        for op in [
            "overview",
            "config.read",
            "config.save",
            "repo.snapshot",
            "repo.file",
            "repo.list",
            "product.read",
            "product.task",
            "product.integrate",
            "product.sprint",
            "product.attachment",
        ] {
            assert!(machine(op, json!({})), "{op}");
        }
        assert!(machine(
            "engine.connection",
            json!({"action":"recheck","engine":"codex-acp"})
        ));
        assert!(machine("maintenance", json!({"action":"update.check"})));
        assert!(machine(
            "maintenance",
            json!({"action":"start","kind":"clone","id":"a"})
        ));
    }
}

#[test]
fn project_release_owner_authority_cannot_cross_the_phone_tunnel() {
    use serde_json::json;
    assert!(!allowed("projectRelease.propose", &json!({"projectId":"p"})));
    assert!(!allowed("projectRelease.approve", &json!({"projectId":"p","expectedRevision":"c".repeat(64)})));
    assert!(!allowed("releaseQualification.log", &json!({"projectId":"p","taskId":"t","logId":"a".repeat(64)})));
    assert!(!allowed("projectRelease.run", &json!({"projectId":"p","taskId":"t"})));
    assert!(!allowed("workspace", &json!({"operation":"tasks.create","payload":{"projectReleaseQualification":{"policyId":"p","policyVersion":"v"}}})));
    assert!(allowed("workspace", &json!({"operation":"tasks.create","payload":{"description":"ordinary"}})));
}
