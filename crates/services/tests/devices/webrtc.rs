//! WebRTC validates plans before network I/O and authenticates each incoming peer.

use super::*;
use kehto_runtime::{PermissionScope, ServiceHandler};

fn direct(id: &str) -> Value {
    let mut request = reference()["webrtc"][0]["request"].clone();
    request["id"] = json!(id);
    request
}

fn reliable() -> WebrtcDelivery {
    WebrtcDelivery {
        ordered: true,
        max_retransmits: None,
    }
}

fn action(kind: &str, id: &str) -> Value {
    json!({"type":format!("webrtc.{kind}"),"id":id,"sessionId":"sess-1"})
}

fn capture(host: &mut Runtime, request: Value) -> WebrtcServiceContext {
    let captured = Arc::new(Mutex::new(None));
    let context = captured.clone();
    host.register_service(
        "webrtc",
        create_webrtc_service(WebrtcServiceOptions {
            open: Some(Box::new(move |_, ctx, _| {
                assert_eq!(ctx.window_id, "one");
                assert!(ctx.bind_peer(&"7".repeat(64), reliable()).is_err());
                *context.lock().unwrap() = Some(ctx.clone());
                Ok(peer_session())
            })),
            ..peer_options()
        }),
    );
    let response = one(host, request);
    assert_eq!(response["session"]["id"], "sess-1");
    captured.lock().unwrap().take().unwrap()
}

#[test]
fn authenticated_keys_and_delivery_settings_own_both_json_and_binary_events() {
    let mut host = runtime();
    let mut request = direct("direct");
    // The host can fall back to reliable ordered transport.
    request["request"]["ordered"] = json!(false);
    request["request"]["maxRetransmits"] = json!(0);
    let ctx = capture(&mut host, request);
    let signer = "7".repeat(64);
    assert!(ctx.bind_peer(&"8".repeat(64), reliable()).is_err());
    let lossy = WebrtcDelivery {
        ordered: false,
        max_retransmits: Some(0),
    };
    assert!(ctx.bind_peer(&signer, lossy).is_err());
    let peer = ctx.bind_peer(&signer, reliable()).unwrap();
    assert!(peer.joined());
    let forged = json!({"from":"not the signer","type":"closed","sessionId":"spoof"});
    assert!(peer.message(forged.clone()));
    assert!(peer.bytes(&[0, 1, 2, 255]));
    assert!(peer.stats(10, Some(42.0), Some(0.01)));
    let events = host.drain_deliveries();
    assert_eq!(events.len(), 4);
    for delivery in &events {
        assert_eq!(delivery.window_id, "one");
        assert_eq!(delivery.message["type"], "webrtc.event");
        assert_eq!(delivery.message["event"]["sessionId"], "sess-1");
    }
    assert_eq!(events[0].message["event"]["pubkey"], signer);
    assert_eq!(events[0].message["event"]["state"], "joined");
    assert_eq!(events[1].message["event"]["from"], signer);
    assert_eq!(events[1].message["event"]["payload"], forged);
    assert_eq!(events[2].message["event"]["from"], signer);
    assert_eq!(events[2].message["event"]["bytes"], "AAEC/w==");
    assert_eq!(
        events[3].message["event"],
        json!({"type":"stats","sessionId":"sess-1","rttMs":42.0,"lossRatio":0.01})
    );
    assert!(ctx.emit_closed(Some("peer unavailable")));
    assert!(!ctx.active());
    assert!(!ctx.emit_closed(None));
    assert!(!peer.bytes(&[1]));
    assert!(!peer.message(json!("late")));
    assert!(ctx.bind_peer(&signer, reliable()).is_err());
    assert_eq!(
        host.drain_deliveries()[0].message["event"]["reason"],
        "peer unavailable"
    );
}

#[test]
fn room_stats_are_independent_across_peers_and_throttled_through_rejoins() {
    let mut host = runtime();
    let mut request = direct("room");
    let a = "a".repeat(64);
    let b = "b".repeat(64);
    request["request"]["scope"] = json!({"type":"room","room":"chess","peers":[a,b]});
    let ctx = capture(&mut host, request);
    assert!(ctx.bind_peer(&"c".repeat(64), reliable()).is_err());
    let first = ctx.bind_peer(&a, reliable()).unwrap();
    let second = ctx.bind_peer(&b, reliable()).unwrap();
    assert!(!first.stats(100, Some(-1.0), None));
    assert!(!first.stats(100, Some(f64::NAN), None));
    assert!(!first.stats(100, None, Some(1.1)));
    assert!(first.stats(100, Some(42.0), Some(0.01)));
    assert!(!first.stats(1099, None, None));
    assert!(second.stats(100, None, Some(0.0)));
    let samples = host.drain_deliveries();
    assert_eq!(samples[0].message["event"]["pubkey"], a);
    assert_eq!(samples[1].message["event"]["pubkey"], b);
    assert!(first.left());
    assert!(!first.left());
    let replacement = ctx.bind_peer(&a, reliable()).unwrap();
    assert!(!replacement.stats(1099, None, None));
    assert!(second.left());
    assert!(replacement.stats(1100, Some(1.0), None));
    let newest = ctx.bind_peer(&a, reliable()).unwrap();
    assert!(!replacement.bytes(&[]));
    assert!(!newest.stats(1101, None, None));
    let rejoined = ctx.bind_peer(&b, reliable()).unwrap();
    assert!(rejoined.left());
    assert!(!rejoined.joined());
    assert_eq!(host.drain_deliveries().len(), 4);
}

#[test]
fn an_open_room_still_requires_a_valid_authenticated_key() {
    let mut host = runtime();
    let mut request = direct("open-room");
    request["request"]["scope"] = json!({"type":"room","room":"chess"});
    let ctx = capture(&mut host, request);
    for key in ["a".repeat(63), "A".repeat(64), "z".repeat(64)] {
        assert!(matches!(
            ctx.bind_peer(&key, reliable()),
            Err(DeviceError::PEER_UNAVAILABLE)
        ));
    }
    assert!(ctx.bind_peer(&"a".repeat(64), reliable()).is_ok());
}

#[test]
fn the_approved_plan_pins_exact_resource_relay_origins_and_ice_endpoints() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let approvals = seen.clone();
    let mut host = runtime_with(PermissionAdapter {
        default_decision: Some(Box::new(move |_, missing| {
            approvals.lock().unwrap().extend(
                missing
                    .iter()
                    .filter(|r| r.operation == "webrtc.open")
                    .map(|r| r.scope.clone()),
            );
            PermissionRuleAction::Allow
        })),
        ..Default::default()
    });
    let options = WebrtcServiceOptions {
        plan_open: Some(Box::new(|_, window| {
            assert_eq!(window, "one");
            Ok(WebrtcOpenPlan {
                resource: "room:chess".into(),
                signaling_relay_urls: vec![
                    " wss://signal.example/one ".into(),
                    "wss://signal.example/one".into(),
                    "wss://signal.example/two".into(),
                ],
                ice_endpoints: vec!["turn:relay.example".into(), "turn:relay.example".into()],
            })
        })),
        open: Some(Box::new(|_, _, plan| {
            assert_eq!(
                plan.signaling_relay_urls,
                ["wss://signal.example/one", "wss://signal.example/two"]
            );
            assert_eq!(plan.ice_endpoints, ["turn:relay.example"]);
            Ok(peer_session())
        })),
        ..peer_options()
    };
    host.register_service("webrtc", create_webrtc_service(options));
    let mut request = direct("plan");
    request["request"]["scope"] = json!({"type":"room","room":"chess"});
    let result = one(&mut host, request);
    assert_eq!(result["session"]["scope"]["room"], "chess");
    assert!(!result.to_string().contains("relay.example"));
    let scopes = seen.lock().unwrap();
    assert!(scopes.contains(&PermissionScope::exact("room:chess")));
    assert!(scopes.contains(&PermissionScope::origin("wss://signal.example")));
    assert!(
        scopes
            .iter()
            .any(|scope| scope.value.starts_with("turn:relay.example"))
    );
}

#[test]
fn deny_incomplete_or_unapproved_plans_before_opening_a_channel() {
    let mut missing_key = peer_plan();
    missing_key.resource.clear();
    let mut invalid_ice = peer_plan();
    invalid_ice.ice_endpoints = vec!["https://bad.example".into()];
    let mut plans = vec![
        (missing_key, "signaling unavailable"),
        (invalid_ice, "Invalid ICE endpoint"),
    ];
    for relay in [
        "not a url",
        "https://bad.example",
        "wss://user:pass@example.com/",
        "ws://host/#frag",
    ] {
        let mut plan = peer_plan();
        plan.signaling_relay_urls = vec![relay.to_owned()];
        plans.push((plan, "signaling unavailable"));
    }
    plans.push((peer_plan(), "policy denied"));
    for (plan, error) in plans {
        let mut host = denied_scope("wss://signal.example");
        let options = WebrtcServiceOptions {
            plan_open: Some(Box::new(move |_, _| Ok(plan.clone()))),
            open: Some(Box::new(|_, _, _| panic!("network opened before approval"))),
            ..peer_options()
        };
        host.register_service("webrtc", create_webrtc_service(options));
        assert_eq!(one(&mut host, direct("bad-plan"))["error"], error);
    }
}

#[test]
fn unavailable_hooks_and_invalid_requests_do_not_activate_a_transport() {
    let mut service = create_webrtc_service(peer_options());
    assert_eq!(service.descriptor().version, "1.0.0");
    let mut replies = Vec::new();
    for request in [
        json!({"type":"webrtc.event"}),
        json!({"type":"webrtc.open.result"}),
        json!({"type":"webrtc.unknown"}),
        json!(false),
    ] {
        service.handle_message("one", &request, &mut |m| replies.push(m));
    }
    assert!(replies.is_empty());
    service.handle_message("one", &direct("no-runtime"), &mut |m| replies.push(m));
    assert_eq!(replies[0]["error"], "webrtc approval unavailable");
    let mut host = runtime();
    host.register_service("webrtc", service);
    for (index, scope) in [
        json!({"type":"direct","pubkey":""}),
        json!({"type":"room","room":"chess","peers":[""]}),
        json!({"type":"custom"}),
    ]
    .into_iter()
    .enumerate()
    {
        let mut request = direct(&format!("invalid-{index}"));
        request["request"]["scope"] = scope;
        assert_eq!(
            one(&mut host, request)["error"],
            "webrtc approval unavailable"
        );
    }
    one(&mut host, direct("good"));
    assert_eq!(
        one(&mut host, action("sendBytes", "binary"))["error"],
        "unsupported"
    );
    assert_eq!(
        one(&mut host, action("send", "json"))["error"],
        "webrtc.send unavailable"
    );
    let mut close = action("close", "close");
    close["reason"] = json!(false);
    assert_eq!(one(&mut host, close)["error"], "invalid request");
    host.register_service(
        "webrtc",
        create_webrtc_service(WebrtcServiceOptions {
            close: None,
            ..peer_options()
        }),
    );
    assert_eq!(
        one(&mut host, direct("without-close"))["error"],
        "webrtc.open unavailable"
    );
}

#[test]
fn failed_close_restores_delivery_only_if_the_transport_is_still_open() {
    let mut host = runtime();
    let captured = Arc::new(Mutex::new(None));
    let context = captured.clone();
    let service = create_webrtc_service(WebrtcServiceOptions {
        open: Some(Box::new(move |_, ctx, _| {
            *context.lock().unwrap() = Some(ctx.clone());
            Ok(WebrtcSession {
                max_payload_bytes: None,
                ..peer_session()
            })
        })),
        send: Some(Box::new(|_, _, _| Ok(()))),
        close: Some(Box::new(|_, reason, ctx| {
            assert!(!ctx.emit_state(WebrtcState::Connecting));
            if reason == Some("gone") {
                assert!(!ctx.emit_closed(None));
            }
            Err(DeviceError::PEER_UNAVAILABLE)
        })),
        ..peer_options()
    });
    host.register_service("webrtc", service);
    one(&mut host, direct("open"));
    let ctx = captured.lock().unwrap().take().unwrap();
    let peer = ctx.bind_peer(&"7".repeat(64), reliable()).unwrap();
    let mut send = action("send", "empty");
    assert_eq!(one(&mut host, send.clone())["error"], "invalid request");
    send["payload"] = Value::Null;
    send["id"] = json!("send");
    assert!(one(&mut host, send).get("error").is_none());
    assert_eq!(
        one(&mut host, action("close", "failed"))["error"],
        "peer unavailable"
    );
    assert!(peer.bytes(&[1]));
    assert_eq!(host.drain_deliveries().len(), 1);
    let mut closed = action("close", "closed");
    closed["reason"] = json!("gone");
    assert_eq!(one(&mut host, closed)["error"], "peer unavailable");
    assert!(!peer.bytes(&[2]));
    assert!(!ctx.active());
    assert!(host.drain_deliveries().is_empty());
}

#[test]
fn an_open_that_ends_early_or_reuses_a_live_id_never_replaces_the_original() {
    let mut host = runtime();
    let captured = Arc::new(Mutex::new(Vec::new()));
    let contexts = captured.clone();
    let cleanup = Arc::new(Mutex::new(Vec::new()));
    let reasons = cleanup.clone();
    let service = create_webrtc_service(WebrtcServiceOptions {
        open: Some(Box::new(move |_, ctx, _| {
            let mut list = contexts.lock().unwrap();
            list.push(ctx.clone());
            if list.len() == 1 {
                assert!(ctx.emit_closed(Some("peer unavailable")));
            }
            Ok(peer_session())
        })),
        close: Some(Box::new(move |_, reason, _| {
            reasons.lock().unwrap().push(reason.unwrap().to_owned());
            Ok(())
        })),
        ..peer_options()
    });
    host.register_service("webrtc", service);
    let replies = host.handle_message("one", &direct("early"));
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0].message["type"], "webrtc.open.result");
    assert_eq!(replies[1].message["event"]["type"], "closed");
    one(&mut host, direct("live"));
    assert_eq!(
        one(&mut host, direct("collision"))["error"],
        "policy denied"
    );
    let list = captured.lock().unwrap();
    assert!(!list[0].active());
    assert!(list[1].active());
    assert!(!list[2].active());
    host.unregister_service("webrtc");
    assert!(!list[1].active());
    assert_eq!(
        *cleanup.lock().unwrap(),
        ["policy denied", "window destroyed"]
    );
}

#[test]
fn a_block_revokes_only_the_current_peer_and_no_stale_context_can_push() {
    let mut host = runtime();
    let close_reason = Arc::new(Mutex::new(None));
    let cleanup = close_reason.clone();
    let captured = Arc::new(Mutex::new(None));
    let context = captured.clone();
    let service = create_webrtc_service(WebrtcServiceOptions {
        open: Some(Box::new(move |_, ctx, _| {
            *context.lock().unwrap() = Some(ctx.clone());
            Ok(peer_session())
        })),
        close: Some(Box::new(move |_, reason, ctx| {
            assert!(ctx.signal.aborted());
            *cleanup.lock().unwrap() = reason.map(str::to_owned);
            Ok(())
        })),
        ..peer_options()
    });
    host.register_service("webrtc", service);
    one(&mut host, direct("live"));
    let ctx = captured.lock().unwrap().take().unwrap();
    let peer = ctx.bind_peer(&"7".repeat(64), reliable()).unwrap();
    let identity = entry("one").identity();
    assert!(host.grant(&identity, "relay:read"));
    assert!(host.revoke(&identity, "relay:read"));
    assert!(peer.joined());
    host.block(&identity);
    assert_eq!(
        close_reason.lock().unwrap().as_deref(),
        Some("policy denied")
    );
    host.unblock(&identity);
    assert!(!peer.bytes(b"stale"));
    assert!(!ctx.active());
    assert!(host.drain_deliveries().is_empty());
}

#[test]
fn native_window_teardown_can_stop_all_signaling_as_one_operation() {
    let mut host = runtime();
    let history = Arc::new(Mutex::new(Vec::new()));
    let cleanup = history.clone();
    let destroy = history.clone();
    host.register_service(
        "webrtc",
        create_webrtc_service(WebrtcServiceOptions {
            close: None,
            revoke_window: Some(Box::new(move |window| {
                cleanup.lock().unwrap().push(format!("revoke:{window}"))
            })),
            destroy_window: Some(Box::new(move |window| {
                destroy.lock().unwrap().push(format!("destroy:{window}"))
            })),
            ..peer_options()
        }),
    );
    one(&mut host, direct("live"));
    assert_eq!(
        one(&mut host, action("close", "close"))["error"],
        "webrtc.close unavailable"
    );
    host.destroy_window("one");
    assert_eq!(*history.lock().unwrap(), ["revoke:one", "destroy:one"]);
}

#[test]
fn failed_transport_setup_drops_all_early_signaling_updates() {
    let mut host = runtime();
    let contexts = Arc::new(Mutex::new(None));
    let captured = contexts.clone();
    host.register_service(
        "webrtc",
        create_webrtc_service(WebrtcServiceOptions {
            open: Some(Box::new(move |_, ctx, _| {
                *captured.lock().unwrap() = Some(ctx.clone());
                assert!(ctx.emit_state(WebrtcState::Connecting));
                Err(DeviceError::PEER_UNAVAILABLE)
            })),
            ..peer_options()
        }),
    );
    assert_eq!(
        one(&mut host, direct("failed"))["error"],
        "peer unavailable"
    );
    let ctx = contexts.lock().unwrap().take().unwrap();
    assert!(ctx.signal.aborted());
    assert!(!ctx.emit_state(WebrtcState::Open));
    assert!(host.drain_deliveries().is_empty());
}
