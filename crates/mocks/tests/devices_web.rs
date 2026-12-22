//! Replay complete delivery sequences from the built, pinned @kehto/mocks package.
//! Regenerate with `node crates/mocks/scripts/devices.mjs /path/to/kehto/web`.

use kehto_mocks::{MockOptions, MockService, create_mock_nap_environment};
use kehto_runtime::ServiceHandler;
use serde_json::{Value, json};

fn device_control(service: &mut MockService, domain: &str, method: &str, args: &Value) -> Value {
    let string = |i: usize| args[i].as_str().unwrap();
    let index = |i: usize| args[i].as_u64().unwrap() as usize;
    let bytes = |i: usize| serde_json::from_value::<Vec<u8>>(args[i].clone()).unwrap();
    match method {
        "onWindowDestroyed" => service.on_window_destroyed(string(0)),
        "onCapabilityRevoked" => service.on_capability_revoked(string(0), args[1].as_str()),
        "receive" => return json!(service.serial_receive(string(0), &bytes(1))),
        "notify" => return json!(service.ble_notify(string(0), args[1].clone(), &bytes(2))),
        "disconnect" if domain == "ble" => {
            return json!(service.ble_disconnect(string(0), args[1].as_str()));
        }
        "disconnect" if domain == "serial" => {
            return json!(service.serial_disconnect(string(0), args[1].as_str()));
        }
        "pixelAt" => return json!(service.display_pixel_at(string(0), index(1), index(2))),
        "press" => service.gamepad_press(string(0), index(1), index(2), args[3].as_f64()),
        "release" => service.gamepad_release(string(0), index(1), index(2)),
        "setAxes" => service.gamepad_set_axes(
            string(0),
            index(1),
            &serde_json::from_value::<Vec<f64>>(args[2].clone()).unwrap(),
        ),
        "setFocus" => service.gamepad_set_focus(args[0].as_str()),
        "disconnect" => service.gamepad_disconnect(index(0)),
        "connect" => service.gamepad_connect(args[0].clone()),
        "peerAnswer" => return json!(service.webrtc_peer_answer(string(0))),
        "peerMessage" => {
            return json!(service.webrtc_peer_message(
                string(0),
                args[1].clone(),
                args[2].as_str()
            ));
        }
        "peerBytes" => {
            return json!(service.webrtc_peer_bytes(string(0), string(1), args[2].as_str()));
        }
        "peerLeave" => return json!(service.webrtc_peer_leave(string(0), args[1].as_str())),
        _ => panic!("unsupported web action {method}"),
    }
    Value::Null
}

#[test]
fn replay_web_device_requests_controls_and_scheduled_delivery() {
    let scenarios: Vec<Value> = serde_json::from_str(include_str!("web/devices.json")).unwrap();
    for case in scenarios {
        let domain = case["domain"].as_str().unwrap();
        let options = MockOptions::default()
            .with_domains([domain])
            .with_override(domain, case["options"].clone());
        let mut service = create_mock_nap_environment(options)
            .services
            .remove(domain)
            .unwrap();
        for (i, step) in case["steps"].as_array().unwrap().iter().enumerate() {
            let start = service.mock.sent().len();
            if let Some(window) = step["win"].as_str() {
                service.dispatch(window, &step["message"]);
            } else if let Some(ms) = step["ms"].as_u64() {
                service.mock.advance_by(ms);
            } else {
                let result = device_control(
                    &mut service,
                    domain,
                    step["method"].as_str().unwrap(),
                    &step["args"],
                );
                assert_eq!(result, step["result"], "{domain} control {i}");
            }
            assert_eq!(
                json!(&service.mock.sent()[start..]),
                step["sent"],
                "{domain} step {i} {}",
                step["message"]
            );
        }
        let mut state = service.mock.state();
        if let Some(subscribers) = state.get_mut("subscribers").and_then(Value::as_object_mut) {
            for signature in subscribers.values_mut() {
                *signature = serde_json::from_str(signature.as_str().unwrap()).unwrap();
            }
        }
        assert_eq!(state, case["state"], "{domain} final state");
    }
}
