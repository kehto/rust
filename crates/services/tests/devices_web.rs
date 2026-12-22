//! Play the public kehto/web service handlers' transcripts through a real
//! runtime with matching approved host callbacks. See devices-web.mjs.

use kehto_runtime::{
    Delivery, PermissionAdapter, PermissionRuleAction, Runtime, RuntimeAdapter, RuntimePermissions,
    SessionEntry, create_runtime,
};
use kehto_services::devices::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

fn reference() -> Value {
    serde_json::from_str(include_str!("devices-web.json")).unwrap()
}

fn entry(window: &str) -> SessionEntry {
    SessionEntry::new(
        window,
        "my-napplet",
        "186ea5fd14e88fd1ac49351759e7ab906fa94892002b60bf7f5a428f28ca1c99",
    )
    .with_manifest_key(
        "nip5d:35129:79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798:my-napplet",
    )
    .with_domains(["serial", "ble", "webrtc", "gamepad"])
}

fn runtime_with(adapter: PermissionAdapter) -> Runtime {
    let mut runtime = create_runtime(RuntimeAdapter {
        permissions: Some(RuntimePermissions::new(adapter).unwrap()),
        ..Default::default()
    });
    for window in ["one", "two"] {
        let token = runtime.register_session(entry(window));
        assert!(runtime.is_current(&token));
    }
    runtime
}

fn runtime() -> Runtime {
    runtime_with(PermissionAdapter {
        default_decision: Some(Box::new(|_, _| PermissionRuleAction::Allow)),
        ..Default::default()
    })
}

fn replay(runtime: &mut Runtime, domain: &str) {
    for case in reference()[domain].as_array().unwrap() {
        let window = case["windowId"].as_str().unwrap();
        let request = &case["request"];
        let deliveries = runtime.handle_message(window, request);
        let mut replies = Vec::new();
        for delivery in deliveries {
            assert_eq!(delivery.window_id, window);
            assert!(runtime.is_current(&delivery.token));
            replies.push(delivery.message);
        }
        assert_eq!(Value::Array(replies), case["replies"], "{domain} {request}");
    }
    assert!(runtime.drain_deliveries().is_empty());
}

fn serial_session() -> SerialSession {
    SerialSession {
        id: "serial-1".into(),
        state: DeviceState::Open,
        info: Some(SerialPortInfo {
            identifiers: SerialPortFilter {
                usb_vendor_id: Some(9025),
                ..Default::default()
            },
            display_name: None,
        }),
    }
}

fn serial_options() -> SerialServiceOptions {
    SerialServiceOptions {
        select: Some(Box::new(|_, _, _| Ok("serial:device:controller".into()))),
        open: Some(Box::new(|_, _| Ok(serial_session()))),
        close: Some(Box::new(|_, _, _| Ok(()))),
        ..Default::default()
    }
}

#[test]
fn serial_reference_transcript() {
    let mut host = runtime();
    host.register_service(
        "serial",
        create_serial_service(SerialServiceOptions {
            open: Some(Box::new(|request, ctx| {
                assert_eq!(request.options.baud_rate, 115200);
                assert_eq!(ctx.device_scope, "serial:device:controller");
                assert!(ctx.emit_data(b"OK\n"));
                Ok(serial_session())
            })),
            write: Some(Box::new(|_, data, _| {
                assert_eq!(data, b"ping\n");
                Ok(())
            })),
            ..serial_options()
        }),
    );
    replay(&mut host, "serial");
}

const BATTERY: uuid::Uuid = uuid::uuid!("0000180f-0000-1000-8000-00805f9b34fb");
const LEVEL: uuid::Uuid = uuid::uuid!("00002a19-0000-1000-8000-00805f9b34fb");

fn ble_session() -> BleSession {
    BleSession {
        id: "ble-1".into(),
        state: DeviceState::Open,
        device: BleDeviceInfo {
            id: "meter-1".into(),
            name: Some("Battery".into()),
            services: Some(vec![BATTERY]),
        },
    }
}

fn ble_options() -> BleServiceOptions {
    BleServiceOptions {
        select: Some(Box::new(|_, _, _| Ok("ble:device:meter".into()))),
        open: Some(Box::new(|_, _| Ok(ble_session()))),
        close: Some(Box::new(|_, _, _| Ok(()))),
        ..Default::default()
    }
}

#[test]
fn ble_reference_transcript() {
    let mut host = runtime();
    host.register_service(
        "ble",
        create_ble_service(BleServiceOptions {
            services: Some(Box::new(|_, _| {
                Ok(vec![BleService {
                    uuid: BATTERY,
                    characteristics: vec![BleCharacteristic {
                        uuid: LEVEL,
                        properties: BleCharacteristicProperties {
                            read: Some(true),
                            notify: Some(true),
                            ..Default::default()
                        },
                    }],
                }])
            })),
            read: Some(Box::new(|_, _, _| Ok(vec![87]))),
            write: Some(Box::new(|_, _, data, options, _| {
                assert_eq!(data, [1, 2]);
                assert!(matches!(
                    options.unwrap().response,
                    Some(BleWriteResponse::WithResponse)
                ));
                Ok(())
            })),
            subscribe: Some(Box::new(|_, _, _| Ok(()))),
            unsubscribe: Some(Box::new(|_, _, _| Ok(()))),
            ..ble_options()
        }),
    );
    replay(&mut host, "ble");
}

fn peer_plan() -> WebrtcOpenPlan {
    WebrtcOpenPlan {
        resource: format!("peer:{}", "7".repeat(64)),
        signaling_relay_urls: vec!["wss://signal.example".into()],
        ice_endpoints: vec![],
    }
}

fn peer_session() -> WebrtcSession {
    WebrtcSession {
        id: "sess-1".into(),
        channel: "chat".into(),
        state: WebrtcState::Open,
        max_payload_bytes: Some(4),
        protocol: None,
        ordered: None,
        max_retransmits: None,
    }
}

fn peer_options() -> WebrtcServiceOptions {
    WebrtcServiceOptions {
        plan_open: Some(Box::new(|_, _| Ok(peer_plan()))),
        open: Some(Box::new(|_, _, _| Ok(peer_session()))),
        close: Some(Box::new(|_, _, _| Ok(()))),
        ..Default::default()
    }
}

#[test]
fn webrtc_reference_transcript() {
    let mut host = runtime();
    host.register_service(
        "webrtc",
        create_webrtc_service(WebrtcServiceOptions {
            open: Some(Box::new(|_, ctx, plan| {
                assert_eq!(plan.resource, peer_plan().resource);
                assert!(ctx.emit_state(WebrtcState::Open));
                Ok(peer_session())
            })),
            send: Some(Box::new(|_, payload, _| {
                assert_eq!(payload, "ab");
                Ok(())
            })),
            send_bytes: Some(Box::new(|_, bytes, _| {
                assert_eq!(bytes, [0, 1, 2, 255]);
                Ok(())
            })),
            ..peer_options()
        }),
    );
    replay(&mut host, "webrtc");
}

fn xbox_pad() -> GamepadPadSample {
    GamepadPadSample {
        index: 1,
        id: "Xbox Wireless Controller".into(),
        mapping: "standard".into(),
        connected: true,
        timestamp: 18235.4,
        axes: vec![0.0, -1.0, 0.0, 0.0],
        buttons: vec![true, false]
            .into_iter()
            .map(|pressed| GamepadButtonSample {
                value: f64::from(pressed),
                pressed,
                touched: Some(pressed),
            })
            .collect(),
    }
}

fn snapshot(delivery: Delivery) -> Value {
    json!({"windowId":delivery.window_id, "message":delivery.message})
}

#[test]
fn gamepad_reference_focus_transitions() {
    let mut host = runtime();
    let owner = Arc::new(Mutex::new(Some("one".to_owned())));
    let focused = owner.clone();
    let handler = create_gamepad_service(GamepadServiceOptions {
        read_gamepads: Box::new(|| Ok(vec![None, Some(xbox_pad())])),
        get_focused_window: Box::new(move || focused.lock().unwrap().clone()),
        is_host_active: Box::new(|| true),
        ..Default::default()
    });
    let poll = handler.refresh_handle();
    host.register_service("gamepad", handler);
    let mut seen = Vec::new();
    for window in ["one", "two"] {
        seen.extend(host.handle_message(window, &json!({"type":"gamepad.subscribe"})));
    }
    assert!(poll.should_poll());
    for window in [Some("two".to_owned()), None] {
        *owner.lock().unwrap() = window;
        poll.refresh();
        seen.extend(host.drain_deliveries());
        poll.refresh();
        assert!(host.drain_deliveries().is_empty());
    }
    let wire: Vec<_> = seen.into_iter().map(snapshot).collect();
    assert_eq!(Value::Array(wire), reference()["gamepad"]);
    host.unregister_service("gamepad");
    assert!(!poll.should_poll());
}

fn one(host: &mut Runtime, request: Value) -> Value {
    let mut replies = host.handle_message("one", &request);
    assert_eq!(replies.len(), 1, "{request} returned {replies:?}");
    let delivery = replies.remove(0);
    assert_eq!(delivery.window_id, "one");
    assert!(host.is_current(&delivery.token));
    assert_eq!(delivery.message["id"], request["id"]);
    delivery.message
}

fn denied_scope(scope: &'static str) -> Runtime {
    runtime_with(PermissionAdapter {
        default_decision: Some(Box::new(move |_, missing| {
            if missing.iter().any(|req| req.scope.value == scope) {
                PermissionRuleAction::Deny
            } else {
                PermissionRuleAction::Allow
            }
        })),
        ..Default::default()
    })
}

#[path = "devices/gamepad.rs"]
mod gamepad;

#[path = "devices/serial.rs"]
mod serial;

#[path = "devices/ble.rs"]
mod ble;

#[path = "devices/webrtc.rs"]
mod webrtc;

#[test]
fn the_runtime_requires_an_approval_adapter_before_any_native_operation() {
    let mut host = Runtime::default();
    host.register_session(entry("one"));
    host.register_service(
        "serial",
        create_serial_service(SerialServiceOptions {
            select: Some(Box::new(|_, _, _| panic!("missing approval"))),
            ..serial_options()
        }),
    );
    host.register_service(
        "ble",
        create_ble_service(BleServiceOptions {
            select: Some(Box::new(|_, _, _| panic!("missing approval"))),
            ..ble_options()
        }),
    );
    host.register_service(
        "webrtc",
        create_webrtc_service(WebrtcServiceOptions {
            plan_open: Some(Box::new(|_, _| panic!("missing approval"))),
            ..peer_options()
        }),
    );
    host.register_service(
        "gamepad",
        create_gamepad_service(GamepadServiceOptions {
            read_gamepads: Box::new(|| panic!("missing approval")),
            ..Default::default()
        }),
    );
    for (domain, index, error) in [
        ("serial", 1, "approval unavailable"),
        ("ble", 1, "approval unavailable"),
        ("webrtc", 0, "webrtc approval unavailable"),
    ] {
        assert_eq!(
            one(&mut host, reference()[domain][index]["request"].clone())["error"],
            error
        );
    }
    assert_eq!(
        one(&mut host, json!({"type":"gamepad.subscribe"}))["reason"],
        "unavailable"
    );
}

#[path = "devices/approvals.rs"]
mod approvals;

#[path = "devices/pending.rs"]
mod pending;

#[test]
fn the_host_lists_the_same_service_descriptors_as_the_web_registry() {
    use kehto_runtime::ServiceHandler;
    let descriptors = [
        create_serial_service(SerialServiceOptions::default()).descriptor(),
        create_ble_service(BleServiceOptions::default()).descriptor(),
        create_webrtc_service(WebrtcServiceOptions::default()).descriptor(),
        create_gamepad_service(GamepadServiceOptions::default()).descriptor(),
    ];
    assert_eq!(json!(descriptors), reference()["descriptors"]);
}
