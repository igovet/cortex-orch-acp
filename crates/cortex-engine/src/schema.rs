//! Advertised contracts are data, not profile prose. Snapshot of the Python oracle.
//! Sources: src/cortex_runtime/channeled_tools.py:25-27,
//! delegation/mcp_tools.py:755-797 and tool_read_api.py:66-96.
use crate::{Error, Result};
use serde_json::{json, Value};
use std::sync::OnceLock;
fn snapshot() -> &'static Value {
    static DATA: OnceLock<Value> = OnceLock::new();
    DATA.get_or_init(|| {
        serde_json::from_str(include_str!("../schema/tools.json")).expect("embedded schema")
    })
}
/// Unknown roles fail closed. Non-review stages share execution contracts.
pub fn catalogue(role: &str, profile: Option<&str>, stage: Option<&str>) -> Result<Vec<Value>> {
    let key = if role == "coordinator" {
        "coordinator||".to_owned()
    } else if role == "worker" {
        let profile = profile.ok_or(Error::Forbidden)?;
        format!(
            "worker|{}|{}",
            profile,
            if stage == Some("review") {
                "review"
            } else {
                "execution"
            }
        )
    } else {
        return Err(Error::Forbidden);
    };
    let ids = snapshot()["catalogues"][&key]
        .as_array()
        .ok_or(Error::Forbidden)?;
    let mut tools = ids
        .iter()
        .map(|id| snapshot()["tools"][id.as_str().unwrap()].clone())
        .collect::<Vec<_>>();
    if tools.iter().any(|t| t["name"] == "read_report") {
        tools.push(json!({
            "name":"read_workspace_item",
            "title":"Read Workspace item metadata",
            "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false},
            "description":"Look up registered project, sprint or task metadata. Task entries include published report IDs. Read report content with read_report. Worker metadata lookups follow owner-linked scope.",
            "inputSchema":{"type":"object","additionalProperties":false,
                "properties":{
                    "project_id":{"type":"string","minLength":1,"maxLength":128,"description":"Exact Workspace project ID. Required for a project lookup or continuation. If omitted for a sprint or task, search up to 16 registered projects and refuse ambiguous matches."},
                    "sprint_id":{"type":"string","minLength":1,"maxLength":128,"description":"Exact sprint ID; returns member task IDs. Do not combine with task_id."},
                    "task_id":{"type":"string","minLength":1,"maxLength":128,"description":"Exact Workspace task ID or runtime task ID; returns a task summary and report IDs. Do not combine with sprint_id."},

                    "cursor":{"type":"string","minLength":1,"maxLength":512,"description":"Exact next_cursor from the previous page. Pass the returned project_id and the same selector."},
                    "limit":{"type":"integer","minimum":1,"maximum":4000,"description":"Catalogue page size, capped at 20 entries (default 20)."}
                },
                "anyOf":[{"required":["project_id"]},{"required":["sprint_id"]},{"required":["task_id"]}]
            }
        }));
        if let Some(report) = tools.iter_mut().find(|t| t["name"] == "read_report") {
            report["inputSchema"]["properties"]["project_id"] = json!({"type":"string","minLength":1,"maxLength":128,"description":"Optional exact registered Workspace project ID for a published report lookup. Use it to disambiguate a report ID."});
            report["outputSchema"]["properties"]["task_id"] = json!({"type":"string","description":"Task that published this report."});
            let desc = report["description"].as_str().unwrap_or_default();
            report["description"] = json!(format!("{desc} Read any published report by exact ID, including reports from another task or registered Workspace project. Follow next_cursor with this same tool."));
        }
    }
    if let Some(source) = tools.iter_mut().find(|t| t["name"] == "read_source") {
        source["description"] = json!("Read one source in the calling channel's current task, with provenance and a trust label. Stored images are returned whole as MCP image blocks; other sources are bounded text/base64 byte pages.");
        source["inputSchema"]["properties"]["source_ref"]["description"] = json!("Exact ref from list_sources, or append :constraint to an exact constraint ID from this task's capsule. Numeric IDs name eligible task events (owner message, coordinator clarification or decision). Use steering:<event_id>:constraint for an owner_steering ID. Do not copy constraint IDs from another task.");
    }
    if role == "worker" {
        for tool in &mut tools {
            let note = match tool["name"].as_str() {
                Some("access_request") => "A pending writer conflict can return shared_file_holders with eligible peer assignments and the requested paths they currently hold. The normal access wait still applies.",
                Some("project_read") => "The first direct text page may include shared_file_waiters for this exact file. Finish the assigned change under your current scope so those reservations can be rechecked when yours ends.",
                _ => continue,
            };
            tool["description"] = json!(format!("{} {note}", tool["description"].as_str().unwrap_or_default()));
        }
        if stage == Some("execution") && tools.iter().any(|tool| tool["name"] == "access_request") {
            tools.push(json!({
                "name":"shared_file_coordination",
                "title":"Clarify a shared-file change",
                "description":"Ask the exact peer from shared_file_holders whether a file interface will change or when to recheck. Pull your inbox to see requests and responses, or respond to an incoming exchange. This records a bounded signal without interrupting peers or granting file access. When access_request says pending, ask before ending this turn. After submitting a response continue your existing assignment.",
                "annotations":{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false},
                "inputSchema":{"type":"object","additionalProperties":false,"required":["action"],
                    "properties":{
                        "action":{"type":"string","enum":["ask","inbox","respond"],"description":"Ask a verified holder, pull your inbox, or respond to an incoming exchange."},
                        "request_key":{"type":"string","minLength":1,"maxLength":128,"description":"Stable idempotency key for ask or respond."},
                        "path":{"type":"string","minLength":1,"maxLength":512,"description":"Exact project-relative file from your open access request."},
                        "peer_task_id":{"type":"string","minLength":1,"maxLength":128,"description":"Exact holder_task from shared_file_holders."},
                        "peer_assignment_ref":{"type":"string","minLength":1,"maxLength":256,"description":"Exact holder_assignment from shared_file_holders."},
                        "question":{"type":"string","enum":["interface_change","release_timing"],"description":"Ask whether the shared file interface will change or when to recheck the reservation."},
                        "exchange_id":{"type":"string","minLength":1,"maxLength":64,"description":"Exact incoming exchange_id from the inbox."},
                        "before_exchange_id":{"type":"string","minLength":1,"maxLength":64,"description":"Inbox only. Pass next_before_exchange_id from the previous page."},
                        "response":{"type":"string","enum":["unchanged","changing","still_working","ready_to_recheck","needs_coordinator"],"description":"For interface_change use unchanged, changing or needs_coordinator. For release_timing use still_working, ready_to_recheck or needs_coordinator. A response never releases the reservation."}
                    },
                    "anyOf":[
                        {"required":["request_key","path","peer_task_id","peer_assignment_ref","question"],"additionalProperties":false,
                         "properties":{"action":{"enum":["ask"]},"request_key":{},"path":{},"peer_task_id":{},"peer_assignment_ref":{},"question":{}}},
                        {"additionalProperties":false,"properties":{"action":{"enum":["inbox"]},"before_exchange_id":{}}},
                        {"required":["request_key","exchange_id","response"],"additionalProperties":false,
                         "properties":{"action":{"enum":["respond"]},"request_key":{},"exchange_id":{},"response":{}}}
                    ]
                }
            }));
        }
    }
    if role == "coordinator" || (role == "worker" && stage == Some("execution")) {
        tools.extend(workspace_task_proposals());
    }
    if role == "coordinator" && stage == Some("handoff") {
        // A failed specialist can hand one blocked node to another qualified
        // role without cancelling independent branches. The runtime validates
        // the node, previous assignment, scope and idempotency key.
        tools.push(json!({
            "name":"handoff_retry",
            "title":"Retry one failed node with another role",
            "annotations":{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false},
            "description":"Retry exactly one failed execution node with another qualified role at the current plan revision. Keep the same node and dependencies, choose a role that can perform the blocked work, and use only a subset of the failed assignment's scope. Independent nodes remain untouched. Use this after a worker reports other_role_work and only after checking that its process and receipts have settled.",
            "inputSchema":{"type":"object","additionalProperties":false,
                "required":["request_key","node","previous_assignment","role","objective","scope"],
                "properties":{
                    "request_key":{"type":"string","minLength":1,"maxLength":128,"description":"Stable key for this exact handoff proposal. Reuse only to replay the same call."},
                    "node":{"type":"string","minLength":1,"maxLength":128,"description":"Exact failed node id from the recovery capsule."},
                    "previous_assignment":{"type":"string","minLength":1,"maxLength":256,"description":"Exact failed assignment reference for that node."},
                    "role":{"type":"string","enum":["explorer","general"],"description":"Qualified execution base for the replacement."},
                    "objective":{"type":"string","minLength":1,"maxLength":4000,"description":"Concrete blocked work for the replacement, preserving the original goal."},
                    "scope":{"type":"array","minItems":1,"maxItems":128,"description":"Paths within the failed assignment's existing scope.","items":{"type":"string","minLength":1,"maxLength":512}}
                }
            }
        }));
    }
    if role == "coordinator" {
        tools.push(json!({
            "name":"release_verification_set",
            "title":"Choose the release verification level",
            "annotations":{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":false,"openWorldHint":false},
            "description":"During planning, choose the release-verification level this task needs once, before submitting the plan. Call it when the work changes the Cortex desktop package: dev for a Dev-channel package check, release for a release-channel package check. Skip it for ordinary work, which needs none. The first choice is final: the runtime refuses a second one and you cannot change a level that is already set. If you cannot tell which level fits, ask the owner with user_question_request, in plain language with selectable options, and then call this tool with the answer.",
            "inputSchema":{"type":"object","additionalProperties":false,
                "required":["channel","reason"],
                "properties":{
                    "channel":{"type":"string","enum":["dev","release"],"description":"dev: verify the Dev-channel desktop package. release: verify the release-channel desktop package."},
                    "reason":{"type":"string","minLength":1,"maxLength":1000,"description":"One or two English sentences saying which task content decides this level."}
                }
            }
        }));
    }
    if role == "coordinator" && stage == Some("handoff") {
        tools.retain(|t| t["name"] == "handoff_retry" || active_steering_read(t["name"].as_str().unwrap_or_default()));
    }
    if role == "coordinator" && stage == Some("active_steering") {
        let mut plan = tools.iter().find(|t| t["name"] == "plan_submit")
            .and_then(|t| t["inputSchema"]["properties"].get("plan"))
            .cloned().ok_or(Error::Forbidden)?;
        tools.retain(|t| active_steering_read(t["name"].as_str().unwrap_or_default()));
        let source = json!({"type":"string","minLength":1,"maxLength":128,
            "description":"Exact owner message request shown in this steering prompt."});
        let key = json!({"type":"string","minLength":1,"maxLength":128,
            "description":"Stable action key; reuse only for an exact retry of this owner message's action."});
        plan["description"] = json!("Full editable plan from the steering snapshot. Add fresh task ids, revise pending tasks and their dependencies, or omit pending tasks to cancel them. Keep every locked task and the verification commands identical, and carry all accepted outcomes. Remove or replace dependencies on cancelled tasks. For a new task set model to auto and omit other routing fields. For an existing task retain its exact routing fields.");
        let node = &mut plan["properties"]["tasks"]["items"];
        node.as_object_mut().ok_or(Error::Forbidden)?.remove("anyOf");
        node["required"].as_array_mut().ok_or(Error::Forbidden)?.retain(|field| field != "competencies");
        node["properties"]["competencies"]["description"] = json!("New or edited nodes must explicitly select competencies and explain an empty selection. Retain an untouched node's existing selection and rationale verbatim, including absence from a legacy snapshot.");
        let role = &mut node["properties"]["role"];
        *role = json!({"type":"string","minLength":1,"maxLength":80,
            "description":"Use explorer or general for new nodes or role changes. An existing node may keep its exact role from the steering snapshot."});
        let mut upsert_node = node.clone();
        upsert_node["required"].as_array_mut().ok_or(Error::Forbidden)?
            .retain(|field| field != "model");
        plan["properties"]["outcomes"]["description"] = json!("Keep every previous outcome with its original id and statement. You can omit the statement for a known id. A dropped or rewritten outcome refuses the whole amendment; repeating a refused amendment does not apply it. Prefer targeted changes to carry prior outcomes automatically.");
        let mut outcome = plan["properties"]["outcomes"]["items"].clone();
        outcome["required"] = json!(["id","statement"]);
        outcome["properties"].as_object_mut().ok_or(Error::Forbidden)?.remove("deferred_by");
        tools.push(json!({"name":"steer_plan",
            "description":"Amend never-claimed work in the executing plan. Prefer changes for a targeted amendment: the runtime carries all other tasks, outcomes, and verification unchanged. Steering cannot change routing or claimed work; use the task's ordinary planning flow if those must change. Use plan only for a full editable replacement. Submit the proposal before telling the owner the plan changed. Independent review and verification still run normally.",
            "inputSchema":{"type":"object","additionalProperties":false,
                "required":["source_request","request_key","expected_plan"],
                "anyOf":[{"required":["changes"]},{"required":["plan"]}],
                "not":{"required":["plan","changes"]},
                "properties":{"source_request":source,"request_key":key,
                    "expected_plan":{"type":"string","minLength":64,"maxLength":64,
                        "description":"Current plan digest from the steering snapshot or the last amendment receipt."},
                    "changes":{"type":"object","additionalProperties":false,
                        "description":"Change only the named tasks and add only new outcomes. Unmentioned tasks, outcomes and checks remain in the plan.",
                        "not":{"enum":[{}]},
                        "properties":{
                            "upsert_tasks":{"type":"array","minItems":1,"maxItems":64,
                                "description":"Full nodes for only the tasks to add or edit. Use an existing unclaimed id to edit in place, or a fresh id to append. Omit complexity, work_kind, provider, model and model_reason: existing routing is kept and fresh tasks use model auto. Explicit routing changes are refused.",
                                "items":upsert_node},
                            "cancel_tasks":{"type":"array","minItems":1,"maxItems":64,
                                "description":"Exact ids of unclaimed tasks to cancel. Update remaining dependencies and retain outcome coverage.",
                                "items":plan["properties"]["tasks"]["items"]["properties"]["id"]},
                            "add_outcomes":{"type":"array","minItems":1,"maxItems":32,
                                "description":"New owner-requested outcomes only. Supply each new id and statement and cover it in a task's delivers, or explicitly defer it.",
                                "items":outcome}
                        }},
                    "plan":plan},
                "examples":[{"source_request":"owner-message","request_key":"amend-pending",
                    "expected_plan":"0".repeat(64),
                    "changes":{"upsert_tasks":[{"id":"follow_up","role":"general",
                        "objective":"Add the requested regression test.", "dependencies":["delivered"], "scope":["tests"],
                        "competencies":["testing"], "delivers":["added_regression"]}],
                        "add_outcomes":[{"id":"added_regression","statement":"The requested regression test passes."}]}}]
            }}));
        tools.push(json!({"name":"steer_worker_stop",
            "title":"Stop worker for replan",
            "description":"During live steering, stop one exact running execution worker when the current owner message requires replanning. This revokes that worker's authority and cancels its waits and supervised commands. It does not roll back changes, accept a result, or stop siblings. The runtime pauses new claims and returns to ordinary planning at the safe boundary; do not amend the stopped node with steer_plan. A receipt with settled=false confirms the stop was requested, not that the process ended. An exact retry is safe; never substitute a different attempt for a stale target.",
            "inputSchema":{"type":"object","additionalProperties":false,
                "required":["source_request","request_key","node","assignment_ref","attempt","reason"],
                "properties":{"source_request":source,"request_key":key,
                    "node":{"type":"string","minLength":1,"maxLength":128,"description":"Exact running node from live_attempts."},
                    "assignment_ref":{"type":"string","minLength":1,"maxLength":128,"description":"Exact assignment_ref for that live node."},
                    "attempt":{"type":"string","minLength":1,"maxLength":128,"description":"Exact attempt for that live assignment."},
                    "reason":{"type":"string","minLength":1,"maxLength":400,"description":"Short reason shown to the owner; do not include credentials or private output."}}}}));
        tools.push(json!({"name":"steer_worker",
            "description":"Queue instructions on the exact live execution attempt, without granting scope or changing its assignment. The receipt confirms admission, not delivery; a completed attempt is refused and a later attempt never inherits the instruction.",
            "inputSchema":{"type":"object","additionalProperties":false,
                "required":["source_request","request_key","attempt","text"],
                "properties":{"source_request":source,"request_key":key,
                    "attempt":{"type":"string","minLength":1,"maxLength":128,
                        "description":"Exact live attempt from the steering snapshot."},
                    "text":{"type":"string","minLength":1,"maxLength":4000,
                        "description":"English instruction within the current assignment's authority."}}}}));
    }
    if role == "coordinator" && stage == Some("owner_decision") {
        let mut question = tools.iter().find(|t| t["name"] == "user_question_request")
            .cloned().ok_or(Error::Forbidden)?;
        let original = &question["inputSchema"]["properties"];
        question["inputSchema"] = json!({
            "type":"object","additionalProperties":false,
            "required":["question","options","recommended","request_key"],
            "properties":{"question":original["question"],"options":original["options"],
                "recommended":original["recommended"],"request_key":original["request_key"]}
        });
        question["inputSchema"]["properties"]["question"]["description"] =
            json!("One short question about this blocked node in the resolved task language.");
        question["inputSchema"]["properties"]["options"]["description"] =
            json!("Meaningful choices, with labels and any details in the resolved task language.");
        question["inputSchema"]["properties"]["recommended"]["description"] =
            json!("One recommended choice, by its 1-based position in options.");
        question["description"] = json!("Ask one short, plain question about this turn's blocked node, with meaningful options and one recommendation. Write the question and option labels/details in the task language from the prompt. Custom free text stays available. The runtime binds the question to the exact failed assignment without pausing unrelated work. End the turn after the call commits.");
        tools.retain(|t| active_steering_read(t["name"].as_str().unwrap_or_default()));
        for t in &mut tools {
            if t["name"] == "list_sources" {
                t["inputSchema"]["properties"]["answered_after"] = json!({"type":"integer","minimum":0,
                    "description":"List only answered non-permission questions, eight at most per page. Start with zero, then pass next_answered_after until null. Both source refs are returned."});
            } else if t["name"] == "read_source" {
                t["inputSchema"]["properties"]["source_ref"]["description"] = json!("Exact ref from this task's list_sources or capsule as described above. For prior decision evidence page <question_id>:question and <question_id>:answer with direct calls, not read_batch. Follow next_offset until null for both.");
                t["inputSchema"]["properties"]["offset"]["maximum"] = json!(i64::MAX);
            }
        }
        // Keyed by content digest like every tool; found by its advertised name.
        let retry = snapshot()["tools"].as_object().and_then(|tools| {
            tools.values().find(|t| t["name"] == "owner_decision_retry")
        }).cloned().ok_or(Error::Forbidden)?;
        tools.extend([question, retry]);
    }
    if role == "worker" {
        if let Some(tool) = tools.iter_mut().find(|t| {
            t["name"] == "result_submit"
                && t["inputSchema"]["properties"]["checks"]["items"]["properties"]["tool_call_ref"].is_object()
        }) {
            let rule = "For an inline shell the runtime cannot verify as a check: cite the original failure as failed, not the exit-0 rerun as passed. The runtime can close only that failure's history when the latest exact rerun has complete output and binds to the submitted checkout or unchanged work set. Describe both runs in the report. Run the real check directly for a verified pass.";
            let description = tool["description"].as_str().unwrap_or_default();
            tool["description"] = json!(format!("{description} {rule}"));
            let outcome = &mut tool["inputSchema"]["properties"]["checks"]["items"]["properties"]["outcome"]["description"];
            let description = outcome.as_str().unwrap_or_default();
            *outcome = json!(format!("{description} {rule}"));
        }
    }
    if role == "worker" && stage == Some("review") {
        for tool in &mut tools {
            if tool["name"] == "read_capsule" {
                tool["inputSchema"]["properties"]["review_coverage"] = json!({"type":"boolean",
                    "description":"True: return the latest review packet's file coverage against the observed checkout, including unread paths, their observed versions, and whether all current listed requirements are covered. This is advisory; result_submit still checks current review binding and verdict. Omit for the normal capsule."});
            } else if tool["name"] == "result_submit" {
                let description = tool["description"].as_str().unwrap_or("");
                tool["description"] = json!(format!("{description} Use the review packet's coverage guidance. When coverage is uncertain before submission, use read_capsule with review_coverage=true. Read paths marked read_required with project_read. A changed_since_packet entry means the review packet is stale; use current_read to avoid rereading an already inspected version. The runtime will require any necessary rebind at submission."));
            }
        }
    }
    if role == "worker" && matches!(stage, Some("execution" | "review"))
        && tools.iter().any(|tool| matches!(tool["name"].as_str(), Some("command_run" | "outside_command")))
    {
        for tool in &mut tools {
            if matches!(tool["name"].as_str(), Some("command_run" | "outside_command")) {
                tool["inputSchema"]["properties"]["allow_wait"] = json!({"type":"boolean",
                    "description":"True for a potentially long foreground command. If the reply is running, use command_wait with its returned tool_call_ref, then end the turn. This keeps the actual command under Cortex supervision and leaves permission checks in force. Do not launch a detached shell wrapper or poll for a result."});
                let desc = tool["description"].as_str().unwrap_or_default().replace(
                    "Use command_status on this channel until settled.",
                    "Use command_wait for a live command you need to finish, then end the turn.",
                );
                tool["description"] = json!(format!("{desc} For long commands, select allow_wait and hand the returned running reference to command_wait."));
            }
        }
        tools.push(json!({"name":"command_wait","title":"Wait for a command",
            "description":"Select one command already started on this assignment's channel. A waiting reply means end the turn now; Cortex will resume this assignment once with the outcome. A terminal reply can be used immediately; it reports the command outcome, not whether the command passed. An outside command without allow_wait can only be observed after it settles. No command is started or restarted by this call.",
            "inputSchema":{"type":"object","additionalProperties":false,"required":["tool_call_ref","request_key"],
                "properties":{"tool_call_ref":{"type":"string","minLength":1,"maxLength":128,"description":"Exact reference returned by command_run or outside_command on this channel."},
                    "request_key":{"type":"string","minLength":1,"maxLength":128,"description":"Unique request key, retained for retrying the identical call."}}}}));
    }
    if role == "coordinator" {
        for tool in &mut tools {
            let guidance = match tool["name"].as_str() {
                Some("user_question_request") => "Write the question and every option label and description in the currently selected chat language. Preserve exact quoted evidence and command arguments.",
                Some("answer_submit" | "synthesis_submit") => "Write owner-facing prose and any unresolved verification descriptions in the currently selected chat language. Preserve exact quoted evidence, command arguments and evidence identifiers.",
                _ => continue,
            };
            let description = tool["description"].as_str().unwrap_or_default();
            tool["description"] = json!(format!("{description} {guidance}"));
        }
    }
    if role != "worker" || !matches!(stage, Some("execution" | "review")) {
        tools.retain(|tool| tool["name"] != "external_job_wait");
    }
    describe_batch_members(&mut tools);
    tools.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(tools)
}
/// Derive the discriminated member schemas after role and stage narrowing.
fn describe_batch_members(tools: &mut [Value]) {
    let Some(batch) = tools.iter().position(|tool| tool["name"] == "read_batch") else {
        return;
    };
    let mut schema = tools[batch]["inputSchema"].clone();
    let items = &mut schema["properties"]["calls"]["items"];
    let allowed = items["properties"]["tool"]["enum"].as_array().unwrap();
    let members: Vec<_> = allowed.iter().filter_map(|name| {
        let tool = tools.iter().find(|tool| tool["name"] == *name)?;
        Some((name.clone(), tool["inputSchema"].clone()))
    }).collect();
    items["properties"]["tool"]["enum"] =
        json!(members.iter().map(|(name, _)| name).collect::<Vec<_>>());
    items["properties"]["arguments"]["description"] = json!(
        "Use the selected tool's exact argument fields, not the batch wrapper's fields. Discover read_batch by name: each inputSchema.properties.calls.items.allOf branch matches a tool name and contains its inputSchema under then.properties.arguments. You can also discover the member by its exact name."
    );
    // JSON Schema clients see the complete member contract. The generic Cortex
    // validator checks the envelope; native batch preflight validates the same
    // member schema after the request bounds and can name the selected tool.
    items["allOf"] = json!(members.iter().map(|(name, arguments)| json!({
        "if":{"required":["tool"],"properties":{"tool":{"enum":[name]}}},
        "then":{"properties":{"arguments":arguments}}
    })).collect::<Vec<_>>());
    schema["examples"] = json!([{"calls":[
        {"id":"reports","tool":"list_reports","arguments":{"limit":1}},
        {"id":"sources","tool":"list_sources","arguments":{"limit":1}}
    ]}]);
    tools[batch]["inputSchema"] = schema;
    let description = tools[batch]["description"].as_str().unwrap_or_default();
    let mut sentences = description.split(". ").filter(|s| !s.starts_with("Batchable members on this channel:")).collect::<Vec<_>>();
    sentences.insert(1, "Each member uses its own exact argument schema, included in this tool's input schema");
    tools[batch]["description"] = json!(sentences.join(". ").replace(
        "An image result needs an individual call of that tool.",
        "An image item is deferred with metadata and reason image_requires_individual_read, not an error. Call its tool directly with the same arguments; there is no large_output_id and no image coverage.",
    ));
}
fn workspace_task_proposals() -> [Value; 2] {
    fn proposal(edit: bool) -> Value {
        let mut properties = json!({
            "project_id":{"type":"string","minLength":1,"maxLength":128,"description":"Exact ID of the current task's registered Workspace project. Omit to use that project. Other projects cannot be changed from this session."},
            "request_key":{"type":"string","minLength":1,"maxLength":128,"description":"Unique proposal identity for this source task. A duplicate never applies again and cannot change the proposed payload."},
            "title":{"type":"string","minLength":1,"maxLength":200,"description":"Task title. Required for creation; omit on edit to keep the title."},
            "description":{"type":"string","minLength":1,"maxLength":32000,"description":"Full task request. Required for creation; omit on edit to keep the request."},
            "attachments":{"type":"array","maxItems":8,"description":"Complete replacement attachment list for this draft. Each file is validated and retained with the draft; omit on edit to keep existing attachments.","items":{"type":"object","additionalProperties":false,"required":["name","mimeType","data"],"properties":{"name":{"type":"string","minLength":1,"maxLength":255},"mimeType":{"type":"string","minLength":1,"maxLength":100},"data":{"type":"string","maxLength":5592408}}}},
            "checkout":{"type":"string","enum":["main","worktree"],"description":"Project folder or a separate worktree. For sprint creation the saved sprint checkout takes precedence; an explicit different selection is refused."},
            "settings":{"type":"object","additionalProperties":false,"required":["model","effort","mode","language"],"description":"Optional full task settings. Omit to leave them unchanged on edit or use defaults on creation.","properties":{
                "model":{"type":"string","minLength":1,"maxLength":256},
                "effort":{"type":"string","maxLength":80},
                "mode":{"type":"string","enum":["development","guarded","auto"]},
                "language":{"type":"string","enum":["auto","en","ru"]}
            }}
        });
        let required = if edit {
            properties["task_id"] = json!({"type":"string","minLength":1,"maxLength":128,"description":"Exact saved Workspace task ID. Started tasks accept title-only changes."});
            properties["expected_version"] = json!({"type":"string","pattern":"^(?:[1-9][0-9]{0,18}|rename_[0-9a-f]{64})$","minLength":1,"maxLength":71,"description":"Exact task version from the Workspace or, for a started title rename, read_workspace_item.rename_version."});
            json!(["request_key","task_id","expected_version"])
        } else {
            properties["sprint_id"] = json!({"type":"string","minLength":1,"maxLength":128,"description":"Exact ID of an open sprint with created tasks in this project. Omit to create a standalone draft."});
            json!(["request_key","title","description"])
        };
        let mut input = json!({"type":"object","additionalProperties":false,"required":required,"properties":properties});
        if edit {
            input["anyOf"] = json!([{"required":["title"]},{"required":["description"]},{"required":["attachments"]},{"required":["settings"]},{"required":["checkout"]}]);
        }
        json!({
            "name":if edit {"workspace_task_edit_propose"} else {"workspace_task_create_propose"},
            "title":if edit {"Propose editing a Workspace draft"} else {"Propose creating a Workspace draft"},
            "annotations":{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false},
            "description":if edit {
                "Ask the Workspace owner to approve exact changes to a saved draft at its current version, inside or outside a sprint, or an owner-visible title rename on a kept started task. No effect without Allow once, including in Auto mode. An attachments field replaces the complete saved attachment list; omitted fields stay unchanged. Keeps sprint membership. Started tasks accept title only; this never starts work, changes settings, or changes the sprint graph."
            } else {
                "Ask the Workspace owner to approve one exact new draft in this project, inside or outside a sprint. No effect without Allow once, including in Auto mode. Does not itself start the task; a sprint's existing queue may start an eligible new member."
            },
            "inputSchema":input
        })
    }
    [proposal(false), proposal(true)]
}

pub fn active_steering_read(name: &str) -> bool {
    matches!(name, "tools_discover" | "read_batch" | "read_capsule" | "read_report"
        | "list_reports" | "read_workspace_item" | "read_skill" | "list_project_skills" | "list_sources" | "read_source" | "project_read")
}

#[cfg(test)]
#[test]
fn external_job_wait_is_scoped_to_workers_with_project_reads() {
    for (role, profile, stage, expected) in [
        ("worker", Some("worker-general"), Some("execution"), true),
        ("worker", Some("worker-code-reviewer"), Some("review"), true),
        ("worker", Some("worker-explorer"), Some("execution"), true),
        ("worker", Some("worker-senior-consultant"), Some("execution"), false),
        ("worker", Some("worker-general"), None, false),
        ("coordinator", None, None, false),
    ] {
        let tools = catalogue(role, profile, stage).unwrap();
        let tool = tools.iter().find(|tool| tool["name"] == "external_job_wait");
        assert_eq!(tool.is_some(), expected, "{profile:?} {stage:?}");
        if let Some(tool) = tool {
            let schema = &tool["inputSchema"];
            let mut args = json!({"path":"jobs/status.jsonl","run_id":"run-7","request_key":"watch-7"});
            assert!(validate(schema, &args).is_ok());
            args["timeout_seconds"] = json!(3600);
            assert!(validate(schema, &args).is_ok());
            args["timeout_seconds"] = json!(3601);
            assert!(validate(schema, &args).is_err());
            args["timeout_seconds"] = json!(60);
            args["path"] = json!("jobs/status.txt");
            assert!(validate(schema, &args).is_err());
        }
    }
}

#[cfg(test)]
#[test]
fn fresh_plans_only_advertise_the_two_execution_bases() {
    let tools = catalogue("coordinator", None, None).unwrap();
    let plan = tools.iter().find(|t| t["name"] == "plan_submit").unwrap();
    let role = &plan["inputSchema"]["properties"]["plan"]["properties"]["tasks"]["items"]["properties"]["role"];
    assert_eq!(role["enum"], json!(cortex_core::lifecycle::plan::PLANNABLE_ROLES));
    for base in ["explorer", "general"] {
        assert!(validate(role, &json!(base)).is_ok());
    }
    for old in ["data-engineer", "code-reviewer", "build-verification", "senior-consultant"] {
        assert!(validate(role, &json!(old)).is_err());
    }
}

#[cfg(test)]
#[test]
fn consultation_proposals_require_a_question_and_reason() {
    let coordinator = catalogue("coordinator", None, None).unwrap();
    let worker = catalogue("worker", Some("worker-general"), Some("execution")).unwrap();
    for tools in [coordinator, worker] {
        let tool = tools.iter().find(|tool| tool["name"] == "escalation_request").unwrap();
        let schema = &tool["inputSchema"];
        let question = "Can the retry distinguish a pending receipt from a committed write?";
        let reason = "The answer selects retry or reconciliation. The receipts observed so far lack a terminal state.";
        assert!(validate(schema, &json!({"request_key":"proposal","reason":reason})).is_err());
        assert!(validate(schema, &json!({"request_key":"proposal","question":question})).is_err());
        assert!(validate(schema, &json!({"request_key":"proposal","reason":reason,"question":question})).is_ok());
    }
}

#[cfg(test)]
#[test]
fn plan_advertises_an_explicit_competency_choice() {
    let tools = catalogue("coordinator", None, None).unwrap();
    let plan = tools.iter().find(|t| t["name"] == "plan_submit").unwrap();
    let node = &plan["inputSchema"]["properties"]["plan"]["properties"]["tasks"]["items"];
    let mut input = json!({"id":"study","role":"explorer","objective":"Compare manifest fields",
        "dependencies":[],"scope":["manifest"],"model":"auto"});
    assert!(validate(node, &input).is_err());
    input["competencies"] = json!([]);
    assert!(validate(node, &input).is_err());
    input["base_sufficiency_reason"] = json!(" \t ");
    assert!(validate(node, &input).is_err());
    input["base_sufficiency_reason"] = json!("The checked-in manifest provides both fields for a direct comparison.");
    assert!(validate(node, &input).is_ok());
    input.as_object_mut().unwrap().remove("base_sufficiency_reason");
    input["competencies"] = json!(["database"]);
    assert!(validate(node, &input).is_ok());
}

#[cfg(test)]
#[test]
fn owner_decision_tools_are_only_offered_on_the_scoped_coordinator_channel() {
    let retry = |tools: &[Value]| tools.iter().any(|t| t["name"] == "owner_decision_retry");
    assert!(!retry(&catalogue("coordinator", None, None).unwrap()));
    assert!(!retry(&catalogue("coordinator", None, Some("active_steering")).unwrap()));
    assert!(!retry(&catalogue("worker", Some("worker-backend-dev"), Some("execution")).unwrap()));
    let tools = catalogue("coordinator", None, Some("owner_decision")).unwrap();
    assert!(retry(&tools));
    for name in ["list_sources","read_source"] {
        assert!(tools.iter().any(|tool| tool["name"] == name));
    }
    assert!(!tools.iter().any(|t| t["name"] == "plan_submit" || t["name"] == "project_edit"));
    let ask = tools.iter().find(|t| t["name"] == "user_question_request").unwrap();
    let schema = &ask["inputSchema"];
    assert!(validate(schema, &json!({"question":"Keep it?", "options":["Yes","No"],
        "recommended":1,"request_key":"ask"})).is_ok());
    assert!(validate(schema, &json!({"question":"Keep it?", "options":["Yes"],
        "recommended":1,"request_key":"ask"})).is_err());
    assert!(validate(schema, &json!({"question":"Keep it?","request_key":"ask"})).is_err());
}

#[test]
fn coordinator_chooses_release_verification_itself() {
    let tools = catalogue("coordinator", None, None).unwrap();
    let set = tools.iter().find(|t| t["name"] == "release_verification_set").unwrap();
    let schema = &set["inputSchema"];
    assert!(validate(schema, &json!({"channel":"dev","reason":"Changes the desktop package."})).is_ok());
    assert!(validate(schema, &json!({"channel":"project","reason":"x"})).is_err());
    assert!(validate(schema, &json!({"channel":"dev"})).is_err());
    let steering = catalogue("coordinator", None, Some("active_steering")).unwrap();
    assert!(!steering.iter().any(|t| t["name"] == "release_verification_set"));
    let worker = catalogue("worker", Some("worker-general"), None).unwrap();
    assert!(!worker.iter().any(|t| t["name"] == "release_verification_set"));
}

#[test]
fn release_verification_does_not_depend_on_the_handoff_stage() {
    let has = |stage: Option<&str>, name: &str| {
        catalogue("coordinator", None, stage).unwrap().iter().any(|t| t["name"] == name)
    };
    // Handoff off: ordinary coordinator stages keep release verification and
    // never advertise the handoff tool.
    for stage in [None, Some("planning")] {
        assert!(has(stage, "release_verification_set"), "{stage:?}");
        assert!(!has(stage, "handoff_retry"), "{stage:?}");
    }
    // Handoff on: the narrowed handoff prompt offers the handoff tool only.
    assert!(has(Some("handoff"), "handoff_retry"));
    assert!(!has(Some("handoff"), "release_verification_set"));
}

#[test]
fn live_steering_advertises_targeted_changes_without_promising_replan_fallback() {
    let tools = catalogue("coordinator", None, Some("active_steering")).unwrap();
    let tool = tools.iter().find(|t| t["name"] == "steer_plan").unwrap();
    let schema = &tool["inputSchema"];
    let mut args = json!({"source_request":"owner-message","request_key":"amendment",
        "expected_plan":"a".repeat(64), "changes":{"cancel_tasks":["obsolete"],
            "add_outcomes":[{"id":"followup","statement":"Do the owner-requested follow-up."}]}});
    assert!(validate(schema, &args).is_ok());
    args["changes"]["upsert_tasks"] = json!([{"id":"followup","role":"general",
        "objective":"Add a regression test.","dependencies":["finished"],"scope":["tests"],
        "competencies":["testing"],"delivers":["followup"]}]);
    assert!(validate(schema, &args).is_ok(), "targeted changes may omit routing");
    args["changes"]["add_outcomes"][0] = json!({"id":"followup"});
    assert!(validate(schema, &args).is_err());
    args["changes"] = json!({});
    assert!(validate(schema, &args).is_err());
    args["changes"] = json!({"verification":[["cargo","test"]]});
    assert!(validate(schema, &args).is_err());
    args["changes"] = json!({"cancel_tasks":["obsolete"]});
    args["plan"] = json!({});
    assert!(validate(schema, &args).is_err());
    let outcomes = &schema["properties"]["plan"]["properties"]["outcomes"]["description"];
    assert!(outcomes.as_str().unwrap().contains("repeating a refused amendment does not apply it"));
}

#[test]
fn shared_file_coordination_advertises_exact_execution_worker_actions() {
    let catalogue_for = |stage| catalogue("worker", Some("worker-general"), stage).unwrap();
    let execution = catalogue_for(Some("execution"));
    let tool = execution.iter().find(|t| t["name"] == "shared_file_coordination").unwrap();
    let schema = &tool["inputSchema"];
    assert!(validate(schema, &json!({"action":"inbox"})).is_ok());
    assert!(validate(schema, &json!({"action":"inbox","before_exchange_id":"some-id"})).is_ok());
    assert!(validate(schema, &json!({"action":"respond","request_key":"ref","exchange_id":"id","response":"changing"})).is_ok());
    assert!(validate(schema, &json!({"action":"respond","request_key":"ref","exchange_id":"id","response":"api key"})).is_err());
    assert!(validate(schema, &json!({"action":"inbox","path":"scripts/check.sh"})).is_err());
    assert!(validate(schema, &json!({"action":"ask","request_key":"ref","path":"scripts/check.sh"})).is_err());
    assert!(!catalogue_for(Some("review")).iter().any(|t| t["name"] == "shared_file_coordination"));
}

pub fn validate(schema: &Value, v: &Value) -> Result<()> {
    fn valid(
        s: &Value,
        v: &Value,
        depth: usize,
        path: &mut String,
    ) -> std::result::Result<(), &'static str> {
        if depth > 64 {
            return Err("depth_limit");
        }
        if let Some(t) = s.get("type") {
            let matches_type = |t: &Value| match t.as_str() {
                Some("object") => v.is_object(),
                Some("array") => v.is_array(),
                Some("string") => v.is_string(),
                Some("integer") => v.as_i64().is_some() || v.as_u64().is_some(),
                Some("number") => v.is_number(),
                Some("boolean") => v.is_boolean(),
                Some("null") => v.is_null(),
                _ => false,
            };
            let ok = t
                .as_array()
                .map_or_else(|| matches_type(t), |types| types.iter().any(matches_type));
            if !ok {
                return Err("wrong_type");
            }
        }
        if let Some(a) = s["enum"].as_array() {
            if !a.contains(v) {
                return Err("invalid_enum");
            }
        }
        if let Some(a) = s["anyOf"].as_array() {
            if !a
                .iter()
                .any(|s| valid(s, v, depth + 1, &mut path.clone()).is_ok())
            {
                return Err("no_matching_alternative");
            }
        }
        if let Some(n) = s.get("not") {
            if valid(n, v, depth + 1, &mut path.clone()).is_ok() {
                return Err("excluded_value");
            }
        }
        if let Some(i) = s.get("if") {
            let branch = if valid(i, v, depth + 1, &mut path.clone()).is_ok() {
                s.get("then")
            } else {
                s.get("else")
            };
            if let Some(branch) = branch {
                valid(branch, v, depth + 1, path)?;
            }
        }
        if let Some(text) = v.as_str() {
            let len = text.chars().count() as u64;
            if s["minLength"].as_u64().is_some_and(|n| len < n)
                || s["maxLength"].as_u64().is_some_and(|n| len > n)
            {
                return Err("string_length");
            }
            if let Some(pattern) = s["pattern"].as_str() {
                if !regex::Regex::new(pattern).is_ok_and(|r| r.is_match(text)) {
                    return Err("invalid_pattern");
                }
            }
        }
        if let Some(n) = v.as_f64() {
            if s["minimum"].as_f64().is_some_and(|min| n < min)
                || s["maximum"].as_f64().is_some_and(|max| n > max)
            {
                return Err("number_out_of_bounds");
            }
        }
        if let Some(obj) = v.as_object() {
            if let Some(missing) = s["required"].as_array().and_then(|keys| {
                keys.iter()
                    .filter_map(Value::as_str)
                    .find(|k| !obj.contains_key(*k))
            }) {
                path.push_str(&format!(".{missing}"));
                return Err("missing_required_field");
            }
            for (k, v) in obj {
                if let Some(prop) = s["properties"].get(k) {
                    let end = path.len();
                    path.push_str(&format!(".{k}"));
                    valid(prop, v, depth + 1, path)?;
                    path.truncate(end);
                } else if s["additionalProperties"] == false {
                    // Bound caller-controlled names and quote ambiguous path segments.
                    let mut chars = k.chars();
                    let name: String = chars.by_ref().take(128).collect();
                    let truncated = chars.next().is_some();
                    if !truncated
                        && !name.is_empty()
                        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                    {
                        path.push('.');
                        path.push_str(&name);
                    } else {
                        path.push_str(&format!("[{}", json!(name)));
                        if truncated {
                            path.push_str("...");
                        }
                        path.push(']');
                    }
                    return Err("unexpected_property");
                }
            }
        }
        if let Some(a) = v.as_array() {
            let n = a.len() as u64;
            if s["minItems"].as_u64().is_some_and(|m| n < m)
                || s["maxItems"].as_u64().is_some_and(|m| n > m)
            {
                return Err("array_length");
            }
            for (i, v) in a.iter().enumerate() {
                if s["uniqueItems"] == true && a[..i].contains(v) {
                    return Err("duplicate_item");
                }
                if let Some(item) = s.get("items") {
                    let end = path.len();
                    path.push_str(&format!("[{i}]"));
                    valid(item, v, depth + 1, path)?;
                    path.truncate(end);
                }
            }
        }
        Ok(())
    }
    let mut path = String::from("arguments");
    valid(schema, v, 0, &mut path).map_err(|reason| Error::InvalidField {
        field: path,
        reason,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn stop_worker_requires_exact_identity_and_live_coordinator_stage() {
        for (role, profile, stage, offered) in [
            ("coordinator", None, Some("active_steering"), true),
            ("coordinator", None, None, false),
            ("coordinator", None, Some("handoff"), false),
            ("worker", Some("worker-general"), Some("execution"), false),
        ] {
            let tools = catalogue(role, profile, stage).unwrap();
            let tool = tools.iter().find(|tool| tool["name"] == "steer_worker_stop");
            assert_eq!(tool.is_some(), offered);
            if let Some(tool) = tool {
                let schema = &tool["inputSchema"];
                let mut args = json!({"source_request":"owner","request_key":"stop","node":"work",
                    "assignment_ref":"assignment","attempt":"attempt","reason":"Change plan."});
                assert!(validate(schema, &args).is_ok());
                args.as_object_mut().unwrap().remove("attempt");
                assert!(validate(schema, &args).is_err());
            }
        }
        assert!(!active_steering_read("steer_worker_stop"));
    }

    #[test]
    fn task_proposals_are_owner_effects_for_coordinators_and_execution_workers_only() {
        let names = ["workspace_task_create_propose", "workspace_task_edit_propose"];
        for (role, profile, stage, offered) in [
            ("coordinator", None, None, true),
            ("worker", Some("worker-general"), Some("execution"), true),
            ("worker", Some("worker-code-reviewer"), Some("review"), false),
            ("coordinator", None, Some("active_steering"), false),
            ("coordinator", None, Some("owner_decision"), false),
        ] {
            let tools = catalogue(role, profile, stage).unwrap();
            for name in names {
                let tool = tools.iter().find(|tool| tool["name"] == name);
                assert_eq!(tool.is_some(), offered, "{role}/{stage:?}/{name}");
                if let Some(tool) = tool {
                    assert_eq!(tool["annotations"]["readOnlyHint"], false);
                }
                assert!(!active_steering_read(name));
            }
        }
        let [create, edit] = workspace_task_proposals();
        let attachment = json!({"name":"brief.txt","mimeType":"text/plain","data":"aGk="});
        assert!(validate(&create["inputSchema"], &json!({"request_key":"a","title":"New","description":"Task","sprint_id":"sp","attachments":[attachment.clone()]})).is_ok());
        assert!(validate(
            &create["inputSchema"],
            &json!({"request_key":"a","title":"New","description":"Task","approved":true})
        )
        .is_err());
        assert!(validate(&edit["inputSchema"], &json!({"request_key":"a","task_id":"wt","expected_version":"2","title":"New","attachments":[attachment]})).is_ok());
        assert!(validate(
            &edit["inputSchema"],
            &json!({"request_key":"a","task_id":"wt","expected_version":"2"})
        )
        .is_err());
        assert!(validate(&edit["inputSchema"], &json!({"request_key":"a","task_id":"wt","expected_version":"2","description":"New","sprint_id":"sp"})).is_err());
    }
    #[test]
    fn schema_examples_and_nested_edit_failures_match_the_advertised_contract() {
        for tool in snapshot()["tools"].as_object().unwrap().values() {
            if let Some(examples) = tool["inputSchema"]["examples"].as_array() {
                for args in examples {
                    validate(&tool["inputSchema"], args).unwrap();
                }
            }
        }
        let schema = snapshot()["tools"]
            .as_object()
            .unwrap()
            .values()
            .find(|t| t["name"] == "project_edit")
            .unwrap()["inputSchema"]
            .clone();
        let args = json!({"path":"fixture","edits":[{"old_string":"x","new_string":""},{"old_string":"y"}]});
        assert!(
            matches!(validate(&schema,&args),Err(Error::InvalidField{field,reason:"missing_required_field"}) if field=="arguments.edits[1].new_string")
        );
    }
    #[test]
    fn question_option_details_accept_legacy_and_detailed_choices() {
        for (role, profile, name) in [
            ("coordinator", None, "user_question_request"),
            ("worker", Some("worker-backend-dev"), "ask_question"),
        ] {
            let tool = catalogue(role, profile, Some("execution"))
                .unwrap()
                .into_iter()
                .find(|t| t["name"] == name)
                .unwrap();
            for batch in [false, true] {
                let args = |option: Value| {
                    let q = json!({"question":"Use this route?", "options":[option, "No"], "recommended":2});
                    if batch {
                        json!({"request_key":"q", "questions":[q, {"question":"Continue?", "options":["Yes","No"], "recommended":1}]})
                    } else {
                        let mut q = q;
                        q["request_key"] = json!("q");
                        q
                    }
                };
                let schema = &tool["inputSchema"];
                assert!(validate(schema, &args(json!("Yes"))).is_ok());
                let mut question = args(json!("Yes"));
                let member = if batch { &mut question["questions"][0] } else { &mut question };
                member.as_object_mut().unwrap().remove("recommended");
                assert!(validate(schema, &question).is_err());
                for invalid in [json!(0), json!(9), json!("1"), json!([1, 2])] {
                    let mut question = args(json!("Yes"));
                    let member = if batch { &mut question["questions"][0] } else { &mut question };
                    member["recommended"] = invalid;
                    assert!(validate(schema, &question).is_err());
                }
                assert!(validate(schema, &args(json!({"label":"Yes"}))).is_ok());
                assert!(validate(schema, &args(json!({"label":"Yes", "detail":"я".repeat(1000)}))).is_ok());
                for invalid in [
                    json!("A".repeat(1001)),
                    json!({"label":"A".repeat(1001)}),
                    json!({"label":"Yes","detail":"я".repeat(1001)}),
                    json!({"label":"Yes","detail":""}),
                    json!({"label":"Yes","detail":null}),
                    json!({"detail":"Missing label"}),
                    json!({"label":"Yes","extra":"no"}),
                ] {
                    assert!(validate(schema, &args(invalid.clone())).is_err(), "{name}: {invalid}");
                }
            }
        }
    }
    #[test]
    fn nullable_output_types_still_check_their_other_constraints() {
        let schema = json!({"type":["string","null"],"pattern":"^r_[0-9a-f]{12}$"});
        assert!(validate(&schema, &Value::Null).is_ok());
        assert!(validate(&schema, &json!("r_0123456789ab")).is_ok());
        assert!(validate(&schema, &json!("bad")).is_err());
        assert!(validate(&schema, &json!(false)).is_err());
        assert!(validate(&json!({"type":[]}), &Value::Null).is_err());
    }
}
