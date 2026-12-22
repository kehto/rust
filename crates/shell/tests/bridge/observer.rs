//! Compare both runtime placements with the bound ports of the web worker.

use super::support::artifact;
use kehto_shell::{Runtime, ShellBridge, ShellBridgeOptions, ShellRuntime, start_runtime_worker};
use serde_json::{Value, json};
use std::sync::mpsc::channel;

#[test]
fn outbound_observation_matches_the_web_worker_in_both_placements() {
    check_handoffs(Runtime::default());
    check_handoffs(start_runtime_worker(Runtime::default(), Default::default()).unwrap());
}

fn check_handoffs(runtime: impl ShellRuntime) {
    let web: Vec<Value> =
        serde_json::from_str(include_str!("../fixtures/web-observer.json")).unwrap();
    let (send, seen) = channel();
    let mut bridge = ShellBridge::with_options(
        runtime,
        ShellBridgeOptions {
            on_send_to_napplet: Some(Box::new(move |window, message| {
                send.send(json!({"windowId":window, "message":message}))
                    .unwrap();
                if message["type"] == "shell.init" {
                    panic!("diagnostic failure");
                }
            })),
            ..Default::default()
        },
    );
    let doc = artifact("theme");
    let id = bridge
        .prepare_napplet("view", &doc, ["shell", "theme"])
        .unwrap()
        .frame_id;
    assert!(bridge.accept_hello(id));
    assert!(seen.try_recv().is_err());
    let ready = json!({"type":"shell.ready","windowId":"forged"});
    let mut handoffs = bridge.handle_message(id, &ready);
    assert!(bridge.handle_message(id, &ready).is_empty());
    handoffs.extend(bridge.handle_message(
        id,
        &json!({
            "type":"theme.get", "id":"style", "windowId":"forged",
        }),
    ));
    handoffs.extend(bridge.publish_theme(&json!({
        "colors": { "background":"#222", "text":"#fff", "primary":"#aaa" }
    })));
    assert_eq!(handoffs.len(), 3);
    for delivery in &handoffs {
        assert_eq!(delivery.frame_id, id);
        assert!(bridge.can_deliver(delivery));
        assert!(bridge.can_deliver(delivery));
    }
    assert_eq!(
        handoffs.iter().map(|d| &d.message).collect::<Vec<_>>(),
        web.iter()
            .map(|event| &event["message"])
            .collect::<Vec<_>>()
    );
    assert_eq!(seen.try_iter().collect::<Vec<_>>(), web);
    assert!(bridge.close_frame(id));
    assert!(!bridge.can_deliver(&handoffs[0]));
    let replacement = bridge
        .prepare_napplet("view", &doc, ["theme"])
        .unwrap()
        .frame_id;
    assert!(bridge.accept_hello(replacement));
    assert!(bridge.handle_message(replacement, &ready).is_empty());
    assert!(bridge.handle_message(id, &ready).is_empty());
    assert!(seen.try_recv().is_err());
}
