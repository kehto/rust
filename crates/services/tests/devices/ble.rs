//! NAP-BLE operation grants and notification identity.

use super::*;

fn open(host: &mut Runtime) {
    let result = one(host, reference()["ble"][1]["request"].clone());
    assert_eq!(result["session"]["device"]["id"], "meter-1");
    assert!(!result.to_string().contains("ble:device:"));
}

fn action(kind: &str, id: &str, target: &Value) -> Value {
    json!({"type":format!("ble.{kind}"),"id":id,"sessionId":"ble-1","target":target})
}

#[test]
fn permissions_cover_exact_descriptors_and_failures_never_expose_native_details() {
    let mut host =
        denied_scope("ble:device:meter:service:6159:characteristic:10777:descriptor:10498");
    let options = BleServiceOptions {
        read: Some(Box::new(|id, target, ctx| {
            assert_eq!(ctx.device_scope, "ble:device:meter");
            assert_eq!(id, "ble-1");
            assert!(!ctx.emit_notification(BATTERY, LEVEL, b"not subscribed"));
            assert!(!ctx.emit_data(b"wrong domain"));
            match target.descriptor {
                Some(BleUuid::Number(10498)) => panic!("missing descriptor grant"),
                Some(BleUuid::Number(10497)) => Ok(vec![0; MAX_DEVICE_BYTES + 1]),
                Some(_) => Err(DeviceError::DESCRIPTOR_NOT_FOUND),
                None => Ok(vec![87]),
            }
        })),
        write: Some(Box::new(|_, _, _, _, _| Err(DeviceError::WRITE_FAILED))),
        ..ble_options()
    };
    host.register_service("ble", create_ble_service(options));
    open(&mut host);
    let mut target = json!({"service":6159,"characteristic":10777});
    assert_eq!(
        one(&mut host, action("read", "read", &target))["data"],
        json!([87])
    );
    for (id, descriptor, error) in [
        ("denied", 10498, "policy denied"),
        ("oversize", 10497, "invalid data"),
        ("absent", 10499, "descriptor not found"),
    ] {
        target["descriptor"] = json!(descriptor);
        let reply = one(&mut host, action("read", id, &target));
        assert_eq!(reply["error"], error);
        assert!(reply.get("data").is_none());
    }
    let mut write = action("write", "write", &target);
    write["data"] = json!([1]);
    assert_eq!(one(&mut host, write)["error"], "write failed");
}

#[test]
fn subscriptions_bind_uuid_pairs_and_retire_on_replacement_unsubscribe_or_close() {
    let mut host = runtime();
    let contexts = Arc::new(Mutex::new(Vec::new()));
    let subscriptions = contexts.clone();
    let options = BleServiceOptions {
        subscribe: Some(Box::new(move |_, _, ctx| {
            subscriptions.lock().unwrap().push(ctx.clone());
            Ok(())
        })),
        unsubscribe: Some(Box::new(|_, _, ctx| {
            assert!(!ctx.emit_notification(BATTERY, LEVEL, &[0]));
            Ok(())
        })),
        ..ble_options()
    };
    host.register_service("ble", create_ble_service(options));
    open(&mut host);
    let targets = [
        json!({"service":BATTERY,"characteristic":LEVEL}),
        json!({"service":6159,"characteristic":10777}),
        json!({"service":"battery_service","characteristic":"battery_level"}),
    ];
    for (index, target) in targets.iter().enumerate() {
        let activate = |host: &mut Runtime, suffix: &str| {
            let id = format!("subscribe-{index}-{suffix}");
            let result = one(host, action("subscribe", &id, target));
            assert!(result.get("error").is_none());
            contexts.lock().unwrap().last().unwrap().clone()
        };
        let first = activate(&mut host, "first");
        assert!(!first.emit_notification(BATTERY, LEVEL, &vec![0; MAX_DEVICE_BYTES + 1]));
        assert!(first.emit_notification(BATTERY, LEVEL, &[87]));
        assert!(!first.emit_notification(BATTERY, BATTERY, &[90]));
        let pushes = host.drain_deliveries();
        assert_eq!(pushes.len(), 1);
        assert_eq!(pushes[0].window_id, "one");
        assert_eq!(
            pushes[0].message,
            json!({"type":"ble.event","event":{"type":"notification","target":{"service":BATTERY,"characteristic":LEVEL},"sessionId":"ble-1","data":[87]}})
        );
        let current = activate(&mut host, "next");
        assert!(!first.emit_notification(BATTERY, LEVEL, &[86]));
        if index < targets.len() - 1 {
            one(
                &mut host,
                action("unsubscribe", &format!("off-{index}"), target),
            );
        } else {
            one(&mut host, reference()["ble"][11]["request"].clone());
        }
        assert!(!current.emit_notification(BATTERY, LEVEL, &[85]));
        assert!(host.drain_deliveries().is_empty());
    }
}

#[test]
fn failed_subscription_cannot_keep_a_notification_callback() {
    let mut host = runtime();
    let stale = Arc::new(Mutex::new(None));
    let callback = stale.clone();
    let options = BleServiceOptions {
        subscribe: Some(Box::new(move |_, _, ctx| {
            *callback.lock().unwrap() = Some(ctx.clone());
            assert!(ctx.emit_notification(BATTERY, LEVEL, &[58]));
            Err(DeviceError::OPERATION_NOT_SUPPORTED)
        })),
        ..ble_options()
    };
    host.register_service("ble", create_ble_service(options));
    open(&mut host);
    let result = one(&mut host, reference()["ble"][8]["request"].clone());
    assert_eq!(result["error"], "operation not supported");
    let callback = stale.lock().unwrap().take().unwrap();
    assert!(!callback.emit_notification(BATTERY, LEVEL, &[58]));
    assert!(host.drain_deliveries().is_empty());
}

#[test]
fn failed_open_retires_its_context_and_closed_session_ids_can_be_reassigned() {
    let mut host = runtime();
    let contexts = Arc::new(Mutex::new(Vec::new()));
    let captured = contexts.clone();
    let options = BleServiceOptions {
        open: Some(Box::new(move |_, ctx| {
            let mut list = captured.lock().unwrap();
            list.push(ctx.clone());
            match list.len() {
                1 => Err(DeviceError::DEVICE_UNAVAILABLE),
                2 => Ok(BleSession {
                    state: DeviceState::Closed,
                    ..ble_session()
                }),
                _ => Ok(ble_session()),
            }
        })),
        ..ble_options()
    };
    host.register_service("ble", create_ble_service(options));
    let attempt = |runtime: &mut Runtime, id: &str| {
        let mut request = reference()["ble"][1]["request"].clone();
        request["id"] = json!(id);
        one(runtime, request)
    };
    assert_eq!(attempt(&mut host, "failed")["error"], "device unavailable");
    assert_eq!(attempt(&mut host, "closed")["session"]["state"], "closed");
    assert_eq!(attempt(&mut host, "accepted")["session"]["state"], "open");
    assert_eq!(attempt(&mut host, "collision")["error"], "policy denied");
    let list = contexts.lock().unwrap();
    assert!(!list[0].active() && !list[1].active() && !list[3].active());
    assert!(list[2].emit_closed(Some("device disconnected")));
    host.drain_deliveries();
    drop(list);
    assert_eq!(attempt(&mut host, "reuse")["session"]["state"], "open");
}

#[test]
fn the_chooser_cannot_supply_a_cross_domain_key_or_run_without_approval() {
    for (mut host, allowed) in [(denied_scope("ble:chooser"), false), (runtime(), true)] {
        let options = BleServiceOptions {
            select: Some(Box::new(move |_, _, _| {
                assert!(allowed);
                Ok("serial:device:controller".into())
            })),
            open: Some(Box::new(|_, _| panic!("missing grant"))),
            ..ble_options()
        };
        host.register_service("ble", create_ble_service(options));
        let result = one(&mut host, reference()["ble"][1]["request"].clone());
        assert_eq!(result["error"], "policy denied");
    }
}
