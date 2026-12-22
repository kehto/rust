//! Replay captured NAP-COMMON, NAP-LISTS and NAP-DM draft behavior, including
//! the ordered reply stream and the complete mutated fixture state.

use kehto_mocks::{
    MockNostrStore, MockOptions, MockService, create_mock_common_service, create_mock_dm_service,
    create_mock_lists_service, create_mock_nap_environment, create_mock_nostr_store, mock_pubkey,
    parse_common_profile,
};
use kehto_runtime::ServiceHandler;
use serde_json::{Value, json};

fn drive(service: &mut MockService, store: &MockNostrStore, step: &Value) -> Value {
    let args = &step["args"];
    let arg = |index: usize| args[index].as_str().unwrap();
    match step["method"].as_str() {
        Some("publish") => return store.publish(&args[0], arg(1)),
        Some("signOut") => service.sign_out(),
        Some("signIn") => service.sign_in(arg(0)),
        Some("setAvailable") => service.set_available(args[0].as_bool().unwrap()),
        Some("receive") => return json!(service.receive_dm(arg(0), arg(1), args[2].as_str())),
        Some("onWindowDestroyed") => service.on_window_destroyed(arg(0)),
        Some("onCapabilityRevoked") => service.on_capability_revoked(arg(0), args[1].as_str()),
        Some(unknown) => panic!("missing control {unknown}"),
        None => {
            let outputs = service.dispatch(step["windowId"].as_str().unwrap(), &step["message"]);
            let addressed = step["sent"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|row| row["windowId"] == step["windowId"])
                .map(|row| row["message"].clone())
                .collect::<Vec<_>>();
            assert_eq!(outputs, addressed);
        }
    }
    Value::Null
}

#[test]
fn web_mock_transcripts_and_final_state_match() {
    let traces: Vec<Value> = serde_json::from_str(include_str!("web/social.json")).unwrap();
    for trace in traces {
        let domain = trace["domain"].as_str().unwrap();
        let config = &trace["options"];
        let store = create_mock_nostr_store();
        let options = MockOptions {
            store: Some(store.clone()),
            ..MockOptions::default()
        }
        .with_seed(config["seed"].as_u64().unwrap_or(1) as u32)
        .with_override(domain, config.clone());
        let mut service = match domain {
            "common" => create_mock_common_service(options),
            "lists" => create_mock_lists_service(options),
            "dm" => create_mock_dm_service(options),
            _ => panic!("unknown social mock {domain}"),
        };
        let initial = service.mock.state();
        let mut cursor = 0;
        for (index, step) in trace["steps"].as_array().unwrap().iter().enumerate() {
            assert_eq!(
                drive(&mut service, &store, step),
                step["result"],
                "{domain} step {index}"
            );
            let sent = service.mock.sent();
            assert_eq!(json!(sent[cursor..]), step["sent"], "{domain} step {index}");
            cursor = sent.len();
        }
        assert_eq!(service.mock.state(), trace["state"], "{domain} state");
        service.mock.reset();
        assert_eq!(service.mock.state(), initial);
        assert!(service.mock.sent().is_empty());
    }
}

#[test]
fn social_mutations_feed_identity_and_leave_private_history_out_of_the_event_store() {
    let options = MockOptions::default().with_domains(["common", "lists", "dm", "identity"]);
    let env = create_mock_nap_environment(options);
    let common = env.get("common").unwrap();
    let identity = env.get("identity").unwrap();
    let lists = env.get("lists").unwrap();
    let dm = env.get("dm").unwrap();
    let target = mock_pubkey("new-person");
    let encoded = common.dispatch(
        "reader",
        &json!({
            "type":"common.encodeNip19","id":"encode","input":{"type":"npub","hex":target}
        }),
    );
    let added = common.dispatch(
        "reader",
        &json!({
            "type":"common.follow","id":"follow","pubkeys":[encoded[0]["value"]]
        }),
    );
    assert_eq!(added[0]["event"]["kind"], 3);
    let follows = identity.dispatch(
        "other",
        &json!({"type":"identity.getFollows","id":"follows"}),
    );
    assert!(
        follows[0]["pubkeys"]
            .as_array()
            .unwrap()
            .contains(&json!(target))
    );
    let edited = lists.dispatch(
        "reader",
        &json!({
            "type":"lists.add","id":"mute","list":{"kind":10000},
            "items":[{"itemType":"pubkey","value":target}]
        }),
    );
    assert_eq!(edited[0]["added"], 1);
    let mutes = identity.dispatch("other", &json!({"type":"identity.getMutes","id":"mutes"}));
    assert!(
        mutes[0]["pubkeys"]
            .as_array()
            .unwrap()
            .contains(&json!(target))
    );
    let before = env.store.events();
    assert!(dm.receive_dm("bob", "private", None).is_some());
    assert_eq!(env.store.events(), before);
    assert!(common.receive_dm("bob", "private", None).is_none());
    env.reset_all();
    let follows = identity.dispatch(
        "reader",
        &json!({"type":"identity.getFollows","id":"reset"}),
    );
    assert!(
        !follows[0]["pubkeys"]
            .as_array()
            .unwrap()
            .contains(&json!(target))
    );
}

#[test]
fn reject_tlv_length_overflow_before_it_can_change_a_following_field() {
    let common = create_mock_common_service(MockOptions::default());
    // Web truncates an oversized TLV length to one byte. Reject malformed
    // encodings and identifiers beyond the draft's recommended bound.
    for relays in [
        vec!["x".repeat(256)],
        vec!["x".repeat(255); 30],
        vec!["x".repeat(255); 14],
    ] {
        let result = common.dispatch(
            "w",
            &json!({
                "type":"common.encodeNip19","id":"id",
                "input":{"type":"nprofile","pubkey":mock_pubkey("bob"),"relays":relays}
            }),
        );
        assert_eq!(result[0]["error"], "invalid-nip19");
    }
    assert!(
        common
            .dispatch("w", &json!({"type":"common.follows.result","id":"id"}))
            .is_empty()
    );
    assert!(parse_common_profile("not-json").is_none());
    assert_eq!(
        parse_common_profile(r#"{"display_name":0,"note":"keep"}"#),
        Some(json!({"note":"keep"}))
    );
}

#[test]
fn missed_window_cleanup_cannot_cancel_another_subscriber() {
    let mut dm = create_mock_dm_service(MockOptions::default());
    for window in ["a", "b", "a"] {
        dm.dispatch(window, &json!({"type":"dm.subscribe","id":window}));
    }
    dm.on_window_destroyed("a");
    let first = dm.mock.sent().len();
    dm.receive_dm("bob", "still visible", None).unwrap();
    let sent = dm.mock.sent();
    assert_eq!(sent.len(), first + 1);
    assert_eq!(sent[first].window_id, "b");
    assert_eq!(sent[first].message["type"], "dm.message");
    assert!(sent[first].message.get("id").is_none());
    dm.on_capability_revoked("b", None);
    dm.receive_dm("bob", "no recipients", None).unwrap();
    assert_eq!(dm.mock.sent(), sent);
}
