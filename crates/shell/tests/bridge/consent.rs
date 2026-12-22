//! Compatibility contract shared by both native placements.

use super::support::artifact;
use kehto_rate_limit::legacy::{Decision, NappletPolicy, create_firewall_state};
use kehto_runtime::{FW_RUNTIME_LEGACY_GATE, Runtime, RuntimeAdapter};
use kehto_shell::{
    ConsentHandler, ConsentRequest, ShellBridge, ShellRuntime, WorkerError, create_shell_bridge,
    start_runtime_worker,
};
use serde_json::json;
use std::sync::mpsc::{Receiver, channel};

fn legacy() -> (Runtime, ConsentHandler, Receiver<String>) {
    let (send, warnings) = channel();
    let mut firewall = create_firewall_state(None);
    firewall.set_policy("theme", NappletPolicy::Ask);
    let runtime = Runtime::new(RuntimeAdapter {
        legacy_firewall: Some(Box::new(firewall)),
        on_warning: Some(Box::new(move |warning| {
            send.send(warning.to_owned()).unwrap()
        })),
        ..Default::default()
    });
    let handler: ConsentHandler = Box::new(|event| {
        assert_eq!(event.window_id, "trusted");
        assert_eq!(event.verdict.decision, Decision::Prompt);
        assert_eq!(event.observation.napplet, "theme");
        assert_eq!(event.message["id"], "before");
        Some(true)
    });
    (runtime, handler, warnings)
}

fn verify(bridge: &mut ShellBridge<impl ShellRuntime>, warnings: Receiver<String>) {
    let doc = artifact("theme");
    let id = bridge
        .prepare_napplet("trusted", &doc, ["theme", "storage"])
        .unwrap()
        .frame_id;
    assert!(bridge.accept_hello(id));
    assert!(warnings.try_recv().is_err());
    let get = |id| json!({"type":"storage.get","id":id,"key":"private","windowId":"forged"});
    let first = bridge.handle_message(id, &get("before"));
    assert!(
        first[0].message["error"]
            .as_str()
            .unwrap()
            .contains("ask policy")
    );
    let second = bridge.handle_message(id, &get("after"));
    assert!(second[0].message.get("value").is_some());
    let warning = warnings.try_recv().unwrap();
    assert!(warning.contains(FW_RUNTIME_LEGACY_GATE));
    assert!(warning.contains("RuntimeAdapter.permissions"));
    assert!(!warning.contains("private"));
    assert!(warnings.try_recv().is_err());
}

#[test]
fn legacy_consent_changes_only_future_policy_in_both_placements() {
    let (runtime, handler, warnings) = legacy();
    let mut bridge = create_shell_bridge(runtime);
    bridge.register_consent_handler(handler);
    verify(&mut bridge, warnings);

    let (runtime, handler, warnings) = legacy();
    let worker = start_runtime_worker(runtime, Default::default()).unwrap();
    let mut bridge = create_shell_bridge(worker);
    bridge.register_consent_handler(handler).unwrap();
    verify(&mut bridge, warnings);
    bridge.runtime().terminate();
    assert_eq!(
        bridge.register_consent_handler(Box::new(|_| None)),
        Err(WorkerError::Unavailable)
    );
}

fn dialog_queue() -> (ConsentHandler, Receiver<ConsentRequest>) {
    let (send, dialogs) = channel();
    let handler: ConsentHandler = Box::new(move |event| {
        send.send(event.consent_request().unwrap()).unwrap();
        None
    });
    (handler, dialogs)
}

fn verify_dialog(
    host: &mut ShellBridge<impl ShellRuntime>,
    dialogs: Receiver<ConsentRequest>,
    warnings: Receiver<String>,
) {
    let doc = artifact("theme");
    let request = json!({"type":"storage.get","id":"lookup","key":"private","windowId":"forged"});
    let old = host
        .prepare_napplet("view", &doc, ["theme", "storage"])
        .unwrap()
        .frame_id;
    assert!(host.accept_hello(old));
    let rejected = host.handle_message(old, &request);
    assert!(rejected[0].message["error"].is_string());
    let stale = dialogs.try_recv().unwrap();
    assert_eq!(stale.window_id, "view");
    assert_eq!(stale.napplet, doc.d_tag());
    assert!(stale.pubkey.is_empty());
    assert!(host.close_frame(old));
    let next = host
        .prepare_napplet("view", &doc, ["theme", "storage"])
        .unwrap()
        .frame_id;
    assert!(host.accept_hello(next));
    assert!(!stale.resolve(true));
    let denied = host.handle_message(next, &request);
    assert!(denied[0].message["error"].is_string());
    let current = dialogs.try_recv().unwrap();
    let answer = current.clone();
    assert!(
        std::thread::spawn(move || answer.resolve(true))
            .join()
            .unwrap()
    );
    assert!(!current.resolve(false));
    assert!(host.drain_deliveries().is_empty());
    let later = host.handle_message(
        next,
        &json!({"type":"storage.get","id":"again","key":"private"}),
    );
    assert_eq!(
        later[0].message,
        json!({"type":"storage.get.result","id":"again","value":null})
    );
    assert!(dialogs.try_recv().is_err());
    assert!(
        warnings
            .try_recv()
            .unwrap()
            .contains(FW_RUNTIME_LEGACY_GATE)
    );
    assert!(warnings.try_recv().is_err());
}

#[test]
fn deferred_consent_expires_with_the_original_frame_in_both_placements() {
    let (runtime, _, warnings) = legacy();
    let (handler, dialogs) = dialog_queue();
    let mut host = create_shell_bridge(runtime);
    host.register_consent_handler(handler);
    verify_dialog(&mut host, dialogs, warnings);

    let (runtime, _, warnings) = legacy();
    let (handler, dialogs) = dialog_queue();
    let worker = start_runtime_worker(runtime, Default::default()).unwrap();
    let mut host = create_shell_bridge(worker);
    host.register_consent_handler(handler).unwrap();
    verify_dialog(&mut host, dialogs, warnings);
}
