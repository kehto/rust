//! Standalone host doubles compared with the pinned web utilities.
use kehto_mocks::*;
use serde_json::{Value, json};

#[test]
fn web_worker_guard_accepts_only_json_data() {
    let web: Value = serde_json::from_str(include_str!("web/host.json")).unwrap();
    for pair in web["worker"].as_array().unwrap() {
        assert_eq!(
            is_mock_worker_data(pair["input"].as_str().unwrap()),
            pair["valid"]
        );
    }
    assert!(!is_mock_worker_data([0xff, 0x00]));
    assert!(!is_mock_worker_data("{unfinished"));
    assert!(!is_mock_worker_data("() => 1"));
}

#[test]
fn web_echo_sockets_enforce_exact_origins_and_keep_history_after_close() {
    let web: Value = serde_json::from_str(include_str!("web/host.json")).unwrap();
    let origins = web["origins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap());
    let mut network = create_mock_loopback_network(origins);
    assert_eq!(json!(network.origins()), web["origins"]);
    for item in web["connections"].as_array().unwrap() {
        let url = item["url"].as_str().unwrap();
        match network.open(url) {
            Ok(socket) => {
                assert!(socket.is_open());
                assert_eq!(socket.url(), url);
                for frame in item["frames"].as_array().unwrap() {
                    assert!(socket.send(frame.as_str().unwrap()));
                }
                let shared = network.sockets().last().unwrap();
                assert_eq!(
                    json!([socket.receive(), shared.receive()]),
                    item["received"]
                );
                shared.close();
                socket.close();
                assert_eq!(socket.is_open(), item["open"]);
                assert_eq!(socket.send("late"), item["after"]);
                assert_eq!(json!(shared.sent()), item["sent"]);
                assert_eq!(json!(socket.receive()), item["queued"]);
            }
            Err(error) => {
                assert_eq!(error.to_string(), item["error"]);
                if let LoopbackOpenError::BlockedByCsp(origin) = error {
                    assert_eq!(origin, item["origin"]);
                }
            }
        }
    }
    let urls: Vec<_> = network.sockets().iter().map(LoopbackSocket::url).collect();
    assert_eq!(json!(urls), web["sockets"]);
    assert!(find_mock_domain("connect").is_none());
}
