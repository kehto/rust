//! Registered services deliver to the bound runtime endpoint.
use kehto_mocks::*;
use kehto_runtime::{Runtime, ServiceHandler, SessionEntry};
use serde_json::json;

#[test]
fn the_runtime_binds_each_serial_session_to_its_original_endpoint() {
    let mut runtime = Runtime::default();
    let service = create_mock_serial_service(MockOptions::default());
    runtime.register_service("serial", service.clone());
    let session = |id: &str| SessionEntry::new(id, "desk", "artifact").with_domains(["serial"]);
    let owner = runtime.register_session(session("owner"));
    let other = runtime.register_session(session("other"));
    let result = runtime.handle_bound_message(
        &owner,
        &json!({"type":"serial.open","id":"s","request":{"options":{"baudRate":115200}}}),
    );
    let id = result[0].message["session"]["id"].as_str().unwrap();
    let write = json!({"type":"serial.write","id":"w","sessionId":id,"data":[97]});
    assert_eq!(
        runtime.handle_bound_message(&other, &write)[0].message["error"],
        "session not found"
    );
    assert!(service.serial_receive(id, b"hardware"));
    let delivery = runtime.drain_deliveries();
    assert_eq!(delivery.len(), 1);
    assert_eq!(delivery[0].message["event"]["data"], json!(b"hardware"));
    let replacement = runtime.register_session(session("owner"));
    assert!(runtime.handle_bound_message(&owner, &write).is_empty());
    assert_eq!(
        runtime.handle_bound_message(&replacement, &write)[0].message["error"],
        "session not found"
    );
    assert!(!service.serial_receive(id, b"late"));
}

#[test]
fn registered_gamepads_and_peers_deliver_only_through_their_live_windows() {
    let mut runtime = Runtime::default();
    let rtc = create_mock_webrtc_service(MockOptions::default());
    let gamepad = create_mock_gamepad_service(MockOptions::default());
    runtime.register_service("gamepad", gamepad.clone());
    runtime.register_service("webrtc", rtc.clone());
    let register =
        |id: &str| SessionEntry::new(id, "desk", "artifact").with_domains(["gamepad", "webrtc"]);
    let a = runtime.register_session(register("a"));
    let b = runtime.register_session(register("b"));
    let sub = json!({"type":"gamepad.subscribe"});
    for token in [&a, &b] {
        let sent = runtime.handle_bound_message(token, &sub);
        assert_eq!(sent[0].message["type"], "gamepad.state");
    }
    gamepad.gamepad_press("a", 0, 1, None);
    let live = runtime.drain_deliveries();
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].window_id, "a");
    let join =
        json!({"type":"webrtc.open","id":"o","request":{"scope":{"type":"room","room":"demo"}}});
    let first = runtime.handle_bound_message(&a, &join);
    let session_id = &first[0].message["session"]["id"];
    let second = runtime.handle_bound_message(&b, &join);
    assert_eq!(second.len(), 5);
    let delivered = runtime.handle_bound_message(
        &a,
        &json!({"type":"webrtc.send","id":"s","sessionId":session_id,"payload":"data"}),
    );
    assert_eq!(delivered.len(), 2);
    assert_eq!(delivered[1].window_id, "b");
    assert_eq!(delivered[1].message["event"]["from"], mock_pubkey("alice"));
    let mut controls = rtc.clone();
    controls.on_capability_revoked("b", None);
    assert_eq!(
        rtc.mock.state()["sessions"][session_id.as_str().unwrap()]["session"]["state"],
        "open"
    );
    runtime.unregister_session("a");
    assert!(rtc.mock.advance_by(5).is_empty());
    assert!(!rtc.webrtc_peer_message(session_id.as_str().unwrap(), 0, None));
}
