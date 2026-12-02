use serde_json::{json, Value};
use workspace_protocol::*;

#[test]
fn shared_vectors() {
    let vectors: Vec<Value> = serde_json::from_str(include_str!(
        "../../../../packages/workspace-contract/fixtures.json"
    ))
    .unwrap();
    for vector in vectors {
        let result = validate(vector["type"].as_str().unwrap(), &vector["value"]);
        assert_eq!(
            result.is_ok(),
            vector["valid"].as_bool().unwrap(),
            "{}",
            vector["name"]
        );
        let typed = decode_typed(vector["type"].as_str().unwrap(), vector["value"].clone());
        assert_eq!(
            typed.is_ok(),
            vector["valid"].as_bool().unwrap(),
            "serde {}",
            vector["name"]
        );
    }
}

#[test]
fn version_and_intersection() {
    let local = capabilities("test-build", "7", &["capabilities.get", "tasks.get"]).unwrap();
    let mut remote = capabilities("peer-build", "8", &["tasks.get", "events.page"]).unwrap();
    remote["protocol"]["major"] = json!(1.0);
    remote["protocol"]["minor"] = json!(99.0);
    assert_eq!(
        negotiate(&local, &remote).unwrap()["operations"],
        json!(["tasks.get"])
    );
    remote["protocol"]["major"] = json!(2);
    assert_eq!(negotiate(&local, &remote).unwrap_err(), "version_mismatch");
}

#[test]
fn unknown_is_not_success_and_response_is_additive() {
    let receipt = json!({"requestId":"req", "outcome":"future_success", "target":"task",
        "entityVersion":"9007199254740993", "recordedAt":"2026-11-05T00:00:00Z", "extra":true});
    let (decoded, warnings) = decode_response("Receipt", &receipt).unwrap();
    assert_eq!(decoded["outcome"], "unknown");
    assert_eq!(warnings, vec!["$.outcome:unknown_enum"]);
    assert_eq!(decoded["extra"], true);
    let typed: Receipt = serde_json::from_value(receipt).unwrap();
    assert_eq!(typed.as_value()["outcome"], "unknown");
    assert_eq!(typed.warnings(), &["$.outcome:unknown_enum"]);
}

#[test]
fn conversation_order_and_snapshot_fields_are_optional_and_validated() {
    let revision = "a".repeat(64);
    for name in ["DecisionPage", "HistoryPage"] {
        let mut page = json!({"items":[],"nextCursor":null,"highWatermark":"0"});
        assert!(validate(name, &page).is_ok());
        page["decisionRevision"] = json!(revision);
        assert_eq!(decode_typed(name, page.clone()).unwrap().0, page);
        page["decisionRevision"] = json!("not-a-revision");
        assert!(validate(name, &page).is_err());
    }
    let mut card = json!({"acpSessionId":"s","allowedOperations":[],"batchId":null,
        "decisionId":"d","executionId":"e","kind":"question","options":[],"ownerEpoch":"1",
        "prompt":"Which?","questionId":"q","requirementRevision":"0","scope":"task",
        "status":"answered","version":"2"});
    assert!(validate("Decision", &card).is_ok());
    card["conversationSequence"] = json!("9007199254740993");
    card["conversationTieBreaker"] = json!("1:0000000000000000010:000:q");
    assert_eq!(decode_typed("Decision", card.clone()).unwrap().0, card);
    card["conversationSequence"] = json!("0");
    assert!(validate("Decision", &card).is_ok());
    card["conversationTieBreaker"] = json!("");
    assert!(validate("Decision", &card).is_err());
    card["conversationSequence"] = json!(1);
    card["conversationTieBreaker"] = json!("tie");
    assert!(validate("Decision", &card).is_err());
}

#[test]
fn json_schema_numbers_and_unicode_boundaries() {
    assert!(validate("Protocol", &json!({"major":1.0,"minor":0})).is_ok());
    assert!(validate("Protocol", &json!({"major":1.5,"minor":0})).is_err());
    assert!(validate("Protocol", &json!({"major":true,"minor":0})).is_err());
    let vectors: Vec<Value> = serde_json::from_str(include_str!(
        "../../../../packages/workspace-contract/fixtures.json"
    ))
    .unwrap();
    let mut command = vectors.iter().find(|v| v["name"] == "create").unwrap()["value"].clone();
    command["payload"]["description"] = json!("😀".repeat(workspace_protocol::TEXT_CHARACTERS));
    assert!(validate("Command", &command).is_ok());
    command["payload"]["description"] = json!("😀".repeat(workspace_protocol::TEXT_CHARACTERS + 1));
    assert!(validate("Command", &command).is_err());
    let page = json!({"items":[],"nextCursor":null,"highWatermark":"0","future":"é".repeat(33000)});
    assert_eq!(validate("TaskPage", &page).unwrap_err(), "page_too_large");
}

#[test]
fn older_peers_have_no_new_limit_fields() {
    let current = workspace_protocol::capabilities("current", "1", &["tasks.get"]).unwrap();
    let mut old = current.clone();
    old["protocol"]["minor"] = json!(6);
    old["limits"]["frameBytes"] = json!(1048576);
    old["limits"]
        .as_object_mut()
        .unwrap()
        .remove("attachmentBytes");
    old["limits"]
        .as_object_mut()
        .unwrap()
        .remove("attachmentFiles");
    let result = workspace_protocol::negotiate(&current, &old).unwrap();
    assert_eq!(result["limits"]["frameBytes"], 1048576);
    assert!(result["limits"].get("attachmentBytes").is_none());
}

#[test]
fn a_peer_that_still_limits_text_to_32000_characters_negotiates_down_to_it() {
    assert!(TEXT_CHARACTERS > 32000);
    let current = workspace_protocol::capabilities("current", "1", &["tasks.get"]).unwrap();
    assert_eq!(current["limits"]["textCharacters"], TEXT_CHARACTERS);
    let mut old = current.clone();
    old["protocol"]["minor"] = json!(18);
    old["limits"]["textCharacters"] = json!(32000);
    let result = workspace_protocol::negotiate(&current, &old).unwrap();
    assert_eq!(result["limits"]["textCharacters"], 32000);
    // A peer cannot claim more than the wire allows.
    old["limits"]["textCharacters"] = json!(TEXT_CHARACTERS + 1);
    assert!(workspace_protocol::negotiate(&current, &old).is_err());
}

#[test]
fn framed_json_and_limits() {
    let value = json!({"text":"line\n😀"});
    assert_eq!(decode_frame(&encode_frame(&value).unwrap()).unwrap(), value);
    for bytes in [
        vec![],
        vec![0, 0, 0, 1],
        vec![0, 16, 0, 1],
        vec![0, 0, 0, 1, 255],
    ] {
        assert!(decode_frame(&bytes).is_err());
    }
    assert!(encode_frame(&json!({"text":"x".repeat(workspace_protocol::FRAME_BYTES)})).is_err());
    let mut nested = Value::Null;
    for _ in 0..65 {
        nested = json!([nested]);
    }
    assert_eq!(encode_frame(&nested).unwrap_err(), "nesting_limit");
}

#[test]
fn typed_command_deserialization_is_strict() {
    let vectors: Vec<Value> = serde_json::from_str(include_str!(
        "../../../../packages/workspace-contract/fixtures.json"
    ))
    .unwrap();
    let mut command = vectors
        .iter()
        .find(|v| v["type"] == "Command" && v["valid"] == true)
        .unwrap()["value"]
        .clone();
    assert!(serde_json::from_value::<Command>(command.clone()).is_ok());
    command["extra"] = json!(true);
    assert!(serde_json::from_value::<Command>(command).is_err());
}
