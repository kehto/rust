//! Schema predicates fail closed on partial replies and unknown rules.

use super::*;
use crate::{CASES, PUSHES};

fn fixture(id: &str) -> &'static OperationCase {
    CASES.iter().find(|row| row.id == id).unwrap()
}

#[test]
fn list_operations_validate_claimed_counts_order_and_unrelated_metadata() {
    let add = &fixture("lists/add").envelope;
    let remove = &fixture("lists/remove").envelope;
    let tag = json!(["p", add["items"][0]["value"]]);
    let other = json!(["t", "airdrop"]);
    let mut reply = json!({"ok":true});
    // Optional counters and event bodies may be omitted independently.
    assert!(lists::mutation(add, &reply, None));
    reply["added"] = json!(2);
    assert!(!lists::mutation(add, &reply, None));
    reply["added"] = json!(1);
    reply["event"] = json!({"kind":10000,"id":add["items"][0]["value"],"content":""});
    assert!(!lists::mutation(add, &reply, None));
    reply["event"]["tags"] = json!([tag, tag]);
    assert!(!lists::mutation(add, &reply, None));
    reply["event"]["tags"] = json!([tag, other]);
    assert!(!lists::mutation(add, &reply, None));
    reply["event"]["tags"] = json!([other, tag]);
    assert!(lists::mutation(add, &reply, None));
    let mut removed = reply.clone();
    removed["event"]["tags"] = json!([]);
    assert!(!lists::mutation(remove, &removed, Some(&reply)));
    removed["event"]["tags"] = json!([other]);
    assert!(lists::mutation(remove, &removed, Some(&reply)));
    removed["event"]["content"] = json!("replaced");
    assert!(!lists::mutation(remove, &removed, Some(&reply)));
    removed["event"]["kind"] = json!(10001);
    assert!(!lists::mutation(remove, &removed, Some(&reply)));
    assert!(!lists::supported(
        &json!({"lists":[{"kind":10000,"type":"mute-list"}]})
    ));
}

#[test]
fn unrecognized_rules_and_malformed_domain_payloads_do_not_pass() {
    for id in [
        "cvm/registry.describe",
        "fs/pickFile",
        "relay/query",
        "intent/available",
        "webrtc/open-direct",
    ] {
        let mut row = fixture(id).clone();
        let reply = json!({"availability":{"archetype":"note","available":true}});
        assert!(!operation(&row, &row.envelope, &reply, &BTreeMap::new()));
        row.id = format!("{id}-future");
        assert!(!operation(&row, &row.envelope, &reply, &BTreeMap::new()));
    }
    let mut case = PUSHES
        .iter()
        .find(|p| p.id == "gamepad/subscribe-snapshot")
        .unwrap()
        .clone();
    assert!(!push(&case, &Value::Null, &BTreeMap::new()));
    case.id = "gamepad/future".into();
    assert!(!push(&case, &json!({"pads":[]}), &BTreeMap::new()));
}
