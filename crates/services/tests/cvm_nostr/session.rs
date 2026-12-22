use super::*;

#[test]
fn discovery_validates_signatures_kinds_prices_and_recency() {
    let relay = Relay::new();
    let mut service = relay.service(true);
    let server = relay.server.public_key().to_hex();
    let announcement =
        |kind: u16, body: Value| EventBuilder::new(Kind::from(kind), body.to_string());
    let about = |time, name: &str| {
        announcement(11316, json!({"capabilities":{"logging":{}}}))
            .custom_created_at(Timestamp::from_secs(time))
            .tag(Tag::custom("name", [name]))
            .tag(Tag::custom("about", ["Forecast"]))
            .finalize(&relay.server)
            .unwrap()
    };
    let latest = about(82, "Weather");
    let mut forged = about(85, "Forged");
    forged.content.push(' ');
    relay.log().announcements = vec![
        latest.clone(),
        about(81, "Old"),
        forged,
        announcement(11317, json!({"tools":[{"name":"forecast"}]}))
            .tag(Tag::custom("cap", ["invalid"]))
            .tag(Tag::custom("cap", ["tool:forecast", "8", ""]))
            .tag(Tag::custom("cap", ["tool:forecast", "0", "sat"]))
            .finalize(&relay.server)
            .unwrap(),
        announcement(11318, json!({"resources":[{"uri":"file://map"}]}))
            .tag(Tag::custom("cap", ["resource:file://map", "0", "sat"]))
            .finalize(&relay.server)
            .unwrap(),
        announcement(
            11319,
            json!({"resourceTemplates":[{"uriTemplate":"file://{name}"}]}),
        )
        .tag(Tag::custom("cap", ["resource:file://{name}", "0", "sat"]))
        .finalize(&relay.server)
        .unwrap(),
        announcement(11320, json!({"prompts":[{"name":"ask"}]}))
            .tag(Tag::custom("cap", ["prompt:ask", "0", "sat"]))
            .finalize(&relay.server)
            .unwrap(),
    ];
    let discover = |s: &mut Service, query: Value| {
        handle(
            s,
            "a",
            json!({"type":"cvm.discover","id":"d","query":query}),
        )
        .remove(0)
    };
    assert_eq!(
        discover(&mut service, json!({"limit":3,"search":"FORECAST"}))["servers"],
        json!([{"pubkey":server,"name":"Weather","description":"Forecast","paymentRequired":false,"capabilities":["logging","prompts","resources","tools"]}])
    );
    assert_eq!(relay.log().queries[0].limit, Some(12));
    assert_eq!(
        discover(&mut service, json!({"kinds":[11316]}))["servers"],
        json!([{"pubkey":server,"name":"Weather","description":"Forecast","capabilities":["logging"]}])
    );
    assert_eq!(
        discover(&mut service, json!({"search":"snow"}))["servers"],
        json!([])
    );
    assert_eq!(
        discover(&mut service, json!({"kinds":[1]}))["error"],
        "unsupported kind"
    );
    relay.log().announcements = vec![
        announcement(11317, json!({}))
            .tag(Tag::custom("cap", ["tool:forecast", "0-10", "sat"]))
            .finalize(&relay.server)
            .unwrap(),
    ];
    assert_eq!(
        discover(&mut service, json!({}))["servers"][0]["paymentRequired"],
        true
    );
    let mut options = NostrCvmTransportOptions::new(relay.clone());
    options.stream_probe_timeout = Duration::ZERO;
    assert!(matches!(
        create_nostr_cvm_transport(options),
        Err(CvmTransportError::InvalidTimeout)
    ));
    let mut options = NostrCvmTransportOptions::new(relay.clone());
    options.default_relays = vec!["wss://relay.example".into(); 33];
    assert!(matches!(
        create_nostr_cvm_transport(options),
        Err(CvmTransportError::InvalidRequest)
    ));
    let transport =
        create_nostr_cvm_transport(NostrCvmTransportOptions::new(relay.clone())).unwrap();
    let mut empty = create_cvm_service(CvmServiceOptions::new(transport)).unwrap();
    assert_eq!(discover(&mut empty, json!({}))["servers"], json!([]));
    let mut request = relay.request(1, "ping");
    assert_eq!(
        handle(&mut empty, "a", request.clone())[0]["error"],
        "server not found"
    );
    request["server"]["relays"] = json!(["wss://relay.example"]);
    assert!(handle(&mut empty, "b", request).is_empty());
}

#[test]
fn a_wrapped_reply_can_only_reach_its_original_registration() {
    let relay = Relay::new();
    let mut service = relay.service(true);
    let a = relay.start(&mut service, 21);
    assert!(a.ephemeral);
    assert_ne!(a.message["id"], 21);
    assert_eq!(
        a.message["params"]["_meta"]["progressToken"],
        a.message["id"]
    );
    assert!(handle(&mut service, "b", relay.request(21, "tools/call")).is_empty());
    let b = relay.last();
    assert_ne!(a.message["id"], b.message["id"]);
    assert_ne!(a.client, b.client);
    let event = json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"});
    let receive = relay.receiver(&a);
    let mut inner = relay.inner(&a, event.clone());
    let first = wrap(a.client, &inner);
    receive(first.clone());
    receive(first.clone());
    relay.receiver(&b)(first);
    inner.content.push(' ');
    receive(wrap(a.client, &inner));
    let other = Relay::new();
    receive(wrap(a.client, &other.inner(&a, event.clone())));
    receive(wrap(a.client, &relay.inner(&b, event.clone())));
    relay.deliver(
        &a,
        json!({"jsonrpc":"2.0","id":b.message["id"],"result":{}}),
    );
    relay.deliver(
        &a,
        json!({"jsonrpc":"2.0","id":a.message["id"],"method":null}),
    );
    relay.deliver(
        &a,
        json!({"jsonrpc":"2.0","method":"notifications/payment_completed"}),
    );
    assert_eq!(
        drain(&mut service),
        [
            json!({"type":"cvm.event","server":{"pubkey":relay.server.public_key().to_hex(),"relays":["wss://relay.example"]},"message":event})
        ]
    );
    relay.result(&a);
    assert_eq!(
        drain(&mut service),
        [
            json!({"type":"cvm.request.result","id":"r21","message":{"jsonrpc":"2.0","id":21,"result":{"content":[]}}})
        ]
    );
    assert_eq!(service.in_flight("b"), 1);
    service.on_window_destroyed("a");
    assert_eq!(relay.log().closed, 1);
    relay.deliver(&a, event);
    assert!(drain(&mut service).is_empty());
    service.dispose();
    assert_eq!(relay.log().closed, 2);
}

#[test]
fn initialization_is_shared_across_calls_and_can_recover_after_failure() {
    let relay = Relay::new();
    let mut service = relay.service(false);
    let initialized = |id: u64| {
        let mut request = relay.request(id, "ping");
        request["options"] = json!({"initialize":true});
        request
    };
    for number in [1, 2] {
        assert!(handle(&mut service, "a", initialized(number)).is_empty())
    }
    assert_eq!(relay.log().sent.len(), 1);
    let init = relay.last();
    assert!(!init.ephemeral);
    assert_eq!(init.message["method"], "initialize");
    relay.deliver(&init,json!({"jsonrpc":"2.0","id":init.message["id"],"error":{"code":-32001,"message":"failure"}}));
    assert_eq!(drain(&mut service)[0]["error"], "initialization failed");
    let init = relay.last();
    assert_eq!(init.message["method"], "initialize");
    relay.deliver(
        &init,
        json!({"jsonrpc":"2.0","method":"notifications/payment_required"}),
    );
    assert_eq!(drain(&mut service)[0]["error"], "payment required");
    assert!(handle(&mut service, "a", initialized(3)).is_empty());
    relay.result(&relay.last());
    assert!(drain(&mut service).is_empty());
    let request = relay.last();
    assert_eq!(request.message["method"], "ping");
    assert_eq!(
        relay.log().sent[3].message["method"],
        "notifications/initialized"
    );
    relay.result(&request);
    assert_eq!(drain(&mut service)[0]["message"]["id"], 3);
    assert!(handle(&mut service, "a", initialized(4)).is_empty());
    assert_eq!(relay.last().message["method"], "ping");
    let mut notification = relay.request(5, "unused");
    notification["message"] = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
    assert_eq!(
        handle(&mut service, "a", notification),
        [json!({"id":"r5","type":"cvm.request.result"})]
    );
}

#[test]
fn cancellation_and_progress_tokens_belong_to_one_live_call() {
    let relay = Relay::new();
    let mut service = relay.service(true);
    let with_meta = |id: u64, meta: Value| {
        let mut request = relay.request(id, "tools/call");
        request["message"]["params"] = json!({"_meta":meta});
        request
    };
    for (id, meta) in [(1, json!(true)), (2, json!({"progressToken":""}))] {
        assert_eq!(
            handle(&mut service, "a", with_meta(id, meta))[0]["error"],
            "invalid message"
        );
    }
    let meta = json!({"progressToken":7});
    assert!(handle(&mut service, "a", with_meta(3, meta.clone())).is_empty());
    let first = relay.last();
    assert_eq!(
        handle(&mut service, "a", with_meta(4, meta))[0]["error"],
        "invalid message"
    );
    let mut cancel = relay.request(5, "unused");
    cancel["message"] =
        json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":3}});
    assert_eq!(
        handle(&mut service, "a", cancel.clone()),
        [
            json!({"type":"cvm.request.result","id":"r3","error":"session closed"}),
            json!({"type":"cvm.request.result","id":"r5"})
        ]
    );
    assert_eq!(
        relay.last().message["params"]["requestId"],
        first.message["id"]
    );
    let mut init = relay.request(6, "tools/call");
    init["options"] = json!({"initialize":true});
    assert!(handle(&mut service, "a", init).is_empty());
    cancel["message"]["params"]["requestId"] = json!(6);
    assert_eq!(
        handle(&mut service, "a", cancel)[0]["error"],
        "session closed"
    );
    assert_eq!(relay.last().message["method"], "initialize");
    relay.result(&first);
    assert!(drain(&mut service).is_empty());
}

#[test]
fn an_unavailable_subscription_does_not_publish_or_poison_the_session() {
    let relay = Relay::new();
    let mut service = relay.service(true);
    relay.log().reject_subscription = true;
    assert_eq!(
        handle(&mut service, "a", relay.request(1, "ping"))[0]["error"],
        "provider unavailable"
    );
    assert!(relay.log().sent.is_empty());
    relay.log().reject_subscription = false;
    let request = relay.start(&mut service, 2);
    relay.deliver(
        &request,
        json!({"jsonrpc":"2.0","method":"notifications/payment_required"}),
    );
    assert_eq!(
        drain(&mut service),
        [json!({"type":"cvm.request.result","id":"r2","error":"payment required"})]
    );
}

#[test]
fn closing_a_session_during_lookup_releases_the_receiver_and_allows_key_rotation() {
    let relay = Relay::new();
    let mut service = relay.service(true);
    let list = json!({"type":"cvm.registry.list","id":"list"});
    assert_eq!(
        handle(&mut service, "a", list)[0]["error"],
        "unsupported method"
    );
    let first = relay.start(&mut service, 7);
    let close = json!({"type":"cvm.close","id":"close","server":{"pubkey":relay.server.public_key().to_hex()}});
    assert_eq!(
        handle(&mut service, "a", close),
        [
            json!({"type":"cvm.request.result","id":"r7","error":"session closed"}),
            json!({"type":"cvm.close.result","id":"close"})
        ]
    );
    let second = relay.start(&mut service, 7);
    assert_ne!(first.client, second.client);
    relay.result(&first);
    assert!(drain(&mut service).is_empty());
    assert_eq!(relay.log().closed, 1);
}

#[test]
fn an_idle_runtime_wakes_for_progress_and_delivers_it_before_the_reply() {
    use kehto_runtime::{RuntimeAdapter, SessionEntry, create_runtime};
    let count = Arc::new(AtomicU64::default());
    let wakes = count.clone();
    let mut runtime = create_runtime(RuntimeAdapter {
        on_deliveries_pending: Some(Arc::new(move || {
            wakes.fetch_add(1, Ordering::AcqRel);
        })),
        ..Default::default()
    });
    let relay = Relay::new();
    runtime.register_service("cvm", relay.service(true));
    let token = runtime
        .register_session(SessionEntry::new("weather", "forecast", "bytes").with_domains(["cvm"]));
    assert!(
        runtime
            .handle_bound_message(&token, &relay.request(4, "tools/call"))
            .is_empty()
    );
    let request = relay.last();
    let before = count.load(Ordering::Acquire);
    relay.frame(&request, 1, "ordinary", json!({}));
    relay.result(&request);
    assert!(count.load(Ordering::Acquire) > before);
    let deliveries = runtime.poll();
    assert_eq!(deliveries.len(), 2);
    assert_eq!(deliveries[0].message["type"], "cvm.event");
    assert_eq!(deliveries[1].message["message"]["id"], 4);
    runtime.unregister_session("weather");
    let before = count.load(Ordering::Acquire);
    relay.result(&request);
    assert_eq!(count.load(Ordering::Acquire), before);
}

#[test]
fn first_exchange_negotiates_payment_per_session_and_never_automatically_retries() {
    let relay = Relay::new();
    let mut service = relay.service(true);
    let first = relay.start(&mut service, 1);
    assert_eq!(first.mode.as_deref(), Some("explicit_gating"));
    let concurrent = relay.start(&mut service, 2);
    assert!(concurrent.mode.is_none());
    let reply = json!({"jsonrpc":"2.0","id":first.message["id"],"error":{"code":-32042,"message":"offered payment"}});
    let inner = EventBuilder::new(Kind::from(25910), reply.to_string())
        .tag(Tag::public_key(first.client))
        .tag(Tag::custom("payment_interaction", ["explicit_gating"]))
        .finalize(&relay.server)
        .unwrap();
    relay.receiver(&first)(wrap(first.client, &inner));
    assert_eq!(
        drain(&mut service),
        [json!({"type":"cvm.request.result","id":"r1","error":"payment required"})]
    );
    relay.result(&concurrent);
    assert_eq!(drain(&mut service)[0]["message"]["id"], 2);
    assert_eq!(relay.log().sent.len(), 2);
    let later = relay.start(&mut service, 3);
    assert!(later.mode.is_none());
    service.on_window_destroyed("a");
    let reset = relay.start(&mut service, 4);
    assert_eq!(reset.mode.as_deref(), Some("explicit_gating"));
    relay.deliver(&reset,json!({"jsonrpc":"2.0","id":reset.message["id"],"error":{"code":-32602,"message":"Unsupported payment_interaction","data":{"requested":"explicit_gating","supported":["transparent"]}}}));
    assert_eq!(drain(&mut service)[0]["error"], "payment required");
    assert_eq!(relay.log().sent.len(), 4);
}

#[test]
fn transparent_payment_notices_require_the_signed_request_reference() {
    let relay = Relay::new();
    let mut service = relay.service(true);
    let mut denied = relay.request(1, "tools/call");
    denied["options"] = json!({"payment":"deny"});
    assert!(handle(&mut service, "a", denied).is_empty());
    let request = relay.last();
    let free = relay.start(&mut service, 2);
    let gate =
        json!({"jsonrpc":"2.0","method":"notifications/payment_required","params":{"amount":1}});
    let mut unmatched = request.clone();
    unmatched.event_id = "a".repeat(64);
    relay.deliver(&unmatched, gate.clone());
    assert!(drain(&mut service).is_empty());
    relay.deliver(&request, gate);
    assert_eq!(
        drain(&mut service),
        [json!({"type":"cvm.request.result","id":"r1","error":"payment denied"})]
    );
    relay.result(&free);
    assert_eq!(drain(&mut service)[0]["message"]["id"], 2);
    assert_eq!(relay.log().sent.len(), 2);
}
