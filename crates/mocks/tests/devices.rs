//! Isolation, validation and lifecycle boundaries beyond the happy-path web vectors.
use kehto_mocks::*;
use kehto_runtime::ServiceHandler;
use serde_json::{Value, json};

fn open(service: &MockService, window: &str, request: Value) -> String {
    let msg =
        json!({"type":format!("{}.open",service.descriptor().name),"id":"o","request":request});
    let result = service.dispatch(window, &msg);
    result[0]["session"]["id"].as_str().unwrap().to_owned()
}

fn serial_request() -> Value {
    json!({"options":{"baudRate":115200,"bufferSize":256,"dataBits":8,"stopBits":1,"parity":"even","flowControl":"hardware"}})
}

#[test]
fn serial_chooser_redacts_backend_fields_and_accepts_a_custom_transform() {
    let port = json!({"displayName":"synthetic","path":"/dev/private","handle":123});
    let opts = MockOptions {
        serial_echo: Some(|bytes| bytes.iter().copied().rev().collect()),
        ..MockOptions::default().with_override("serial", json!({"ports":[port]}))
    };
    let mut service = create_mock_serial_service(opts);
    assert!(
        service
            .dispatch(
                "w",
                &json!({"type":"serial.open","request":serial_request()})
            )
            .is_empty()
    );
    for key in [
        "dataBits",
        "stopBits",
        "baudRate",
        "bufferSize",
        "parity",
        "flowControl",
    ] {
        let mut bad = serial_request();
        bad["options"][key] = json!(-1);
        let request = json!({"type":"serial.open","id":"bad","request":bad});
        assert_eq!(service.dispatch("w", &request)[0]["error"], "open failed");
    }
    let id = open(&service, "w", serial_request());
    assert_eq!(id, "serial-1");
    assert_eq!(
        service.mock.sent().last().unwrap().message["session"]["info"],
        json!({"displayName":"synthetic"})
    );
    let write = json!({"type":"serial.write","id":"a","sessionId":id,"data":[7,8]});
    let replies = service.dispatch("w", &write);
    assert_eq!(replies[1]["event"]["data"], json!([8, 7]));
    assert_eq!(
        service.mock.state()["sessions"][&id]["writes"],
        json!([[7, 8]])
    );
    assert!(!service.serial_disconnect("unknown", None));
    service.on_capability_revoked("w", Some("unrelated"));
    assert!(service.serial_receive(&id, &[0]));
    let second = open(&service, "another", serial_request());
    service.on_capability_revoked("w", None);
    assert!(!service.serial_receive(&id, &[1]));
    assert!(service.serial_receive(&second, &[1]));
    service.mock.reset();
    assert_eq!(open(&service, "w", serial_request()), id);
}

#[test]
fn bluetooth_targets_use_canonical_identifiers() {
    for (name, num) in [
        ("generic_access", 0x1800),
        ("device_information", 0x180a),
        ("battery_service", 0x180f),
        ("battery_level", 0x2a19),
        ("client_characteristic_configuration", 0x2902),
    ] {
        assert_eq!(canonical_ble_uuid(name), canonical_ble_uuid(num));
    }
    assert_eq!(canonical_ble_uuid(" 0x2A19 "), canonical_ble_uuid("2a19"));
    assert_eq!(canonical_ble_uuid(" Unknown "), "unknown");
    assert_eq!(canonical_ble_uuid(-1), "-1");
    assert_eq!(canonical_ble_uuid(u64::MAX), u64::MAX.to_string());
    assert_eq!(
        canonical_ble_uuid("6E400001-B5A3-F393-E0A9-E50E24DCCA9E"),
        FIXTURES["MOCK_BLE_UUIDS"]["uartService"]
    );
}

#[test]
fn gatt_grants_isolate_subscriptions_and_per_session_writes() {
    let target = json!({"service":"battery_service","characteristic":"battery_level"});
    let device = json!({"id":"opaque","name":"battery","backend":"private","services":[
        {"uuid":canonical_ble_uuid("battery_service"),"characteristics":[{
            "uuid":canonical_ble_uuid("battery_level"),"properties":{"read":true,"write":true,"indicate":true},"value":[87]}]}
    ]});
    let mut service = create_mock_ble_service(
        MockOptions::default().with_override("ble", json!({"device":device})),
    );
    let invalid =
        json!({"type":"ble.open","id":"bad","request":{"acceptAllDevices":true,"filters":[]}});
    assert_eq!(service.dispatch("w", &invalid)[0]["error"], "open failed");
    let request = json!({"filters":[{"services":["battery_service"]}],"optionalServices":["battery_service"]});
    let first = open(&service, "w", request.clone());
    let second = open(&service, "v", request);
    assert!(
        !service
            .mock
            .sent()
            .last()
            .unwrap()
            .message
            .to_string()
            .contains("private")
    );
    for route in [
        "services",
        "write",
        "subscribe",
        "unsubscribe",
        "read",
        "close",
    ] {
        let msg = json!({"type":format!("ble.{route}"),"id":"wrong","sessionId":first,"target":target,"data":[0]});
        assert_eq!(service.dispatch("v", &msg)[0]["error"], "session not found");
    }
    let mut write = json!({"type":"ble.write","id":"change","sessionId":first,"target":target,"data":[36],"options":{"response":"without-response"}});
    assert_eq!(
        service.dispatch("w", &write)[0]["error"],
        "operation not supported"
    );
    write["options"]["response"] = json!("with-response");
    assert!(service.dispatch("w", &write)[0].get("error").is_none());
    for (window, id, value) in [("w", &first, 36), ("v", &second, 87)] {
        let msg = json!({"type":"ble.read","id":"read","target":target,"sessionId":id});
        assert_eq!(service.dispatch(window, &msg)[0]["data"], json!([value]));
    }
    let subscribe = json!({"type":"ble.subscribe","id":"sub","target":target,"sessionId":first});
    service.dispatch("w", &subscribe);
    assert!(!service.ble_notify(
        &first,
        json!({"service":"missing","characteristic":"bad"}),
        &[1]
    ));
    assert!(!service.ble_notify(&first, 0x2a37, &[88]));
    assert!(service.ble_notify(&first, 0x2a19, &[88]));
    assert!(!service.ble_notify(&second, 0x2a19, &[88]));
    service.on_capability_revoked("w", None);
    assert_eq!(
        service.mock.state()["sessions"][&first]["subscriptions"],
        json!([])
    );
    assert!(!service.ble_notify(&first, 0x2a19, &[89]));
    service.on_window_destroyed("w");
    assert!(service.mock.state()["sessions"].get(&first).is_none());
    assert!(service.ble_disconnect(&second, None));
}

#[test]
fn malformed_display_descriptors_are_rejected_and_batches_commit_atomically() {
    let panel = json!({"id":"panel","height":2,"width":2,"type":"eink","path":"private"});
    let displays = json!([{"id":"zero","height":1,"width":0},{"id":"flat","height":0,"width":1},{"id":"overflow","width":u64::MAX,"height":3},
        {"width":1,"height":2},{"id":"bad","height":2,"width":3,"type":"not-real"},panel,panel]);
    let service = create_mock_display_service(
        MockOptions::default().with_override("display", json!({"displays":displays})),
    );
    let list = service.dispatch("w", &json!({"type":"display.list","id":"l"}));
    assert_eq!(
        list[0]["displays"],
        json!([{"id":"panel","height":2,"width":2,"type":"eink"}])
    );
    let mut push = json!({"type":"display.push","id":"p","displayId":"panel","pixels":[
        {"x":0,"y":1,"bytes":[3,4,5]},{"x":1,"y":0,"bytes":[9,10,256]}]});
    assert_eq!(service.dispatch("w", &push)[0]["error"], "invalid-pixel");
    assert_eq!(service.display_pixel_at("panel", 0, 1), Some([0, 0, 0]));
    assert_eq!(service.mock.state()["batches"], json!({}));
    push["pixels"][1]["bytes"][2] = json!(255);
    service.dispatch("w", &push);
    assert_eq!(service.display_pixel_at("panel", 1, 0), Some([9, 10, 255]));
    assert_eq!(service.display_pixel_at("panel", 0, 1), Some([3, 4, 5]));
    assert_eq!(service.display_pixel_at("panel", 2, 0), None);
    assert_eq!(service.display_pixel_at("unknown", 0, 1), None);
    assert_eq!(service.mock.state()["batches"]["panel"], 1);
    service.mock.reset();
    assert_eq!(service.display_pixel_at("panel", 0, 1), Some([0, 0, 0]));
    let default = create_mock_display_service(
        MockOptions::default().with_override("display", json!({"denied":["badge"]})),
    );
    assert_eq!(default.display_pixel_at("badge", 31, 7), Some([0, 0, 0]));
}

#[test]
fn gamepad_focus_lifecycle_and_autoplay_use_the_configured_clock() {
    let mut service = create_mock_gamepad_service(
        MockOptions::default().with_override("gamepad", json!({"autoplay":true,"tickMs":9})),
    );
    let subscribe = json!({"type":"gamepad.subscribe"});
    service.dispatch("a", &subscribe);
    service.dispatch("b", &subscribe);
    service.gamepad_press("a", 0, 0, Some(3.0));
    service.gamepad_set_axes("a", 0, &[f64::NAN]);
    assert_eq!(service.mock.state()["pads"][0]["axes"], json!([0]));
    assert_eq!(service.mock.state()["pads"][0]["buttons"][0]["value"], 1);
    assert!(service.mock.advance_by(8).is_empty());
    let tick = service.mock.advance_by(1);
    // Autoplay expands the axis list, so the unfocused client gets an updated neutral shape.
    assert_eq!(tick.len(), 2);
    assert_eq!(tick[1].window_id, "b");
    assert_eq!(tick[1].message["pads"][0]["axes"], json!([0, 0]));
    assert_eq!(tick[0].message["pads"][0]["axes"], json!([0, 0.05]));
    assert_eq!(tick[0].window_id, "a");
    service.on_capability_revoked("a", None);
    assert!(service.mock.advance_by(9).is_empty());
    service.gamepad_set_focus(Some("b"));
    assert_eq!(service.mock.sent().last().unwrap().message["focused"], true);
    service.gamepad_set_focus(None);
    assert_eq!(
        service.mock.sent().last().unwrap().message["pads"][0]["timestamp"],
        0
    );
    service.on_window_destroyed("b");
    let state = service.mock.state();
    service.mock.advance_by(90);
    assert_eq!(service.mock.state(), state);
    service.mock.reset();
    assert_eq!(service.mock.state()["ticks"], 0);
}

#[test]
fn gamepad_connection_keeps_slots_stable_and_ignores_invalid_devices() {
    let service = create_mock_gamepad_service(MockOptions::default());
    let pad = standard_gamepad(3, "fourth");
    service.gamepad_connect(pad);
    let state = service.mock.state();
    assert!(state["pads"][2].is_null());
    assert_eq!(state["pads"][3]["buttons"].as_array().unwrap().len(), 17);
    for invalid in [
        json!({}),
        json!({"index":5}),
        standard_gamepad(usize::MAX, "overflow"),
        standard_gamepad(usize::MAX - 1, "unrepresentable"),
    ] {
        service.gamepad_connect(invalid);
    }
    assert_eq!(state, service.mock.state());
}

#[test]
fn a_control_for_another_domain_cannot_mutate_the_live_simulation() {
    let service = create_mock_theme_service(MockOptions::default());
    let state = service.mock.state();
    assert!(!service.serial_disconnect("1", None));
    assert!(!service.serial_receive("1", &[1]));
    assert!(!service.ble_notify("1", 0x2a19, &[5]));
    assert_eq!(service.display_pixel_at("badge", 0, 0), None);
    service.gamepad_set_focus(Some("w"));
    assert!(!service.webrtc_peer_answer("1"));
    assert!(!service.webrtc_peer_bytes("1", "AQ==", None));
    assert!(!service.webrtc_peer_leave("1", None));
    assert_eq!(service.mock.state(), state);
}

#[test]
fn revoked_owners_cannot_receive_deferred_device_data() {
    let opts = MockOptions {
        latency_ms: 25,
        ..MockOptions::default()
    };
    let mut serial = create_mock_serial_service(opts.clone());
    let open = json!({"type":"serial.open","id":"o","request":serial_request()});
    serial.dispatch("a", &open);
    serial.dispatch("b", &open);
    let response = serial.mock.advance_by(25);
    for packet in response {
        let id = &packet.message["session"]["id"];
        serial.dispatch(
            &packet.window_id,
            &json!({"type":"serial.write","id":"w","sessionId":id,"data":[97]}),
        );
    }
    serial.on_capability_revoked("a", None);
    let sent = serial.mock.advance_by(25);
    assert_eq!(sent.len(), 2);
    assert!(sent.iter().all(|delivery| delivery.window_id == "b"));
    let mut display = create_mock_display_service(opts);
    display.dispatch("a", &json!({"type":"display.list","id":"l"}));
    display.on_capability_revoked("a", None);
    assert!(display.mock.advance_by(25).is_empty());
}

fn direct(peer: &str) -> Value {
    json!({"scope":{"type":"direct","pubkey":peer}})
}

#[test]
fn webrtc_controls_cannot_forge_peer_identity_or_target_a_disallowed_room() {
    let service = create_mock_webrtc_service(MockOptions::default());
    let room = open(
        &service,
        "one",
        json!({"scope":{"type":"room","room":"private","peers":["bob"]}}),
    );
    assert!(!service.webrtc_peer_answer(&room));
    assert!(!service.webrtc_peer_message(&room, 1, None));
    let session = open(&service, "other", direct("alice"));
    assert!(service.webrtc_peer_answer(&session));
    assert!(service.mock.advance_by(5).is_empty());
    assert!(!service.webrtc_peer_message(&session, 0, Some("outsider")));
    assert!(!service.webrtc_peer_bytes(&session, "AB==", None));
    assert!(service.webrtc_peer_message(&session, json!({"from":"outsider"}), Some("alice")));
    assert_eq!(
        service.mock.sent().last().unwrap().message["event"]["from"],
        "alice"
    );
    assert_eq!(service.mock.state()["signals"].as_array().unwrap().len(), 3);
    assert_eq!(
        service.mock.state()["sessions"][&room]["session"]["state"],
        "connecting"
    );
}

#[test]
fn webrtc_destroy_and_permission_revocation_cancel_echoes() {
    let mut service = create_mock_webrtc_service(MockOptions::default());
    let id = open(&service, "w", direct("bob"));
    assert_eq!(service.mock.advance_by(5).len(), 2);
    let send = json!({"type":"webrtc.send","id":"s","sessionId":id,"payload":{"text":"queued"}});
    service.dispatch("w", &send);
    service.on_capability_revoked("w", Some("unrelated"));
    assert_eq!(
        service.mock.state()["sessions"][&id]["session"]["state"],
        "open"
    );
    service.on_permission_revoked("w");
    assert_eq!(
        service.mock.sent().last().unwrap().message["event"]["reason"],
        "policy denied"
    );
    assert!(service.mock.advance_by(100).is_empty());
    service.on_window_destroyed("w");
    assert_eq!(service.mock.state()["identities"], json!({}));
    assert_eq!(service.mock.state()["sessions"], json!({}));
    let new_id = open(&service, "w", direct("carol"));
    service.mock.reset();
    assert!(service.mock.advance_by(100).is_empty());
    assert!(!service.webrtc_peer_answer(&new_id));
    assert_eq!(open(&service, "w", direct("bob")), id);
}

#[test]
fn direct_close_propagates_once_across_overlapping_connections() {
    let opts = MockOptions::default().with_override(
        "webrtc",
        json!({"autoAnswer":false,"identities":{"a":"alice","b":"bob"}}),
    );
    let service = create_mock_webrtc_service(opts);
    let first = open(&service, "a", direct("bob"));
    let second = open(&service, "a", direct("bob"));
    let third = open(&service, "b", direct("alice"));
    let fourth = open(&service, "b", direct("alice"));
    let close = json!({"type":"webrtc.close","id":"c","sessionId":first});
    service.dispatch("a", &close);
    let state = service.mock.state();
    for session in [first, second, third, fourth] {
        assert_eq!(state["sessions"][&session]["session"]["state"], "closed");
    }
    assert_eq!(
        service
            .mock
            .sent()
            .iter()
            .filter(|e| e.message["event"]["type"] == "closed")
            .count(),
        3
    );
}

#[test]
fn canonical_base64_preserves_binary_event_boundaries() {
    assert_eq!(mock_canonical_base64_length(""), Some(0));
    assert_eq!(mock_canonical_base64_length("AAEC/w=="), Some(4));
    for malformed in [
        "AAEC/x==",
        "AQ",
        "AQ==\n",
        "Q Q==",
        "_w==",
        "data:;base64,AA==",
    ] {
        assert_eq!(mock_canonical_base64_length(malformed), None);
    }
}

#[test]
fn the_controller_clock_can_tick_before_a_device_is_connected() {
    let service = create_mock_gamepad_service(
        MockOptions::default().with_override("gamepad", json!({"pads":[null],"autoplay":true})),
    );
    service.dispatch("w", &json!({"type":"gamepad.subscribe"}));
    assert!(service.mock.advance_by(16).is_empty());
    assert_eq!(service.mock.state()["ticks"], 1);
    service.gamepad_press("w", 0, 0, None);
    service.gamepad_connect(standard_gamepad(0, "restored"));
    let state = service.mock.state();
    service.gamepad_press("w", 0, 100, None);
    service.gamepad_release("w", 0, 100);
    service.gamepad_disconnect(10);
    assert_eq!(service.mock.state(), state);
    assert_eq!(service.mock.advance_by(16).len(), 1);
}

#[test]
fn gatt_fixture_normalization_drops_backend_metadata() {
    let uuid = canonical_ble_uuid("battery_level");
    let device = json!({"name":"lab","services":[
        {"uuid":"unsupported"},
        {"uuid":0x180f,"characteristics":[{"uuid":"not-an-id"},
            {"uuid":uuid.to_uppercase(),"properties":{"notify":true,"handle":"secret"},"value":[300]}]}
    ]});
    let service = create_mock_ble_service(
        MockOptions::default().with_override("ble", json!({"device":device})),
    );
    let id = open(
        &service,
        "w",
        json!({"filters":[{"services":["battery_service"]}]}),
    );
    let response = service.dispatch("w", &json!({"type":"ble.services","id":"s","sessionId":id}));
    assert_eq!(
        response[0]["services"],
        json!([{"uuid":canonical_ble_uuid(0x180f),"characteristics":[{"uuid":uuid,"properties":{"notify":true}}]}])
    );
}
