//! A typed sprint output has exactly one owner node. The publication of a
//! missing, duplicate or foreign output is refused by the pure ownership check
//! that `write_report` and `result_submit` run before anything is published.
use cortex_core::deliverables::{check_output_set, Output};
use serde_json::json;

fn owned() -> Vec<Output> {
    serde_json::from_value(json!([{"name":"sample","version":"1.0","kind":"json"}])).unwrap()
}
fn code(artifacts: serde_json::Value, complete: bool) -> Option<&'static str> {
    check_output_set(&owned(), &artifacts, complete).err().map(|e| e.code())
}
fn entry(name: &str) -> serde_json::Value {
    json!({"kind":"json","name":name,"version":"1.0","data":{}})
}

#[test]
fn the_owner_publishes_exactly_its_outputs_before_any_report_exists() {
    assert_eq!(code(json!([entry("sample")]), true), None);
    // Missing: an owner that publishes nothing for its output.
    assert_eq!(code(json!([]), true), Some("deliverable_output_missing"));
    // A failed assignment may still report its blocker without the output.
    assert_eq!(code(json!([]), false), None);
    // Duplicate: one artifact name and version published twice.
    assert_eq!(code(json!([entry("sample"), entry("sample")]), true), Some("deliverable_output_duplicate"));
    // Foreign: an output another node (or nobody) owns.
    assert_eq!(code(json!([entry("foreign")]), true), Some("deliverable_output_wrong_node"));
    assert_eq!(code(json!([entry("sample"), entry("foreign")]), true), Some("deliverable_output_wrong_node"));
    // A sibling that owns nothing publishes no typed output at all.
    assert_eq!(check_output_set(&[], &json!([entry("sample")]), true).err().map(|e| e.code()), Some("deliverable_output_wrong_node"));
    assert!(check_output_set(&[], &json!([]), true).is_ok());
}
