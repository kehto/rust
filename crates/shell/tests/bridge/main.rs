//! NIP-5D creation identity and NAP-SHELL readiness across frame lifetimes.

mod flow;
mod support;

use kehto_runtime::{Runtime, SessionEntry};
use kehto_shell::{
    BrowserLaunchMode, MAX_DEFERRED_MESSAGES, NAPPLET_HELLO, NappletCompatOptions,
    NappletRevocationReason, OriginIdentity, ProjectionError, RuntimePlacement, ShellBridge,
    ShellBridgeOptions, ShellError, create_shell_bridge,
};
use serde_json::{Value, json};
use std::sync::mpsc::channel;
use support::artifact;

#[test]
fn hello_binds_verified_identity_before_first_request_and_ready_only_describes_it() {
    let web: Value = serde_json::from_str(include_str!("../fixtures/web-shell.json")).unwrap();
    assert_eq!(NAPPLET_HELLO, web["hello"]);
    assert_eq!(MAX_DEFERRED_MESSAGES, web["maxDeferred"]);
    let mut bridge = create_shell_bridge(Runtime::default());
    assert_eq!(bridge.runtime_placement(), RuntimePlacement::Main);
    let doc = artifact("theme");
    let mut prepared = bridge
        .prepare_instance("view", "workspace", &doc, ["theme", "shell"])
        .unwrap();
    let id = prepared.frame_id;
    assert_eq!(prepared.mode, BrowserLaunchMode::Isolated);
    assert!(prepared.srcdoc.contains("Content-Security-Policy"));
    assert!(prepared.srcdoc.ends_with("<body>Verified</body></html>\n"));
    assert_eq!(bridge.origin_registry().get_frame_id("view"), Some(id));
    assert_eq!(bridge.origin_registry().get_window_id(id), Some("view"));
    assert_eq!(bridge.origin_registry().get_all_window_ids(), ["view"]);
    assert_eq!(
        bridge.origin_registry().get_identity(id),
        Some(&OriginIdentity::from(&doc))
    );
    assert_eq!(
        bridge.origin_registry().get_environment(id),
        Some(&prepared.environment)
    );
    assert!(!bridge.is_bound(id));
    assert!(!bridge.runtime().session_registry().is_registered("view"));
    assert!(bridge.drain_deliveries().is_empty());
    assert!(bridge.accept_hello(id));
    let entry = bridge
        .runtime()
        .session_registry()
        .get_entry_by_window_id("view")
        .unwrap();
    assert_eq!(entry.instance_id, "workspace");
    assert_eq!(entry.d_tag, doc.d_tag());
    assert_eq!(entry.aggregate_hash, doc.artifact_hash());
    assert_eq!(
        entry.permission_principal,
        Some(OriginIdentity::from(&doc).principal())
    );
    assert_eq!(entry.applet_type, "nip5d");
    assert_eq!(entry.origin, "null");
    let result = bridge.handle_message(id, &json!({"type":"theme.get","id":"first"}));
    assert_eq!(result[0].frame_id, id);
    assert_eq!(result[0].message["type"], "theme.get.result");
    assert_eq!(result[0].message["id"], "first");
    prepared
        .environment
        .capabilities
        .domains
        .push("identity".into());
    let ready =
        json!({"type":"shell.ready", "windowId":"victim", "dTag":"other","domains":["identity"]});
    let init = bridge.handle_message(id, &ready);
    assert_eq!(
        init[0].message,
        json!({
            "type":"shell.init", "capabilities":{"domains":["shell","theme"]}, "services":[]
        })
    );
    assert!(bridge.handle_message(id, &ready).is_empty());
    assert!(!bridge.runtime().session_registry().is_registered("victim"));
    for forged in [
        json!(["EVENT", {}]),
        Value::Null,
        json!({"type":42}),
        ready,
        json!({"type":"shell.init"}),
        json!({"type":"theme.get.result"}),
        json!({"type":"theme.future"}),
        json!({"type":"identity.getPublicKey","id":"x"}),
    ] {
        assert!(bridge.handle_message(id, &forged).is_empty());
    }
    assert!(bridge.is_bound(id));
    assert!(bridge.destroy_window("view"));
    assert!(!bridge.destroy_window("view"));
    assert!(bridge.origin_registry().get_all_window_ids().is_empty());
    assert!(!bridge.close_frame(id));
    assert!(!bridge.runtime().session_registry().is_registered("view"));
}

#[test]
fn shell_is_optional_and_compatibility_is_selectable_per_host() {
    let mut bridge = ShellBridge::with_options(
        Runtime::default(),
        ShellBridgeOptions {
            compat: NappletCompatOptions {
                intent_over_inc: false,
            },
            ..Default::default()
        },
    );
    let prepared = bridge
        .prepare_napplet("a", &artifact("theme"), ["theme", "unknown"])
        .unwrap();
    assert!(prepared.srcdoc.contains(r#"{"intentOverInc":false}"#));
    assert_eq!(prepared.environment.capabilities.domains, ["theme"]);
    let id = prepared.frame_id;
    assert!(bridge.accept_hello(id));
    assert!(
        bridge
            .handle_message(id, &json!({"type":"shell.ready"}))
            .is_empty()
    );
    let reply = bridge.handle_message(id, &json!({"type":"theme.get","id":"a"}));
    assert_eq!(reply[0].message["type"], "theme.get.result");
}

#[test]
fn reject_ambiguous_slots_missing_services_and_prohibited_documents_before_binding() {
    let mut bridge = create_shell_bridge(Runtime::default());
    let source = artifact("empty");
    let none: [&str; 0] = [];
    assert_eq!(
        bridge.prepare_napplet("", &source, none).unwrap_err(),
        ShellError::MissingSlot
    );
    assert_eq!(
        bridge.prepare_instance("a", "", &source, none).unwrap_err(),
        ShellError::MissingSlot
    );
    assert_eq!(
        bridge
            .prepare_napplet("a", &artifact("two"), ["config", "theme"])
            .unwrap_err(),
        ShellError::MissingRequirements(vec!["config".into()])
    );
    assert_eq!(
        bridge
            .prepare_napplet("a", &artifact("nested"), ["theme"])
            .unwrap_err(),
        ShellError::Projection(ProjectionError::NestedContext)
    );
    let frame = bridge.prepare_napplet("a", &source, none).unwrap();
    assert!(frame.environment.capabilities.domains.is_empty());
    assert_eq!(
        bridge.prepare_napplet("a", &source, none).unwrap_err(),
        ShellError::SlotOccupied
    );
    assert_eq!(
        bridge
            .prepare_instance("b", "a", &source, none)
            .unwrap_err(),
        ShellError::SlotOccupied
    );
    assert!(bridge.accept_hello(frame.frame_id));
    let other = bridge
        .prepare_instance("b", "a", &artifact("theme"), ["theme"])
        .unwrap();
    assert!(bridge.accept_hello(other.frame_id));
    assert_eq!(
        bridge.origin_registry().frame_ids().collect::<Vec<_>>(),
        [frame.frame_id, other.frame_id]
    );
}

#[test]
fn invalid_handoffs_revoke_only_their_own_mount_and_release_the_slot() {
    let (send, events) = channel();
    let mut bridge = ShellBridge::with_options(
        Runtime::default(),
        ShellBridgeOptions {
            on_napplet_revoked: Some(Box::new(move |event| send.send(event).unwrap())),
            ..Default::default()
        },
    );
    let doc = artifact("theme");
    let message = json!({"type":"theme.get", "id":"a"});
    let prepare =
        |b: &mut ShellBridge| b.prepare_napplet("slot", &doc, ["theme"]).unwrap().frame_id;
    let mut other = create_shell_bridge(Runtime::default());
    let foreign = prepare(&mut other);
    let id = prepare(&mut bridge);
    assert!(!bridge.accept_hello(foreign));
    assert!(bridge.handle_message(foreign, &message).is_empty());
    assert!(bridge.handle_message(id, &message).is_empty());
    assert_eq!(
        events.try_recv().unwrap().reason,
        NappletRevocationReason::InvalidHello
    );
    assert!(!bridge.accept_hello(id));
    let next = prepare(&mut bridge);
    assert!(bridge.accept_hello(next));
    assert!(!bridge.accept_hello(next));
    let event = events.try_recv().unwrap();
    assert_eq!(event.reason, NappletRevocationReason::SecondHello);
    assert_eq!(event.frame_id, next);
    assert_eq!(event.window_id, "slot");
    let last = prepare(&mut bridge);
    assert!(bridge.accept_hello(last));
    assert!(bridge.handle_message(next, &message).is_empty());
    assert!(!bridge.close_frame(id));
    assert_eq!(bridge.handle_message(last, &message).len(), 1);
    bridge.destroy();
    bridge.destroy();
    assert!(bridge.runtime().is_destroyed());
    assert_eq!(
        events.try_recv().unwrap().reason,
        NappletRevocationReason::Host
    );
    assert!(events.try_recv().is_err());
    assert!(!bridge.accept_hello(last));
    assert!(bridge.handle_message(last, &message).is_empty());
    assert_eq!(
        bridge.prepare_napplet("slot", &doc, ["theme"]).unwrap_err(),
        ShellError::Unavailable
    );
    assert!(bridge.drain_deliveries().is_empty());
    assert!(bridge.publish_identity_changed("").is_empty());
    assert!(bridge.inject_event("topic", &Value::Null).is_empty());
}

#[test]
fn host_cannot_accidentally_inherit_or_remove_an_unrelated_live_registration() {
    let mut bridge = create_shell_bridge(Runtime::default());
    let doc = artifact("theme");
    let old = bridge
        .runtime_mut()
        .register_session(SessionEntry::new("slot", "other", "hash"));
    let first = bridge
        .prepare_napplet("slot", &doc, ["theme"])
        .unwrap()
        .frame_id;
    assert!(!bridge.accept_hello(first));
    assert!(bridge.runtime().is_current(&old));
    assert!(bridge.runtime_mut().destroy_bound_window(&old));
    let live = bridge
        .prepare_napplet("slot", &doc, ["theme"])
        .unwrap()
        .frame_id;
    assert!(bridge.accept_hello(live));
    let replacement = bridge
        .runtime_mut()
        .register_session(SessionEntry::new("slot", "other", "hash"));
    assert!(
        bridge
            .handle_message(live, &json!({"type":"theme.get","id":"id"}))
            .is_empty()
    );
    assert!(bridge.runtime().is_current(&replacement));
    assert!(bridge.origin_registry().get_frame_id("slot").is_none());
}

#[test]
fn blocking_at_prepare_handoff_or_after_hello_prevents_use() {
    let mut bridge = create_shell_bridge(Runtime::default());
    let doc = artifact("theme");
    let identity = OriginIdentity::from(&doc).identity();
    bridge.runtime_mut().block(&identity);
    assert_eq!(
        bridge.prepare_napplet("a", &doc, ["theme"]).unwrap_err(),
        ShellError::Blocked
    );
    bridge.runtime_mut().unblock(&identity);
    let id = bridge
        .prepare_napplet("a", &doc, ["theme"])
        .unwrap()
        .frame_id;
    bridge.runtime_mut().block(&identity);
    assert!(!bridge.accept_hello(id));
    bridge.runtime_mut().unblock(&identity);
    let id = bridge
        .prepare_napplet("a", &doc, ["theme"])
        .unwrap()
        .frame_id;
    assert!(bridge.accept_hello(id));
    bridge.runtime_mut().block(&identity);
    assert!(!bridge.is_bound(id));
    assert!(bridge.drain_deliveries().is_empty());
    assert!(!bridge.runtime().session_registry().is_registered("a"));
}

#[test]
fn disconnected_native_worker_retires_pending_and_committed_mounts() {
    let (send, events) = channel();
    let worker = kehto_shell::start_runtime_worker(Runtime::default(), Default::default()).unwrap();
    let mut bridge = ShellBridge::with_options(
        worker,
        ShellBridgeOptions {
            on_napplet_revoked: Some(Box::new(move |event| send.send(event).unwrap())),
            ..Default::default()
        },
    );
    let doc = artifact("theme");
    let bound = bridge
        .prepare_napplet("a", &doc, ["theme"])
        .unwrap()
        .frame_id;
    let pending = bridge
        .prepare_napplet("b", &doc, ["theme"])
        .unwrap()
        .frame_id;
    assert!(bridge.accept_hello(bound));
    assert_eq!(bridge.runtime_placement(), RuntimePlacement::Worker);
    bridge.runtime().terminate();
    assert!(bridge.drain_deliveries().is_empty());
    assert_eq!(bridge.origin_registry().frame_ids().count(), 0);
    for id in [bound, pending] {
        let retired = events.try_recv().unwrap();
        assert_eq!(retired.frame_id, id);
        assert_eq!(retired.reason, NappletRevocationReason::RuntimeWorkerFailed);
    }
}

mod admission;
mod dispatch;
mod gates;
mod launch;
mod proxy;

#[test]
fn worker_failure_during_dispatch_revokes_before_returning_control_to_host() {
    let mut connected = true;
    let runtime = Runtime::new(kehto_runtime::RuntimeAdapter {
        identity: Some(Box::new(move |_| {
            assert!(connected, "signer disconnected");
            connected = false;
            ("ab".repeat(32), json!({}))
        })),
        ..Default::default()
    });
    let worker = kehto_shell::start_runtime_worker(runtime, Default::default()).unwrap();
    let mut bridge = create_shell_bridge(worker);
    let id = bridge
        .prepare_napplet("a", &artifact("empty"), ["identity"])
        .unwrap()
        .frame_id;
    assert!(bridge.accept_hello(id));
    let first = bridge.handle_message(id, &json!({"type":"identity.getPublicKey","id":"first"}));
    assert_eq!(first[0].message["pubkey"], "ab".repeat(32));
    let replies =
        bridge.handle_message(id, &json!({"type":"identity.getPublicKey","id":"profile"}));
    assert!(replies.is_empty());
    assert!(bridge.origin_registry().get_frame_id("a").is_none());
    assert!(!bridge.runtime().is_available());
    assert!(
        bridge
            .handle_message(id, &json!({"type":"shell.ready"}))
            .is_empty()
    );
}

mod storage;

mod contention;

mod consent;
mod intent;
mod observer;
mod update;

#[test]
fn parent_replacement_consumes_old_handles_without_destroying_the_runtime() {
    let doc = artifact("theme");
    let mut bridge = create_shell_bridge(Runtime::default());
    let prepare = |host: &mut ShellBridge, slot: &str| {
        host.prepare_napplet(slot, &doc, ["theme"])
            .unwrap()
            .frame_id
    };
    let previous = prepare(&mut bridge, "left");
    assert!(!bridge.origin_registry().is_spent(previous));
    assert!(bridge.accept_hello(previous));
    assert!(bridge.origin_registry().is_spent(previous));
    let pending = prepare(&mut bridge, "right");
    assert_eq!(
        bridge.origin_registry().get_all_window_ids(),
        ["left", "right"]
    );
    assert!(!bridge.origin_registry().is_spent(pending));
    bridge.clear_frames();
    assert!(bridge.origin_registry().get_all_window_ids().is_empty());
    assert!(bridge.origin_registry().is_spent(previous));
    assert!(bridge.origin_registry().is_spent(pending));
    let replacement = prepare(&mut bridge, "left");
    assert_ne!(replacement, previous);
    assert!(!bridge.accept_hello(pending));
    assert!(!bridge.accept_hello(previous));
    assert!(bridge.accept_hello(replacement));
    assert!(bridge.is_bound(replacement));
}
