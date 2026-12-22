//! A host may receive native data immediately before processing a close.
//! No old-session data may follow a close result into the same document.

use super::*;

#[test]
fn closing_the_serial_port_withdraws_data_the_host_has_not_delivered() {
    let calls = &reference()["serial"];
    let mut host = runtime();
    let captured = Arc::new(Mutex::new(None));
    let live = captured.clone();
    host.register_service(
        "serial",
        create_serial_service(SerialServiceOptions {
            open: Some(Box::new(move |_, ctx| {
                *live.lock().unwrap() = Some(ctx.clone());
                Ok(serial_session())
            })),
            ..serial_options()
        }),
    );
    one(&mut host, calls[1]["request"].clone());
    let context = captured.lock().unwrap().take().unwrap();
    assert!(context.emit_data(&[1, 2, 3]));
    let reply = one(&mut host, calls[5]["request"].clone());
    assert_eq!(reply["type"], "serial.close.result");
    assert!(host.drain_deliveries().is_empty());
}

#[test]
fn unsubscribing_withdraws_only_the_pending_characteristic() {
    let calls = &reference()["ble"];
    let mut host = runtime();
    let captured = Arc::new(Mutex::new(None));
    let live = captured.clone();
    host.register_service(
        "ble",
        create_ble_service(BleServiceOptions {
            subscribe: Some(Box::new(move |_, _, ctx| {
                *live.lock().unwrap() = Some(ctx.clone());
                Ok(())
            })),
            unsubscribe: Some(Box::new(|_, _, _| Ok(()))),
            ..ble_options()
        }),
    );
    one(&mut host, calls[1]["request"].clone());
    one(&mut host, calls[8]["request"].clone());
    let context = captured.lock().unwrap().take().unwrap();
    assert!(context.emit_notification(BATTERY, LEVEL, &[87]));
    let reply = one(&mut host, calls[9]["request"].clone());
    assert_eq!(reply["type"], "ble.unsubscribe.result");
    assert!(context.signal.aborted());
    assert!(!context.emit_closed(Some("unsubscribed")));
    assert!(!context.emit_state(DeviceState::Closed));
    assert!(
        one(&mut host, calls[11]["request"].clone())
            .get("error")
            .is_none()
    );
}

#[test]
fn a_new_peer_reusing_the_same_id_cannot_receive_an_old_peers_messages() {
    let calls = &reference()["webrtc"];
    let mut host = runtime();
    let captured = Arc::new(Mutex::new(None));
    let live = captured.clone();
    host.register_service(
        "webrtc",
        create_webrtc_service(WebrtcServiceOptions {
            open: Some(Box::new(move |_, ctx, _| {
                *live.lock().unwrap() = Some(ctx.clone());
                Ok(peer_session())
            })),
            ..peer_options()
        }),
    );
    let mut request = calls[0]["request"].clone();
    one(&mut host, request.clone());
    let first = captured.lock().unwrap().take().unwrap();
    let signer = "7".repeat(64);
    let delivery = WebrtcDelivery::from(&peer_session());
    let peer = first.bind_peer(&signer, delivery).unwrap();
    assert!(peer.bytes(&[1]));
    assert!(first.emit_closed(None));
    request["id"] = json!("second");
    assert_eq!(one(&mut host, request)["session"]["id"], "sess-1");
    assert!(first.signal.aborted());
    let second = captured.lock().unwrap().take().unwrap();
    let peer = second.bind_peer(&signer, delivery).unwrap();
    assert!(peer.message(json!("queued")));
    let response = one(&mut host, calls[7]["request"].clone());
    assert_eq!(response["type"], "webrtc.close.result");
    assert!(host.drain_deliveries().is_empty());
}
