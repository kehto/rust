//! Runtime deliveries, optional NAP-SHELL, deferred requests and host push policy.

use super::support;

use kehto_runtime::{Runtime, SessionEntry};
use kehto_shell::{
    DeferredRelease, FrameId, MAX_DEFERRED_MESSAGES, NappletMessageDecision as Decision,
    NappletRevocationReason, OriginIdentity, ShellBridge, ShellBridgeOptions, create_shell_bridge,
};
use serde_json::{Value, json};
use std::sync::mpsc::channel;
use support::artifact;

fn bind(bridge: &mut ShellBridge, window: &str, domains: &[&str]) -> FrameId {
    let frame = bridge
        .prepare_napplet(window, &artifact("empty"), domains)
        .unwrap()
        .frame_id;
    assert!(bridge.accept_hello(frame));
    frame
}

#[test]
fn filters_preserve_order_skip_readiness_and_evaluate_acl_at_release() {
    let (send, seen) = channel();
    let mut bridge = ShellBridge::with_options(
        Runtime::default(),
        ShellBridgeOptions {
            on_napplet_message: Some(Box::new(move |window, message| {
                send.send((window.to_owned(), message["type"].clone()))
                    .unwrap();
            })),
            filter_napplet_message: Some(Box::new(|_, message| match message["id"].as_str() {
                Some("later") => Decision::Defer,
                Some("drop") | None => Decision::Drop,
                _ => Decision::Dispatch,
            })),
            ..Default::default()
        },
    );
    let id = bind(&mut bridge, "held", &["shell", "storage", "theme"]);
    for msg in [
        json!({"type":"storage.set","id":"later","key":"demo","value":"pending"}),
        json!({"type":"theme.get","id":"drop"}),
        json!({"type":"storage.get","id":"after","key":"demo"}),
    ] {
        assert!(bridge.handle_message(id, &msg).is_empty());
    }
    let ready = bridge.handle_message(id, &json!({"type":"shell.ready"}));
    assert_eq!(ready[0].message["type"], "shell.init");
    let other = bind(&mut bridge, "elsewhere", &["theme"]);
    assert_eq!(
        bridge.handle_message(other, &json!({"type":"theme.get","id":"else"}))[0].frame_id,
        other
    );
    let identity = OriginIdentity::from(&artifact("empty")).identity();
    assert!(bridge.runtime_mut().revoke(&identity, "state:write"));
    let released = bridge.release_deferred(id);
    assert_eq!(released.released, 2);
    assert_eq!(released.deliveries.len(), 2);
    let denied = &released.deliveries[0].message;
    assert_eq!(denied["id"], "later");
    assert!(denied["error"].is_string());
    assert_eq!(
        released.deliveries[1].message,
        json!({"type":"storage.get.result","id":"after","value":null})
    );
    assert_eq!(bridge.release_deferred(id), DeferredRelease::default());
    let observed: Vec<_> = seen.try_iter().collect();
    assert_eq!(observed.len(), 5);
    assert_eq!(observed[3], ("held".to_owned(), json!("shell.ready")));
    assert_eq!(observed[4], ("elsewhere".to_owned(), json!("theme.get")));
}

#[test]
fn an_overflow_revokes_only_the_pending_port_and_erases_its_queue() {
    let (send, events) = channel();
    let mut bridge = ShellBridge::with_options(
        Runtime::default(),
        ShellBridgeOptions {
            filter_napplet_message: Some(Box::new(|_, _| Decision::Defer)),
            on_napplet_revoked: Some(Box::new(move |event| {
                let _ = send.send(event);
            })),
            ..Default::default()
        },
    );
    let id = bind(&mut bridge, "slot", &["theme"]);
    let other = bind(&mut bridge, "other", &["theme"]);
    let req = json!({"type":"theme.get","id":"one"});
    for _ in 0..MAX_DEFERRED_MESSAGES {
        assert!(bridge.handle_message(id, &req).is_empty());
    }
    assert!(bridge.is_bound(id));
    assert!(bridge.handle_message(id, &req).is_empty());
    assert_eq!(
        events.try_recv().unwrap().reason,
        NappletRevocationReason::DeferredOverflow
    );
    let new_id = bind(&mut bridge, "slot", &["theme"]);
    assert_eq!(bridge.release_deferred(id), DeferredRelease::default());
    assert_eq!(bridge.release_deferred(new_id), DeferredRelease::default());
    assert!(bridge.is_bound(other));
}

#[test]
fn diagnostic_hook_panics_are_isolated_and_filter_errors_drop_the_request() {
    let mut bridge = ShellBridge::with_options(
        Runtime::default(),
        ShellBridgeOptions {
            on_napplet_message: Some(Box::new(|_, _| panic!("diagnostic failure"))),
            filter_napplet_message: Some(Box::new(|_, _| panic!("policy failure"))),
            on_napplet_revoked: Some(Box::new(|_| panic!("host already closed"))),
            ..Default::default()
        },
    );
    let id = bind(&mut bridge, "frame", &["theme", "shell"]);
    assert!(
        bridge
            .handle_message(id, &json!({"type":"theme.get","id":"t"}))
            .is_empty()
    );
    assert_eq!(
        bridge.handle_message(id, &json!({"type":"shell.ready"}))[0].message["type"],
        "shell.init"
    );
    assert!(bridge.close_frame(id));
    assert!(!bridge.runtime().session_registry().is_registered("frame"));
}

#[test]
fn pushes_check_independent_recipient_acl_and_never_require_a_first_message() {
    let mut bridge = create_shell_bridge(Runtime::default());
    let a = bind(&mut bridge, "a", &["identity", "theme"]);
    let b = bind(&mut bridge, "b", &["theme"]);
    let waiting = bridge
        .prepare_napplet("pending", &artifact("empty"), ["identity", "theme"])
        .unwrap();
    let identity = OriginIdentity::from(&artifact("empty")).identity();
    let key = artifact("empty").pubkey().to_owned();
    assert!(bridge.publish_identity_changed("name").is_empty());
    assert!(bridge.publish_identity_changed(&"z".repeat(64)).is_empty());
    let sign_in = bridge.publish_identity_changed(&key);
    assert_eq!(sign_in.len(), 1);
    assert_eq!(sign_in[0].frame_id, a);
    assert_eq!(
        sign_in[0].message,
        json!({"type":"identity.changed","pubkey":key})
    );
    assert_eq!(bridge.publish_identity_changed("")[0].message["pubkey"], "");
    bridge.runtime_mut().revoke(&identity, "identity:read");
    assert!(bridge.publish_identity_changed(&key).is_empty());
    assert!(
        bridge
            .publish_theme(&json!({"colors":{"text":"#ffaabb"}}))
            .is_empty()
    );
    let theme = json!({"colors":{"background":"#1a1a2e","text":"#e0e0e0","primary":"#6c3ce0"}});
    let changed = bridge.publish_theme(&theme);
    assert_eq!(
        changed.iter().map(|d| d.frame_id).collect::<Vec<_>>(),
        [a, b]
    );
    assert_eq!(
        changed[1].message,
        json!({"type":"theme.changed","theme":theme})
    );
    bridge.runtime_mut().revoke(&identity, "theme:read");
    assert!(bridge.publish_theme(&theme).is_empty());
    assert!(bridge.accept_hello(waiting.frame_id));
}

#[test]
fn inc_routes_to_the_exact_peer_and_delivers_one_terminal_on_close() {
    let mut bridge = create_shell_bridge(Runtime::default());
    let a = bind(&mut bridge, "a", &["inc"]);
    let b = bind(&mut bridge, "b", &["inc"]);
    let peer = bridge.runtime_mut().get_inc_endpoint_id("b").unwrap();
    let open = json!({"type":"inc.channel.open","id":"request","target":peer});
    let events = bridge.handle_message(a, &open);
    assert_eq!(events.len(), 2);
    let opened = events.iter().find(|event| event.frame_id == b).unwrap();
    assert_eq!(opened.message["type"], "inc.channel.opened");
    let channel_id = &opened.message["channelId"];
    assert_eq!(
        events
            .iter()
            .find(|event| event.frame_id == a)
            .unwrap()
            .message,
        json!({"type":"inc.channel.open.result","channelId":channel_id,"id":"request","peer":peer})
    );
    assert!(bridge.close_frame(a));
    let _next = bind(&mut bridge, "a", &["inc"]);
    assert!(bridge.sync_host_state());
    let final_events = bridge.drain_deliveries();
    assert_eq!(final_events.len(), 1);
    assert_eq!(final_events[0].frame_id, b);
    assert_eq!(
        final_events[0].message,
        json!({"type":"inc.channel.closed","channelId":channel_id,"reason":"peer destroyed"})
    );
    assert!(bridge.drain_deliveries().is_empty());
}

#[test]
fn a_foreign_runtime_session_cannot_receive_through_a_pending_mount() {
    let mut bridge = create_shell_bridge(Runtime::default());
    let source = bind(&mut bridge, "source", &["inc"]);
    let token = bridge
        .runtime_mut()
        .register_session(SessionEntry::new("other", "foreign", "test").with_domains(["inc"]));
    let target = bridge.runtime_mut().get_inc_endpoint_id("other").unwrap();
    let pending = bridge
        .prepare_napplet("other", &artifact("empty"), ["inc"])
        .unwrap();
    let open = json!({"type":"inc.channel.open","id":"request","target":target});
    let events = bridge.handle_message(source, &open);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].frame_id, source);
    assert_eq!(events[0].message["peer"], target);
    assert!(!bridge.accept_hello(pending.frame_id));
    assert!(bridge.runtime().is_current(&token));
}

#[test]
fn inject_event_targets_only_matching_local_relay_subscriptions() {
    let mut bridge = create_shell_bridge(Runtime::default());
    let id = bind(&mut bridge, "relay", &["relay"]);
    assert!(bridge.inject_event("theme", &Value::Null).is_empty());
    let request = json!({"type":"relay.subscribe","id":"a1","subId":"local","filters":[{"kinds":[29000],"#t":["theme"]}]});
    bridge.handle_message(id, &request);
    assert!(bridge.inject_event("other", &Value::Null).is_empty());
    let events = bridge.inject_event("theme", &json!({"dark":true}));
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].frame_id, id);
    assert_eq!(events[0].message["type"], "relay.event");
    assert_eq!(events[0].message["subId"], "local");
    assert_eq!(
        events[0].message["result"]["event"]["content"],
        r#"{"dark":true}"#
    );
    bridge.close_frame(id);
    assert!(bridge.inject_event("theme", &Value::Null).is_empty());
}

#[test]
fn refused_established_inc_traffic_closes_surviving_peers_instead_of_disappearing() {
    for kind in [
        "inc.channel.emit",
        "inc.channel.broadcast",
        "inc.channel.close",
    ] {
        let (send, events) = channel();
        let mut bridge = ShellBridge::with_options(
            Runtime::default(),
            ShellBridgeOptions {
                filter_napplet_message: Some(Box::new(move |_, msg| {
                    if msg["type"] == kind {
                        Decision::Drop
                    } else {
                        Decision::Dispatch
                    }
                })),
                on_napplet_revoked: Some(Box::new(move |event| {
                    let _ = send.send(event);
                })),
                ..Default::default()
            },
        );
        let sender = bind(&mut bridge, "sender", &["inc"]);
        let receiver = bind(&mut bridge, "receiver", &["inc"]);
        let target = bridge
            .runtime_mut()
            .get_inc_endpoint_id("receiver")
            .unwrap();
        let result = bridge.handle_message(
            sender,
            &json!({"type":"inc.channel.open","id":"c","target":target}),
        );
        let channel = &result[0].message["channelId"];
        let message = match kind {
            "inc.channel.emit" => json!({"type":kind,"channelId":channel,"payload":"data"}),
            "inc.channel.broadcast" => json!({"type":kind,"payload":"data"}),
            _ => json!({"type":kind,"channelId":channel}),
        };
        let final_events = bridge.handle_message(sender, &message);
        assert_eq!(final_events.len(), 1);
        assert_eq!(final_events[0].frame_id, receiver);
        assert_eq!(
            final_events[0].message,
            json!({"type":"inc.channel.closed","channelId":channel,"reason":"peer destroyed"})
        );
        assert_eq!(
            events.try_recv().unwrap().reason,
            NappletRevocationReason::ChannelRejected
        );
        assert!(!bridge.is_live(sender));
        assert!(bridge.is_live(receiver));
        assert!(bridge.drain_deliveries().is_empty());
    }
}

#[test]
fn withdrawing_a_live_service_retires_the_frame_before_dispatching_an_unroutable_request() {
    use kehto_services::{LinkServiceOptions, create_link_service};
    let mut runtime = Runtime::default();
    runtime.register_service("link", create_link_service(LinkServiceOptions::default()));
    let mut bridge = create_shell_bridge(runtime);
    let id = bind(&mut bridge, "links", &["link"]);
    let other = bind(&mut bridge, "other", &["theme"]);
    bridge.runtime_mut().unregister_service("link");
    assert!(!bridge.is_live(id));
    assert!(bridge.drain_deliveries().is_empty());
    assert!(bridge.origin_registry().get_frame_id("links").is_none());
    assert!(
        bridge
            .handle_message(
                id,
                &json!({"type":"link.open","id":"l1","url":"https://example.com"})
            )
            .is_empty()
    );
    assert!(bridge.is_live(other));
}
