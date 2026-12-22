//! Failed backend work and selective grants must stay scoped to the operation.

use super::*;

fn deny_operation(operation: &'static str) -> Runtime {
    runtime_with(PermissionAdapter {
        default_decision: Some(Box::new(move |_, missing| {
            if missing.iter().any(|req| req.operation == operation) {
                PermissionRuleAction::Deny
            } else {
                PermissionRuleAction::Allow
            }
        })),
        ..Default::default()
    })
}

#[test]
fn granting_the_serial_open_alone_does_not_grant_writes() {
    for deny in [false, true] {
        let mut host = if deny {
            deny_operation("serial.write")
        } else {
            runtime()
        };
        host.register_service(
            "serial",
            create_serial_service(SerialServiceOptions {
                write: Some(Box::new(move |_, _, _| {
                    assert!(!deny);
                    Err(DeviceError::WRITE_FAILED)
                })),
                ..serial_options()
            }),
        );
        let calls = &reference()["serial"];
        assert!(
            one(&mut host, calls[1]["request"].clone())
                .get("error")
                .is_none()
        );
        let reply = one(&mut host, calls[2]["request"].clone());
        assert_eq!(
            reply["error"],
            if deny {
                "policy denied"
            } else {
                "write failed"
            }
        );
        assert!(
            one(&mut host, calls[5]["request"].clone())
                .get("error")
                .is_none()
        );
    }
}

#[test]
fn gatt_access_is_scoped_separately_for_discovery_writes_and_notifications() {
    let calls = &reference()["ble"];
    for index in [2, 5, 8, 9] {
        let request = &calls[index]["request"];
        let operation = match index {
            2 => "ble.services",
            5 => "ble.write",
            8 => "ble.subscribe",
            _ => "ble.unsubscribe",
        };
        let mut host = deny_operation(operation);
        let options = BleServiceOptions {
            services: Some(Box::new(|_, _| panic!("missing grant"))),
            write: Some(Box::new(|_, _, _, _, _| panic!("missing grant"))),
            subscribe: Some(Box::new(|_, _, _| panic!("missing grant"))),
            unsubscribe: Some(Box::new(|_, _, _| panic!("missing grant"))),
            ..ble_options()
        };
        host.register_service("ble", create_ble_service(options));
        one(&mut host, calls[1]["request"].clone());
        let reply = one(&mut host, request.clone());
        assert_eq!(reply["error"], "policy denied");
    }
}

#[test]
fn malformed_gatt_targets_and_write_modes_cannot_reach_the_backend() {
    let mut host = runtime();
    let options = BleServiceOptions {
        services: Some(Box::new(|_, _| Err(DeviceError::DEVICE_DISCONNECTED))),
        write: Some(Box::new(|_, _, _, _, _| panic!("invalid write"))),
        ..ble_options()
    };
    host.register_service("ble", create_ble_service(options));
    let calls = &reference()["ble"];
    one(&mut host, calls[1]["request"].clone());
    assert_eq!(
        one(&mut host, calls[2]["request"].clone())["error"],
        "device disconnected"
    );
    for (field, invalid) in [
        ("target", json!(false)),
        ("options", json!({"response":"invalid"})),
    ] {
        let mut request = calls[5]["request"].clone();
        request["id"] = json!(field);
        request[field] = invalid;
        assert_eq!(one(&mut host, request)["error"], "invalid data");
    }
}

#[test]
fn native_send_failures_are_reported_without_disclosing_peer_or_backend_data() {
    let calls = &reference()["webrtc"];
    let mut host = runtime();
    let options = WebrtcServiceOptions {
        send: Some(Box::new(|_, _, _| Err(DeviceError::PEER_UNAVAILABLE))),
        send_bytes: Some(Box::new(|_, _, _| Err(DeviceError::SESSION_CLOSED))),
        ..peer_options()
    };
    host.register_service("webrtc", create_webrtc_service(options));
    one(&mut host, calls[0]["request"].clone());
    let missing = json!({"type":"webrtc.send","id":"missing","payload":false});
    assert_eq!(one(&mut host, missing)["error"], "session not found");
    for (index, error) in [(1, "peer unavailable"), (3, "session closed")] {
        let request = &calls[index]["request"];
        let response = one(&mut host, request.clone());
        let result_type = format!("{}.result", request["type"].as_str().unwrap());
        assert_eq!(
            response,
            json!({"type":result_type,"error":error,"id":request["id"]})
        );
    }
}

#[test]
fn private_choosers_and_plans_are_required_even_with_a_permissive_policy() {
    let mut host = runtime();
    let calls = reference();
    host.register_service(
        "serial",
        create_serial_service(SerialServiceOptions {
            select: None,
            open: Some(Box::new(|_, _| panic!("unplanned device"))),
            ..serial_options()
        }),
    );
    assert_eq!(
        one(&mut host, calls["serial"][1]["request"].clone())["error"],
        "policy denied"
    );
    for (plan, error) in [
        (None, "webrtc approval unavailable"),
        (
            Some(
                Box::new(|_: &WebrtcOpenRequest, _: &str| Err(DeviceError::UNSUPPORTED_SCOPE))
                    as WebrtcPlanOpen,
            ),
            "unsupported scope",
        ),
    ] {
        host.register_service(
            "webrtc",
            create_webrtc_service(WebrtcServiceOptions {
                plan_open: plan,
                open: Some(Box::new(|_, _, _| panic!("unplanned peer"))),
                ..peer_options()
            }),
        );
        let mut request = calls["webrtc"][0]["request"].clone();
        request["id"] = json!(error);
        assert_eq!(one(&mut host, request)["error"], error);
    }
}
