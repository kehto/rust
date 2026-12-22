use super::*;

fn chunk(index: u64, text: &str) -> Value {
    json!({"frameType":"chunk","chunkIndex":index,"data":text})
}

#[test]
fn reordered_streams_are_forwarded_in_order_and_probe_messages_stay_local() {
    let relay = Relay::new();
    let mut service = relay.service(true);
    let request = relay.start(&mut service, 7);
    relay.frame(&request, 0, "ordinary", json!({}));
    relay.stream(&request, 1, json!({"frameType":"start"}));
    relay.stream(&request, 2, json!({"frameType":"accept"}));
    relay.stream(&request, 4, chunk(1, "!"));
    relay.stream(&request, 4, chunk(1, "!"));
    relay.stream(&request, 3, chunk(0, "Hello"));
    relay.stream(&request, 3, chunk(0, "Hello"));
    relay.stream(&request, 5, json!({"frameType":"ping","nonce":"xyz"}));
    let events = drain(&mut service);
    assert_eq!(
        events
            .iter()
            .map(|m| m["message"]["params"]["progress"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [0, 1, 2, 3, 4]
    );
    assert_eq!(
        relay.last().message["params"]["cvm"],
        json!({"type":"open-stream","frameType":"pong","nonce":"xyz"})
    );
    relay.at(2001);
    assert!(drain(&mut service).is_empty());
    let probe = relay.last();
    let nonce = &probe.message["params"]["cvm"]["nonce"];
    assert_eq!(probe.message["params"]["cvm"]["frameType"], "ping");
    relay.stream(&request, 6, json!({"frameType":"noop"}));
    relay.stream(&request, 6, json!({"frameType":"ping"}));
    relay.stream(&request, 6, json!({"frameType":"pong","nonce":"wrong"}));
    relay.stream(&request, 6, json!({"frameType":"pong","nonce":nonce}));
    assert!(drain(&mut service).is_empty());
    relay.at(3100);
    relay.stream(&request, 7, json!({"frameType":"close","lastChunkIndex":1}));
    relay.stream(&request, 8, json!({"frameType":"start"}));
    assert_eq!(
        drain(&mut service)[0]["message"]["params"]["cvm"]["frameType"],
        "close"
    );
    assert_eq!(relay.log().sent.len(), 3);
    relay.result(&request);
    assert_eq!(drain(&mut service)[0]["message"]["id"], 7);
}

#[test]
fn malformed_or_abandoned_streams_abort_without_ending_the_parent_request() {
    let relay = Relay::new();
    let mut service = relay.service(true);
    for (id, (frames, reason)) in [
        (vec![(2, json!({"frameType":"start"}))], "duplicate start"),
        (
            vec![(3, chunk(1, "A")), (3, chunk(1, "B"))],
            "conflicting duplicate chunk",
        ),
        (vec![(1, chunk(0, "A"))], "non-monotonic progress"),
        (
            vec![(1, json!({"frameType":"accept"}))],
            "non-monotonic progress",
        ),
        (
            vec![(2, chunk(1, "B")), (3, chunk(0, "A"))],
            "non-monotonic chunk order",
        ),
        (vec![(2, json!({"frameType":"chunk"}))], "malformed chunk"),
        (
            vec![(2, json!({"frameType":"close","lastChunkIndex":5}))],
            "close with unresolved chunk gaps",
        ),
        (vec![], "probe timeout"),
    ]
    .into_iter()
    .enumerate()
    {
        let request = relay.start(&mut service, id as u64);
        relay.stream(&request, 1, json!({"frameType":"start"}));
        for (progress, frame) in frames {
            relay.stream(&request, progress, frame)
        }
        let events = drain(&mut service);
        assert_eq!(events.len(), 1);
        if reason == "probe timeout" {
            relay.at(2000);
            assert!(drain(&mut service).is_empty());
            assert_eq!(relay.last().message["params"]["cvm"]["frameType"], "ping");
            relay.at(3000);
            assert!(drain(&mut service).is_empty());
        }
        assert_eq!(
            relay.last().message["params"]["cvm"],
            json!({"type":"open-stream","frameType":"abort","reason":reason})
        );
        relay.result(&request);
        assert_eq!(drain(&mut service)[0]["message"]["id"], id);
    }
}

fn metadata(body: &str) -> Value {
    json!({"frameType":"start","digest":format!("sha256:{}",hex::encode(Sha256::digest(body.as_bytes()))),"completionMode":"render","totalBytes":body.len(),"totalChunks":2})
}

#[test]
fn oversized_responses_require_complete_digest_checked_content_and_original_id() {
    let relay = Relay::new();
    let mut service = relay.service(true);
    let request = relay.start(&mut service, 7);
    let body =
        json!({"jsonrpc":"2.0","id":request.message["id"],"result":{"text":"☀"}}).to_string();
    let valid = metadata(&body);
    let unrelated = r#"{"jsonrpc":"2.0","id":"wrong","result":{}}"#;
    relay.transfer(&request, 1, metadata(unrelated));
    relay.transfer(
        &request,
        2,
        json!({"frameType":"chunk","data":&unrelated[..6]}),
    );
    relay.transfer(
        &request,
        3,
        json!({"frameType":"chunk","data":&unrelated[6..]}),
    );
    relay.transfer(&request, 4, json!({"frameType":"end"}));
    let chunk = |s: &str| json!({"frameType":"chunk","data":s});
    let end = json!({"frameType":"end"});
    let accept = json!({"frameType":"accept"});
    let mut bad = valid.clone();
    bad["totalBytes"] = json!(100 * 1024 * 1024 + 1);
    let mut corrupt = valid.clone();
    corrupt["digest"] = json!("sha256:corrupt");
    for start in [bad, corrupt] {
        relay.transfer(&request, 1, start);
        relay.transfer(&request, 2, chunk(&body[..8]));
        relay.transfer(&request, 3, chunk(&body[8..]));
        relay.transfer(&request, 4, end.clone());
    }
    relay.transfer(&request, 1, valid.clone());
    relay.transfer(&request, 3, accept.clone());
    relay.transfer(&request, 1, valid.clone());
    relay.transfer(&request, 2, chunk(&(body.clone() + ".")));
    relay.transfer(&request, 1, valid.clone());
    relay.transfer(&request, 2, chunk(&body));
    relay.transfer(&request, 3, end.clone());
    relay.transfer(&request, 1, valid.clone());
    relay.transfer(&request, 2, chunk(&body[..8]));
    relay.transfer(&request, 3, chunk(&body[8..]));
    relay.transfer(&request, 8, end.clone());
    relay.transfer(&request, 1, valid.clone());
    relay.transfer(&request, 2, json!({"frameType":"invalid"}));
    relay.transfer(&request, 3, json!({"frameType":"abort"}));
    assert!(drain(&mut service).is_empty());
    relay.transfer(&request, 1, valid);
    relay.transfer(&request, 2, accept);
    relay.transfer(&request, 4, chunk(&body[8..]));
    relay.transfer(&request, 3, chunk(&body[..8]));
    relay.transfer(&request, 5, end);
    assert_eq!(
        drain(&mut service),
        [
            json!({"type":"cvm.request.result","id":"r7","message":{"jsonrpc":"2.0","id":7,"result":{"text":"☀"}}})
        ]
    );
}

#[test]
fn receiver_backpressure_reordering_and_inbox_limits_are_enforced() {
    let relay = Relay::new();
    let mut service = relay.service(true);
    let request = relay.start(&mut service, 1);
    relay.stream(&request, 0, json!({"frameType":"start"}));
    for n in 1..=255 {
        relay.stream(&request, n + 1, chunk(n, "x"))
    }
    assert_eq!(drain(&mut service).len(), 1);
    relay.stream(&request, 257, chunk(256, "x"));
    relay.stream(&request, 258, chunk(257, "x"));
    assert!(drain(&mut service).is_empty());
    assert_eq!(
        relay.last().message["params"]["cvm"]["reason"],
        "gap buffer exhausted"
    );
    relay.result(&request);
    assert_eq!(drain(&mut service).len(), 1);
    let request = relay.start(&mut service, 2);
    for _ in 0..256 {
        relay.deliver(
            &request,
            json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"}),
        );
    }
    relay.stream(&request, 0, json!({"frameType":"start"}));
    relay.stream(&request, 1, chunk(0, "x"));
    assert_eq!(drain(&mut service).len(), 256);
    assert_eq!(
        relay.last().message["params"]["cvm"]["reason"],
        "receiver busy"
    );
    for n in 0..257 {
        relay.frame(&request, n, "ordinary", json!({}))
    }
    assert_eq!(drain(&mut service)[0]["error"], "provider unavailable");
}

#[test]
fn transfer_slots_are_shared_across_endpoints_and_returned_on_teardown() {
    let relay = Relay::new();
    let mut service = relay.service(true);
    for id in 0..DEFAULT_CVM_MAX_IN_FLIGHT {
        let request = relay.start(&mut service, id as u64);
        relay.transfer(&request, 1, metadata("{}"));
    }
    assert!(drain(&mut service).is_empty());
    assert!(handle(&mut service, "b", relay.request(7, "tools/call")).is_empty());
    let last = relay.last();
    let body =
        json!({"jsonrpc":"2.0","id":last.message["id"],"result":{"weather":"clear"}}).to_string();
    let transfer = || {
        relay.transfer(&last, 1, metadata(&body));
        relay.transfer(&last, 2, json!({"frameType":"chunk","data":&body[..5]}));
        relay.transfer(&last, 3, json!({"frameType":"chunk","data":&body[5..]}));
        relay.transfer(&last, 4, json!({"frameType":"end"}));
    };
    transfer();
    assert!(drain(&mut service).is_empty());
    service.on_window_destroyed("a");
    transfer();
    let mut sent = vec![];
    service.drain_messages(&mut |window, reply| {
        assert_eq!(window, "b");
        sent.push(reply)
    });
    assert_eq!(sent[0]["message"]["result"]["weather"], "clear");
}
