mod support;
use cortex_core::{
    channels::{self, Principal},
    lifecycle::{self, TaskMachine},
    ownership,
    recovery_context::*,
};
use serde_json::json;
use support::*;
#[test]
fn capsule_rebuild_preserves_constraints_answers_and_exact_fences() {
    let p = Project::new();
    let s = p.open();
    let o = TaskMachine::new(&s)
        .create("t", "Original α goal", "owner")
        .unwrap();
    s.write(|db|{db.execute("UPDATE runtime_tasks SET state='PLANNING' WHERE task_id='t'",[])?;
        db.execute("INSERT INTO task_events(task_id,event_type,dedup_key,payload_json,origin,created_at) VALUES ('t','user_message','constraint',?,'owner','now')",
            [json!({"text":"Never lose constraint β"}).to_string()])?;
        db.execute("INSERT INTO pending_questions(id,task_id,dedup_key,text,options_json,status,answer_text,answer_source,created_at)
            VALUES ('q','t','q','Which route?','[\"A\",\"B\"]','answered','A, without paid calls','text','now')",[])?;
        lifecycle::event_tx(db,"t","USER_ANSWER_RECEIVED",json!({"question_id":"q"}))?;
        Ok(())}).unwrap();
    let c = s
        .write(|db| {
            let c = channels::issue_tx(db, "t", &o, Principal::Coordinator)?;
            channels::bind_session_tx(db, &c, "wire")?;
            generation_tx(db, &c, "session_open", None)?;
            Ok(c)
        })
        .unwrap();
    let (first, body) = s.write(|db| delivery_tx(db, &c)).unwrap();
    assert!(body.contains("Original α goal"));
    assert!(body.contains("Never lose constraint β"));
    assert!(body.contains("A, without paid calls"));
    assert!(!body.contains(c.secret()));
    let id = s
        .write(|db| generation_tx(db, &c, "observed_compaction", Some("compact-1")))
        .unwrap();
    assert_eq!(
        s.write(|db| generation_tx(db, &c, "observed_compaction", Some("compact-1")))
            .unwrap(),
        id
    );
    s.write(|db| {
        lifecycle::event_tx(db, "t", "USER_STEERING", json!({"text":"New constraint γ"}))?;
        Ok(())
    })
    .unwrap();
    let (second, body) = s.write(|db| delivery_tx(db, &c)).unwrap();
    assert_ne!(first, second);
    assert!(body.contains("New constraint γ"));
    assert!(body.contains(&id));
    let next = s
        .write(|db| {
            channels::revoke_tx(db, &c.channel_id)?;
            db.execute(
                "UPDATE delegation_provisioning SET status='terminated' WHERE channel_id=?",
                [&c.channel_id],
            )?;
            let c = channels::issue_tx(db, "t", &o, Principal::Coordinator)?;
            channels::bind_session_tx(db, &c, "wire")?;
            generation_tx(db, &c, "session_replacement", None)?;
            Ok(c)
        })
        .unwrap();
    let (_, body) = s.write(|db| delivery_tx(db, &next)).unwrap();
    assert!(body.contains("New constraint γ"));
    assert!(s.write(|db| delivery_tx(db, &c)).is_err());
    s.write(|db| {
        ownership::acquire_tx(db, "t", "replacement", Some(o.epoch))?;
        Ok(())
    })
    .unwrap();
    assert!(s.write(|db| delivery_tx(db, &next)).is_err());
}
#[test]
fn a_confirmed_capsule_is_not_repeated_until_the_next_context_generation() {
    let p = Project::new();
    let s = p.open();
    let o = TaskMachine::new(&s).create("t", "goal δ", "owner").unwrap();
    let c = s
        .write(|db| {
            db.execute(
                "UPDATE runtime_tasks SET state='PLANNING' WHERE task_id='t'",
                [],
            )?;
            let c = channels::issue_tx(db, "t", &o, Principal::Coordinator)?;
            channels::bind_session_tx(db, &c, "wire")?;
            generation_tx(db, &c, "session_open", None)?;
            Ok(c)
        })
        .unwrap();
    let confirm = |id: &str| {
        s.write(|db| {
            db.execute(
                "UPDATE capsule_deliveries SET state='delivery_confirmed' WHERE id=?",
                [id],
            )?;
            Ok(())
        })
        .unwrap()
    };
    // Built or transmitted but never confirmed: the full capsule is sent again.
    let (first, body) = s.write(|db| delivery_tx(db, &c)).unwrap();
    assert!(body.contains("goal δ"));
    let (again, body) = s.write(|db| delivery_tx(db, &c)).unwrap();
    assert_eq!(first, again);
    assert!(body.contains("goal δ"));
    // Confirmed in this generation: only a short reference, naming the read tool.
    confirm(&first);
    let (reference, body) = s.write(|db| delivery_tx(db, &c)).unwrap();
    assert_eq!(reference, first);
    assert!(!body.contains("goal δ"));
    assert!(!body.contains('{'));
    assert!(body.contains("read_capsule"));
    assert!(body.contains("PLANNING"));
    assert!(body.contains("unchanged since then"));
    s.write(|db| {
        lifecycle::event_tx(db, "t", "USER_STEERING", json!({"text":"constraint ε"}))?;
        Ok(())
    })
    .unwrap();
    let (_, body) = s.write(|db| delivery_tx(db, &c)).unwrap();
    assert!(!body.contains("constraint ε"));
    assert!(body.contains("changed since then"));
    // A compaction starts a new generation: the full, current capsule is sent once more.
    s.write(|db| generation_tx(db, &c, "observed_compaction", Some("compact-δ")))
        .unwrap();
    let (fresh, body) = s.write(|db| delivery_tx(db, &c)).unwrap();
    assert_ne!(fresh, first);
    assert!(body.contains("goal δ"));
    assert!(body.contains("constraint ε"));
}
#[test]
fn compaction_burst_is_bounded_and_old_events_age_out() {
    let p = Project::new();
    let s = p.open();
    let o = TaskMachine::new(&s).create("t", "goal", "owner").unwrap();
    let c = s
        .write(|db| {
            db.execute(
                "UPDATE runtime_tasks SET state='PLANNING' WHERE task_id='t'",
                [],
            )?;
            let c = channels::issue_tx(db, "t", &o, Principal::Coordinator)?;
            channels::bind_session_tx(db, &c, "wire")?;
            generation_tx(db, &c, "session_open", None)?;
            Ok(c)
        })
        .unwrap();
    for n in 0..5 {
        s.write(|db| generation_tx(db, &c, "observed_compaction", Some(&format!("c{n}"))))
            .unwrap();
    }
    assert_eq!(
        s.write(|db| generation_tx(db, &c, "observed_compaction", Some("burst")))
            .unwrap_err()
            .code(),
        "compaction_loop_requires_user_input"
    );
    s.write(|db| {
        db.execute(
            "UPDATE context_generations SET created_at='2000-01-01T00:00:00Z'",
            [],
        )?;
        Ok(())
    })
    .unwrap();
    s.write(|db| generation_tx(db, &c, "observed_compaction", Some("later")))
        .unwrap();
}
// An oversized constraint is never dropped and never repeated whole: the capsule
// carries a bounded preview with size and sha256, and read_source returns it in full.
#[test]
fn oversized_constraint_is_bounded_with_a_hash_and_a_read_path() {
    let p = Project::new();
    let s = p.open();
    TaskMachine::new(&s).create("t", "goal", "owner").unwrap();
    s.write(|db| {
        db.execute(
            "INSERT INTO task_events(task_id,event_type,dedup_key,payload_json,origin,created_at)
        VALUES ('t','user_message','large',?,'owner','now')",
            [json!({"text":"a".repeat(MAX_CHARACTERS)}).to_string()],
        )?;
        Ok(())
    })
    .unwrap();
    let v = s.read(|db| snapshot(db, "t")).unwrap();
    assert!(v.to_string().chars().count() < MAX_CHARACTERS);
    let row = &v["constraints"][0];
    assert_eq!(row["payload"]["text"]["clipped"], true);
    assert_eq!(row["payload"]["text"]["size_chars"], MAX_CHARACTERS);
    assert_eq!(row["payload"]["text"]["sha256"].as_str().unwrap().len(), 64);
}
// A 32k goal repeated by 32k follow-ups and a maximum plan stays under the ceiling; the
// goal appears once, repeats are sha256 references, and omitted constraints are indexed.
#[test]
fn goal_followups_and_max_plan_stay_under_the_ceiling_without_repeating_the_goal() {
    let p = Project::new();
    let s = p.open();
    let goal = "g".repeat(32_000);
    TaskMachine::new(&s).create("t", &goal, "owner").unwrap();
    let plan = json!({"tasks":(0..64).map(|i|json!({"id":format!("n{i:03}"),"objective":"o".repeat(8000)})).collect::<Vec<_>>(),
        "verification":(0..16).map(|_|(0..64).map(|_|"v".repeat(4096)).collect::<Vec<_>>()).collect::<Vec<_>>()});
    seed_nodes(&s, 64, &"o".repeat(8000), 64, &"r".repeat(20_000));
    s.write(|db| {
        db.execute("UPDATE runtime_tasks SET plan_json=? WHERE task_id='t'", [plan.to_string()])?;
        db.execute("INSERT INTO acp_host_sessions VALUES ('acp-1',?,'t','{\"name\":\"cortex-rust-acp\"}','{}','[]','now',NULL)",
            [p.0.to_str().unwrap()])?;
        // The goal repeated as a follow-up, then distinct 32k follow-ups and many small ones.
        let mut texts: Vec<String> = (0..6).map(|i| format!("{i}{}", "f".repeat(31_999))).collect();
        texts.extend((0..200).map(|i| format!("small steering {i}")));
        texts.push(goal.clone());
        for (n, text) in texts.iter().enumerate() {
            db.execute("INSERT INTO host_transcript(session_id,seq,kind,text,attachments_json,created_at) VALUES ('acp-1',?,'user_message',?,NULL,?)",
                (n as i64, text, format!("2026-01-01T00:{:02}:{:02}.000001+00:00", n / 60, n % 60)))?;
            db.execute("INSERT INTO task_events(task_id,event_type,dedup_key,payload_json,origin,created_at) VALUES ('t','user_message',?,?,'owner','now')",
                (format!("k{n}"), json!({"text":text}).to_string()))?;
        }
        Ok(())
    })
    .unwrap();
    let v = s.read(|db| snapshot(db, "t")).unwrap();
    let text = v.to_string();
    assert!(
        text.chars().count() < MAX_CHARACTERS,
        "{}",
        text.chars().count()
    );
    assert_eq!(text.matches(&goal).count(), 1, "the goal is carried once");
    assert!(text.contains("\"same_as\":\"original_goal\""));
    assert!(
        !text.contains(&"f".repeat(TEXT_PROBE)),
        "follow-ups are bounded"
    );
    // Omitted constraints are listed and readable by id; none is silently lost.
    let notice = v["clipping"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["section"] == "constraints")
        .unwrap();
    let omitted = notice["omitted"].as_i64().unwrap() as usize;
    assert!(omitted > 0);
    let instructions = notice["how_to_read"].as_str().unwrap();
    assert!(instructions.contains("read_source"));
    assert!(instructions.contains("exact ID followed by :constraint"));
    assert!(instructions.contains("steering:<n>"));
    let ids = notice["omitted_event_ids"].as_array().unwrap();
    assert_eq!(ids.len(), omitted);
    let unique: std::collections::BTreeSet<_> = ids.iter().map(|id| id.as_i64().unwrap()).collect();
    assert_eq!(unique.len(), omitted);
    s.read(|db| {
        for id in unique {
            let count: i64 = db.query_row(
                "SELECT count(*) FROM task_events WHERE task_id='t' AND id=? AND event_type='user_message'",
                [id], |row| row.get(0),
            )?;
            assert_eq!(count, 1);
        }
        Ok(())
    }).unwrap();
    assert_eq!(notice["index_complete"], true);
}
const TEXT_PROBE: usize = 2_000;

fn seed_nodes(s: &cortex_core::Store, count: usize, objective: &str, scopes: usize, result: &str) {
    s.write(|db| {
        db.execute("UPDATE runtime_tasks SET state='PLANNING',revision=1 WHERE task_id='t'", [])?;
        let scope = json!((0..scopes).map(|i| format!("{i:03}/{}", "s".repeat(500))).collect::<Vec<_>>());
        let deps = |n: usize| json!((0..n.min(63)).map(|i| format!("n{i:03}{}", "d".repeat(59))).collect::<Vec<_>>());
        for n in 0..count {
            db.execute(
                "INSERT INTO runtime_nodes(task_id,revision,node_id,role,objective,dependencies_json,scope_json,stage,status,assignment_ref,result_json)
                 VALUES ('t',1,?,'worker-general',?,?,?,'work','completed',?,?)",
                (format!("n{n:03}{}", "x".repeat(59)), objective, deps(n).to_string(), scope.to_string(),
                 format!("a{n}"), json!({"report_ref":format!("r{n}"),"summary":result}).to_string()),
            )?;
        }
        Ok(())
    })
    .unwrap();
}
#[test]
fn realistic_event_volume_stays_bounded_and_visible() {
    let p = Project::new();
    let s = p.open();
    TaskMachine::new(&s)
        .create("t", "Long task goal", "owner")
        .unwrap();
    seed_nodes(&s, 40, &"o".repeat(1500), 6, &"r".repeat(900));
    s.write(|db| {
        for n in 0..4000 {
            lifecycle::event_tx(db, "t", "NATIVE_COMMAND_STARTED", json!({"ref":format!("c{n}"),"argv":["cargo","test"]}))?;
            if n != 3999 {
                lifecycle::event_tx(db, "t", "NATIVE_COMMAND_FINISHED", json!({"receipt":{"tool_call_ref":format!("c{n}"),"argv":["cargo"],"observation":{"x":"y"}}}))?;
            }
            lifecycle::event_tx(db, "t", "NATIVE_GUIDANCE_SETTLED", json!({"n":n}))?;
        }
        for n in 0..1500 {
            lifecycle::event_tx(db, "t", "WORKER_COMPLETED", json!({"assignment_ref":format!("a{n}"),"attempt_id":"x","result":{"report_ref":"r","summary":"s".repeat(2000)}}))?;
        }
        lifecycle::event_tx(db, "t", "USER_STEERING", json!({"text":"Newest steering ζ"}))?;
        Ok(())
    })
    .unwrap();
    let v = s.read(|db| snapshot(db, "t")).unwrap();
    let text = v.to_string();
    assert!(text.chars().count() < MAX_CHARACTERS);
    assert!(
        text.contains("Newest steering ζ"),
        "newest decision is kept"
    );
    assert_eq!(v["command_events_not_restated"], 1024);
    assert_eq!(v["command_events_not_restated_is_lower_bound"], true);
    assert!(
        text.contains("c3999"),
        "the unresolved command stays visible"
    );
    assert_eq!(v["unresolved_commands"].as_array().unwrap().len(), 1);
    assert!(!text.contains("NATIVE_COMMAND_STARTED"));
    let notice = v["clipping"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["section"] == "retained_decisions")
        .unwrap();
    assert!(notice["omitted"].as_i64().unwrap() > 0 && notice["how_to_read"].is_string());
    assert_eq!(
        notice["total"].as_i64().unwrap(),
        notice["included"].as_i64().unwrap() + notice["omitted"].as_i64().unwrap()
    );
    assert!(
        !text.contains(&"s".repeat(2000)),
        "worker results are carried once, in current_nodes"
    );
}
// Messages now reach the wire's 500,000-character cap; the capsule carries a long text as a bounded preview
// with its size and digest, so even several of them leave it far below the ceiling.
#[test]
fn goals_and_followups_at_the_message_cap_stay_under_the_ceiling() {
    let p = Project::new();
    let s = p.open();
    let cap = workspace_protocol::TEXT_CHARACTERS;
    let goal = "g".repeat(cap);
    TaskMachine::new(&s).create("t", &goal, "owner").unwrap();
    s.write(|db| {
        db.execute("INSERT INTO acp_host_sessions VALUES ('acp-1',?,'t','{\"name\":\"cortex-rust-acp\"}','{}','[]','now',NULL)",
            [p.0.to_str().unwrap()])?;
        for n in 0..4 {
            let text = format!("{n}{}", "f".repeat(cap - 1));
            db.execute("INSERT INTO host_transcript(session_id,seq,kind,text,attachments_json,created_at) VALUES ('acp-1',?,'user_message',?,NULL,?)",
                (n as i64, &text, format!("2026-01-01T00:00:{:02}.000001+00:00", n)))?;
            db.execute("INSERT INTO task_events(task_id,event_type,dedup_key,payload_json,origin,created_at) VALUES ('t','user_message',?,?,'owner','now')",
                (format!("k{n}"), json!({"text":text}).to_string()))?;
        }
        Ok(())
    })
    .unwrap();
    let v = s.read(|db| snapshot(db, "t")).unwrap();
    let text = v.to_string();
    assert!(text.chars().count() <= cortex_core::recovery_context::MAX_CHARACTERS, "{}", text.chars().count());
    assert_eq!(v["original_goal"]["clipped"], true);
    assert_eq!(v["original_goal"]["size_chars"], cap);
    assert!(v["original_goal"]["how_to_read"].as_str().unwrap().contains("read_source"));
    assert!(!text.contains(&"g".repeat(33_000)), "a long goal is carried as a preview");
    assert!(!text.contains(&"f".repeat(5_000)), "a long follow-up is carried as a preview");
}
#[test]
fn maximum_size_plans_fit_and_keep_own_objective_whole() {
    let p = Project::new();
    let s = p.open();
    let o = TaskMachine::new(&s)
        .create("t", &"g".repeat(32_000), "owner")
        .unwrap();
    let plan = json!({"tasks":(0..64).map(|i|json!({"id":format!("n{i:03}"),"objective":"o".repeat(8000)})).collect::<Vec<_>>(),
        "verification":(0..16).map(|_|(0..64).map(|_|"v".repeat(4096)).collect::<Vec<_>>()).collect::<Vec<_>>()});
    seed_nodes(&s, 64, &"o".repeat(8000), 64, &"r".repeat(20_000));
    let c = s
        .write(|db| {
            db.execute(
                "UPDATE runtime_tasks SET plan_json=? WHERE task_id='t'",
                [plan.to_string()],
            )?;
            db.execute(
                "UPDATE runtime_nodes SET objective=? WHERE node_id LIKE 'n007%'",
                ["own-objective-".to_string() + &"w".repeat(7900)],
            )?;
            lifecycle::event_tx(db, "t", "PLAN_ACCEPTED", json!({"revision":1,"plan":plan}))?;
            let c = channels::issue_tx(db, "t", &o, Principal::Coordinator)?;
            channels::bind_session_tx(db, &c, "wire")?;
            generation_tx(db, &c, "session_open", None)?;
            Ok(c)
        })
        .unwrap();
    let v = s.read(|db| snapshot(db, "t")).unwrap();
    assert!(
        v.to_string().chars().count() < MAX_CHARACTERS,
        "{}",
        v.to_string().chars().count()
    );
    assert_eq!(
        v["current_nodes"].as_array().unwrap().len(),
        64,
        "every node status stays listed"
    );
    assert!(v["clipping"]
        .as_array()
        .unwrap()
        .iter()
        .any(|n| n["section"] == "current_nodes"));
    let own = s.read(|db| snapshot_for(db, "t", Some("a7"))).unwrap();
    assert!(own.to_string().chars().count() < MAX_CHARACTERS);
    assert!(own.to_string().contains(&"w".repeat(7900)));
    let (_, body) = s.write(|db| delivery_tx(db, &c)).unwrap();
    assert!(body.contains("current_nodes"));
}
#[test]
fn follow_up_appears_once_across_internal_and_acp_sessions() {
    let p = Project::new();
    let s = p.open();
    TaskMachine::new(&s).create("t", "goal", "owner").unwrap();
    s.write(|db| {
        for (id, name) in [("native_abc", "cortex-native"), ("acp-1", "cortex-rust-acp")] {
            db.execute("INSERT INTO acp_host_sessions VALUES (?,?,?,?,'{}','[]','now',NULL)",
                (id, p.0.to_str().unwrap(), "t", json!({"name":name}).to_string()))?;
            db.execute("INSERT INTO host_transcript(session_id,seq,kind,text,attachments_json,created_at) VALUES (?,0,'user_message','Follow-up μ',NULL,'2026-01-01T00:00:00.000001+00:00')", [id])?;
        }
        // The same words sent again later are a distinct message and stay.
        db.execute("INSERT INTO host_transcript(session_id,seq,kind,text,attachments_json,created_at) VALUES ('acp-1',1,'user_message','Follow-up μ',NULL,'2026-01-01T00:05:00.000001+00:00')", [])?;
        Ok(())
    }).unwrap();
    let v = s.read(|db| snapshot(db, "t")).unwrap();
    assert_eq!(v["retained_user_messages"].as_array().unwrap().len(), 2);
    assert_eq!(v.to_string().matches("Follow-up μ").count(), 2);
}
/// Clipping shortens prose, never identifiers: at every representation tier each
/// node's report id, verdict and report-structure marker stay exact, even when
/// alphabetically earlier result fields (checks, findings) are long.
#[test]
fn clipping_keeps_every_report_ref_exact() {
    let p = Project::new();
    let s = p.open();
    TaskMachine::new(&s).create("t", "Goal", "owner").unwrap();
    seed_nodes(&s, 64, &"o".repeat(8000), 64, "x");
    s.write(|db| {
        let ids: Vec<String> = db
            .prepare("SELECT node_id FROM runtime_nodes WHERE task_id='t'")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        for (n, id) in ids.iter().enumerate() {
            let result = json!({"checks":[{"name":"c".repeat(3000),"outcome":"not_run","blocker":"b".repeat(3000)}],
                "findings":["f".repeat(3000)],"report_ref":format!("r_{n:012x}"),"verdict":"APPROVE",
                "report_structure":{"status":"REPORT_STRUCTURE_INCOMPLETE","missing":["## Changes"]},"summary":"s".repeat(3000)});
            db.execute("UPDATE runtime_nodes SET result_json=? WHERE task_id='t' AND node_id=?", (result.to_string(), id))?;
        }
        Ok(())
    })
    .unwrap();
    let v = s.read(|db| snapshot(db, "t")).unwrap();
    assert!(v.to_string().chars().count() < MAX_CHARACTERS);
    let nodes = v["current_nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 64);
    assert!(v["clipping"]
        .as_array()
        .unwrap()
        .iter()
        .any(|n| n["section"] == "current_nodes" && n["reduced_detail_level"].as_i64() > Some(0)));
    for n in 0..64 {
        let node = nodes
            .iter()
            .find(|x| x["report_ref"] == format!("r_{n:012x}"))
            .unwrap_or_else(|| panic!("r_{n:012x} lost"));
        assert_eq!(node["verdict"], "APPROVE");
        assert_eq!(node["report_structure"], "REPORT_STRUCTURE_INCOMPLETE");
    }
}
/// Owner messages to a working task are the capsule's constraints, with their paths.
#[test]
fn owner_steering_messages_are_constraints() {
    let p = Project::new();
    let s = p.open();
    TaskMachine::new(&s).create("t", "Goal", "owner").unwrap();
    s.write(|db| {
        lifecycle::event_tx(db, "t", "USER_STEERING",
            json!({"text":"Keep the API stable. deny-write: src/api.rs","deny_write":["src/api.rs"],"delivery":"boundary","request":"m1"}))?;
        Ok(())
    })
    .unwrap();
    let v = s.read(|db| snapshot(db, "t")).unwrap();
    let constraints = v["constraints"].as_array().unwrap();
    assert_eq!(constraints.len(), 1);
    assert_eq!(constraints[0]["type"], "owner_steering");
    assert_eq!(
        constraints[0]["payload"]["text"],
        "Keep the API stable. deny-write: src/api.rs"
    );
    assert_eq!(
        constraints[0]["payload"]["deny_write"],
        json!(["src/api.rs"])
    );
    assert_eq!(v["owner_write_denials"]["paths"], json!(["src/api.rs"]));
}
/// The newest environment preflight is the capsule's `environment`, bounded and kept
/// out of the decision rows; without one the capsule says so. Rule files carry no
/// default protection (owner decision 2026-11-23), so none is listed.
#[test]
fn environment_preflight_and_rule_files_are_in_the_capsule() {
    let p = Project::new();
    let s = p.open();
    TaskMachine::new(&s).create("t", "Goal", "owner").unwrap();
    let v = s.read(|db| snapshot(db, "t")).unwrap();
    assert_eq!(v["environment"]["recorded"], false);
    assert_eq!(v["rule_file_protection"]["paths"], json!([]));
    s.write(|db| {
        lifecycle::event_tx(db, "t", "ENVIRONMENT_PREFLIGHT", json!({"gh_auth":{"status":"old"}}))?;
        lifecycle::event_tx(db, "t", "ENVIRONMENT_PREFLIGHT",
            json!({"gh_auth":{"status":"not_logged_in","exit":1},"sudo":{"status":"password_needed"},"padding":"x".repeat(9000)}))?;
        Ok(())
    })
    .unwrap();
    let v = s.read(|db| snapshot(db, "t")).unwrap();
    let env = &v["environment"];
    assert_eq!(env["recorded"], true);
    // A small fact set is carried whole; an oversized one is a bounded preview.
    assert!(env["facts"]["clipped"] == true, "{env}");
    assert!(env.to_string().chars().count() < 4_000);
    assert!(env["facts"]["preview"]
        .as_str()
        .unwrap()
        .contains("not_logged_in"));
    assert!(!v["retained_decisions"]
        .to_string()
        .contains("ENVIRONMENT_PREFLIGHT"));
    s.write(|db| {
        lifecycle::event_tx(
            db,
            "t",
            "ENVIRONMENT_PREFLIGHT",
            json!({"docker":{"status":"available"}}),
        )?;
        Ok(())
    })
    .unwrap();
    let v = s.read(|db| snapshot(db, "t")).unwrap();
    assert_eq!(v["environment"]["facts"]["docker"]["status"], "available");
}
/// The brief lists every predecessor report id with role, title, size and pages, for
/// a dependent node and for the consultation (its packet's reports), and the owner's
/// constraints and acceptance commands.
#[test]
fn brief_lists_predecessor_reports_constraints_and_acceptance() {
    use cortex_core::assignment_brief::{extras, predecessor_reports};
    let p = Project::new();
    let s = p.open();
    TaskMachine::new(&s).create("t", "Goal", "owner").unwrap();
    s.write(|db| {
        db.execute("UPDATE runtime_tasks SET state='EXECUTING',revision=1,plan_json=? WHERE task_id='t'",
            [json!({"tasks":[],"verification":[["cargo","test"]]}).to_string()])?;
        for (id, bytes) in [("r_aaaaaaaaaaaa", 9001), ("r_bbbbbbbbbbbb", 10)] {
            db.execute("INSERT INTO reports(id,task_id,kind,filename,created_at) VALUES (?,'t','report',?,'0')", (id, format!("{id}.md")))?;
            db.execute("INSERT INTO editions(report_id,title,summary,author,updated_at,digest,size_bytes) VALUES (?,'Explorer findings','S','x','0','d',?)", (id, bytes))?;
        }
        db.execute("INSERT INTO runtime_nodes VALUES ('t',1,'scan','worker-explorer','Scan','[]','[\"src\"]','execution','completed','a1',?)",
            [json!({"report_ref":"r_aaaaaaaaaaaa"}).to_string()])?;
        db.execute("INSERT INTO runtime_nodes VALUES ('t',1,'build','worker-backend-dev','Build','[\"scan\"]','[\"src\"]','execution','running','a2',NULL)", [])?;
        db.execute("INSERT INTO runtime_nodes VALUES ('t',1,'_consultation','worker-senior-consultant','Consult','[]','[\".\"]','execution','running','a3',NULL)", [])?;
        lifecycle::event_tx(db, "t", "CONSULTATION_REQUIRED", json!({"revision":1,"node":"_consultation",
            "dependency_reports":[{"report_id":"r_bbbbbbbbbbbb","availability":"recorded"}]}))?;
        db.execute("INSERT INTO pending_questions(id,task_id,dedup_key,text,answer_text,status,created_at)
            VALUES ('q-long','t','old-route',?1,?2,'answered','0')",
            ("Which transfer route should the operator use?", "x".repeat(4_001)))?;
        db.execute("INSERT INTO pending_questions(id,task_id,dedup_key,text,answer_text,status,created_at)
            VALUES ('q','t','route','Which transfer route?','Use the configured SSH alias.','answered','1')", [])?;
        lifecycle::event_tx(db, "t", "USER_STEERING", json!({"text":"Keep it small.","delivery":"boundary","request":"m"}))?;
        lifecycle::event_tx(db, "t", "NATIVE_TASK_SETTINGS", json!({"settings":{"language":"ru"}}))?;
        Ok(())
    })
    .unwrap();
    let reports = s.read(|db| predecessor_reports(db, "t", "build")).unwrap();
    assert_eq!(
        reports,
        vec![
            json!({"report_id":"r_aaaaaaaaaaaa","node":"scan","role":"explorer",
        "title":"Explorer findings","size_bytes":9001,"pages_at_most":3})
        ]
    );
    let consult = s
        .read(|db| predecessor_reports(db, "t", "_consultation"))
        .unwrap();
    assert_eq!(consult[0]["report_id"], "r_bbbbbbbbbbbb");
    assert_eq!(consult[0]["pages_at_most"], 1);
    let brief = s
        .read(|db| {
            assert_eq!(lifecycle::domain::task_language_tx(db, "t")?, "ru");
            extras(db, "t", "build", "worker-backend-dev", "execution")
        })
        .unwrap();
    assert_eq!(
        brief["acceptance"]["verification_commands"],
        json!([["cargo", "test"]])
    );
    assert_eq!(
        brief["constraints"]["owner_messages"][0]["text"],
        "Keep it small."
    );
    let decision = &brief["constraints"]["owner_decisions"][0];
    assert_eq!(decision["question"], "Which transfer route?");
    assert_eq!(decision["answer"], "Use the configured SSH alias.");
    assert_eq!(decision["complete"], true);
    assert_eq!(brief["constraints"]["owner_decisions"].as_array().unwrap().len(), 1);
    assert_eq!(brief["report"]["template"], "implementation");
    assert_eq!(brief["user_question_language"], "en");
    assert_eq!(
        brief["predecessor_reports"][0]["report_id"],
        "r_aaaaaaaaaaaa"
    );
    let review = s
        .read(|db| extras(db, "t", "build", "worker-code-reviewer", "review"))
        .unwrap();
    assert!(
        review.get("predecessor_reports").is_none(),
        "a review reads its review_packet"
    );
    assert_eq!(review["constraints"]["owner_decisions"][0]["question"], "Which transfer route?");
    assert_eq!(review["constraints"]["owner_decisions_omitted"], 1);
    assert_eq!(review["report"]["sections"][0]["heading"], "## Verdict");
    drop(s);
    let reopened = p.open();
    let reopened_brief = reopened
        .read(|db| extras(db, "t", "build", "worker-backend-dev", "execution"))
        .unwrap();
    assert_eq!(
        reopened_brief["constraints"]["owner_decisions"][0]["answer"],
        "Use the configured SSH alias."
    );
    assert_eq!(reopened_brief["constraints"]["owner_decisions_omitted"], 1);
}
#[test]
fn per_call_chatter_never_fills_retained_decisions_and_coordinators_get_no_capacity() {
    let p = Project::new();
    let s = p.open();
    TaskMachine::new(&s)
        .create("t", "Chatter goal", "owner")
        .unwrap();
    seed_nodes(&s, 1, "objective", 1, "result");
    s.write(|db| {
        lifecycle::event_tx(
            db,
            "t",
            "VERIFICATION_FAILED",
            json!({"command":"cargo test"}),
        )?;
        // The shapes of a busy worker turn: every channel tool call is permitted, pages
        // are read and external tools run. None of them is a recovery decision.
        for n in 0..300 {
            lifecycle::event_tx(
                db,
                "t",
                "NATIVE_PERMISSION_REQUESTED",
                json!({"request":n,"tool":{"title":"cortex project_read"}}),
            )?;
            lifecycle::event_tx(
                db,
                "t",
                "NATIVE_PERMISSION_DECIDED",
                json!({"request":n,"decision":{"allowed":true,"decider":"mode:auto"}}),
            )?;
            lifecycle::event_tx(
                db,
                "t",
                "NATIVE_PERMISSION_AUTO_ALLOWED",
                json!({"request":n,"decision":{"allowed":true,"decider":"mode:auto"}}),
            )?;
            lifecycle::event_tx(db, "t", "REPORT_PAGE_READ", json!({"report":"r0","page":n}))?;
            lifecycle::event_tx(db, "t", "EXTERNAL_TOOL_AUTHORIZED", json!({"call":n}))?;
            lifecycle::event_tx(db, "t", "EXTERNAL_TOOL_RESULT", json!({"call":n}))?;
        }
        Ok(())
    })
    .unwrap();
    let v = s.read(|db| snapshot(db, "t")).unwrap();
    let decisions = v["retained_decisions"].as_array().unwrap();
    assert!(decisions.iter().any(|d| d["type"] == "VERIFICATION_FAILED"));
    for chatter in [
        "NATIVE_PERMISSION_REQUESTED",
        "NATIVE_PERMISSION_DECIDED",
        "NATIVE_PERMISSION_AUTO_ALLOWED",
        "REPORT_PAGE_READ",
        "EXTERNAL_TOOL_AUTHORIZED",
        "EXTERNAL_TOOL_RESULT",
    ] {
        assert!(decisions.iter().all(|d| d["type"] != chatter), "{chatter}");
    }
    assert!(v["clipping"]
        .as_array()
        .unwrap()
        .iter()
        .all(|n| n["section"] != "retained_decisions"));
    assert!(
        v.get("capacity").is_none(),
        "a coordinator capsule carries no capacity"
    );
    let own = s.read(|db| snapshot_for(db, "t", Some("a0"))).unwrap();
    assert!(
        own["capacity"].is_array(),
        "a worker capsule keeps its capacity"
    );
}

/// Owner store 2026-11-22: a failed verification's output was the runtime's own record,
/// unreadable from any worker channel, so every failure cost a plan revision that only
/// rediscovered the failing test. The capsule now carries what failed, until a later
/// verification passes.
#[test]
fn a_failed_verification_reaches_the_capsule_with_what_failed() {
    let p = Project::new();
    let s = p.open();
    let _o = TaskMachine::new(&s).create("t", "goal", "owner").unwrap();
    let output = "Step 1: build (cargo build)\nStep 1: exit=0, 1.2s\nStep 2: cargo (cargo test)\n\
running 3 tests\ntest a ... ok\n\
thread 'native_controls::resume_tests::a_legacy_worker' (33103) panicked at crates/workspace-service/src/native_controls.rs:1146:9:\n\
assertion `left == right` failed\n  left: \"2\"\n right: \"1\"\nnote: run with `RUST_BACKTRACE=1`\n\
test result: FAILED. 2 passed; 1 failed\nStep 2: exit=101, 122.47s\nStep 3: exit=0, 4.0s\n";
    let excerpt = cortex_core::lifecycle::completion::failure_excerpt(output);
    for line in [
        "Step 2: exit=101",
        "panicked at crates/workspace-service/src/native_controls.rs:1146:9",
        "left: \"2\"",
        "right: \"1\"",
        "test result: FAILED",
    ] {
        assert!(excerpt.contains(line), "{line}: {excerpt}");
    }
    assert!(
        !excerpt.contains("Step 1: exit=0") && !excerpt.contains("test a ... ok"),
        "{excerpt}"
    );
    let capsule = |s: &cortex_core::Store| s.read(|db| snapshot(db, "t")).unwrap();
    assert!(capsule(&s)["verification_failure"].is_null());
    s.write(|db| {
        lifecycle::event_tx(db, "t", "VERIFICATION_FAILED", json!({"revision":6,
            "checks":[{"argv":["cargo","fmt","--check"],"complete":true,"exit_code":0},
                      {"argv":["scripts/cortex-xtask.sh","test-fast"],"complete":true,"exit_code":1}],
            "diagnostics":[{"argv":["scripts/cortex-xtask.sh","test-fast"],"exit_code":1,"excerpt":excerpt}]}))
    })
    .unwrap();
    let failure = &capsule(&s)["verification_failure"];
    assert_eq!(failure["revision"], 6);
    assert_eq!(failure["failed_commands"].as_array().unwrap().len(), 1);
    assert!(failure["diagnostics"][0]["excerpt"]
        .as_str()
        .unwrap()
        .contains("native_controls.rs:1146"));
    s.write(|db| {
        lifecycle::event_tx(
            db,
            "t",
            "VERIFICATION_PASSED",
            json!({"revision":7,"checks":[]}),
        )
    })
    .unwrap();
    assert!(capsule(&s)["verification_failure"].is_null());
}

#[test]
fn unresolved_commands_keep_legacy_receipt_precedence_and_start_order() {
    let p = Project::new();
    let s = p.open();
    TaskMachine::new(&s).create("t", "Recovery goal", "owner").unwrap();
    s.write(|db| {
        let started = |reference| lifecycle::event_tx(
            db, "t", "NATIVE_COMMAND_STARTED", json!({"ref": reference, "argv": ["test"]}),
        );
        let finished = |payload| lifecycle::event_tx(db, "t", "NATIVE_COMMAND_FINISHED", payload);
        finished(json!({"ref": "earlier"}))?;
        started("earlier")?;
        started("modern")?;
        started("legacy")?;
        started("recovered")?;
        started("unrelated")?;
        finished(json!({"receipt": {"tool_call_ref": "modern"}, "ref": "unrelated"}))?;
        finished(json!({"receipt": {"tool_call_ref": null}, "ref": "legacy"}))?;
        lifecycle::event_tx(db, "t", "NATIVE_COMMAND_RECOVERED",
            json!({"ref": "recovered", "handle_state": "unknown", "outcome": "unknown"}))?;
        Ok(())
    }).unwrap();
    let capsule = s.read(|db| snapshot(db, "t")).unwrap();
    let references: Vec<_> = capsule["unresolved_commands"].as_array().unwrap().iter()
        .map(|row| row["ref"].as_str().unwrap()).collect();
    assert_eq!(references, ["earlier", "unrelated"]);
    assert_eq!(s.read(|db| Ok(db.query_row(
        "SELECT json_extract(payload_json,'$.outcome') FROM runtime_events
         WHERE task_id='t' AND type='NATIVE_COMMAND_RECOVERED'",
        [], |row| row.get::<_, String>(0)
    )?)).unwrap(), "unknown");
}

#[test]
fn legacy_and_live_read_only_recovery_agree_without_installing_projection() {
    use cortex_core::{OpenMode, Store};

    let project = Project::new();
    let store = project.open();
    TaskMachine::new(&store).create("t", "Recovery goal", "owner").unwrap();
    store.write(|db| {
        for reference in ["settled", "unresolved"] {
            lifecycle::event_tx(db, "t", "NATIVE_COMMAND_STARTED",
                json!({"ref":reference,"argv":["test"]}))?;
        }
        lifecycle::event_tx(db, "t", "NATIVE_COMMAND_FINISHED",
            json!({"receipt":{"tool_call_ref":"settled"}}))?;
        Ok(())
    }).unwrap();
    let read = |s: &Store| s.read(|db| snapshot(db, "t")).unwrap();
    let installed = read(&store);
    assert_eq!(installed["unresolved_commands"].as_array().unwrap().len(), 1);
    assert_eq!(installed["unresolved_commands"][0]["ref"], "unresolved");
    drop(store);

    let database = project.key().database().to_path_buf();
    let db = rusqlite::Connection::open(&database).unwrap();
    db.execute_batch(
        "DROP TRIGGER runtime_open_commands_start;
         DROP TRIGGER runtime_open_commands_settle;
         DROP TRIGGER runtime_open_commands_change;
         DROP TRIGGER runtime_open_commands_remove;
         DROP TRIGGER runtime_open_commands_collision;
         DROP TRIGGER runtime_open_commands_update_collision;
         DROP INDEX runtime_command_outcomes_ref;
         DROP TABLE runtime_open_commands;
         DROP TABLE runtime_open_commands_dirty;",
    ).unwrap();
    drop(db);

    let before = std::fs::read(&database).unwrap();
    for mode in [OpenMode::LiveReadOnly, OpenMode::InspectImmutable] {
        let reader = Store::open(project.key(), mode).unwrap();
        assert_eq!(read(&reader), installed);
        assert!(!reader.read(|db| Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='runtime_open_commands')",
            [], |row| row.get::<_, bool>(0)
        )?)).unwrap());
    }
    assert_eq!(std::fs::read(&database).unwrap(), before);
    let writer = project.open();
    assert_eq!(read(&writer), installed);
    assert_eq!(writer.read(|db| Ok(db.query_row(
        "SELECT count(*) FROM runtime_open_commands WHERE task_id='t'",
        [], |row| row.get::<_, i64>(0)
    )?)).unwrap(), 1);
    writer.write(|db| {
        db.execute("DELETE FROM runtime_events WHERE task_id='t' AND type='NATIVE_COMMAND_FINISHED'", [])?;
        Ok(())
    }).unwrap();
    let reader = Store::open(project.key(), OpenMode::LiveReadOnly).unwrap();
    let journal = read(&reader);
    assert_eq!(journal["unresolved_commands"][0]["ref"], "settled");
    assert_eq!(journal["unresolved_commands"][1]["ref"], "unresolved");
    assert!(reader.read(|db| Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM runtime_open_commands_dirty WHERE task_id='t')",
        [], |row| row.get::<_, bool>(0)
    )?)).unwrap());
    drop(reader);
    drop(writer);
    assert_eq!(read(&project.open()), journal);
}

#[test]
fn command_count_marks_a_lower_bound_only_after_the_limit() {
    let p = Project::new();
    let s = p.open();
    TaskMachine::new(&s).create("t", "Bounded goal", "owner").unwrap();
    let read = || s.read(|db| snapshot(db, "t")).unwrap();
    let add_commands = |count| {
        s.write(|db| {
            for _ in 0..count {
                lifecycle::event_tx(db, "t", "NATIVE_COMMAND_DIAGNOSTIC", json!({}))?;
            }
            Ok(())
        }).unwrap();
    };
    assert_eq!(read()["command_events_not_restated"], 0);
    add_commands(1023);
    let below = read();
    assert_eq!(below["command_events_not_restated"], 1023);
    assert!(below.get("command_events_not_restated_is_lower_bound").is_none());
    s.write(|db| {
        lifecycle::event_tx(db, "t", "native-command-legacy", json!({}))?;
        Ok(())
    }).unwrap();
    let exact = read();
    assert_eq!(exact["command_events_not_restated"], 1024);
    assert!(exact.get("command_events_not_restated_is_lower_bound").is_none());
    add_commands(1);
    let above = read();
    assert_eq!(above["command_events_not_restated"], 1024);
    assert_eq!(above["command_events_not_restated_is_lower_bound"], true);
}

#[test]
fn bounded_reads_keep_the_newest_rows_and_mark_a_lower_bound_total() {
    let p = Project::new();
    let s = p.open();
    TaskMachine::new(&s)
        .create("t", "Bounded goal", "owner")
        .unwrap();
    s.write(|db| {
        for n in 0..40 {
            lifecycle::event_tx(db, "t", "WORKER_COMPLETED", json!({"assignment_ref":format!("a{n}"),"attempt_id":"x","result":{"report_ref":"r"}}))?;
        }
        Ok(())
    })
    .unwrap();
    let find = |v: &serde_json::Value| {
        v["clipping"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["section"] == "retained_decisions")
            .cloned()
    };
    // Few rows: everything that fits is shown and no notice appears or is inexact.
    let v = s.read(|db| snapshot(db, "t")).unwrap();
    assert!(find(&v).map_or(true, |n| n.get("total_is_lower_bound").is_none()));
    // Many rows: the newest are shown, the total is marked as a lower bound.
    s.write(|db| {
        for n in 40..2000 {
            lifecycle::event_tx(db, "t", "WORKER_COMPLETED", json!({"assignment_ref":format!("a{n}"),"attempt_id":"x","result":{"report_ref":"r"}}))?;
        }
        Ok(())
    })
    .unwrap();
    let v = s.read(|db| snapshot(db, "t")).unwrap();
    let text = v.to_string();
    assert!(text.contains("\"a1999\""), "newest decision is kept");
    let notice = find(&v).unwrap();
    assert_eq!(notice["total_is_lower_bound"], true);
    assert_eq!(
        notice["total"].as_i64().unwrap(),
        notice["included"].as_i64().unwrap() + notice["omitted"].as_i64().unwrap()
    );
    assert!(notice["omitted"].as_i64().unwrap() > 0);
}
