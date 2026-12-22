//! NAP-INC 005a70f. Check registration identity, queue limits and terminal
//! ordering separately from the captured kehto/web wire trace in inc_parity.

use kehto_runtime::{
    INC_CHANNEL_DELIVERY_FAILED, INC_MAX_CHANNELS_PER_WINDOW, INC_MAX_PAYLOAD_BYTES, IncDelivery,
    IncRuntime, KEHTO_INC_DTAG_TARGET_RETIRED, SessionEntry, SessionRegistry, create_inc_runtime,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

struct Host {
    sessions: SessionRegistry,
    inc: IncRuntime,
}

impl Host {
    fn new() -> Self {
        let mut sessions = SessionRegistry::default();
        for (window, tag) in [("a", "mixer"), ("b", "mixer"), ("c", "")] {
            sessions
                .register(SessionEntry::new(window, tag, window.repeat(64)).with_domains(["inc"]));
        }
        sessions.register(
            SessionEntry::new("hidden", "hidden-app", "d".repeat(64)).with_domains(["theme"]),
        );
        Self {
            sessions,
            inc: create_inc_runtime(),
        }
    }

    fn send(&mut self, window: &str, message: Value) -> Vec<IncDelivery> {
        self.inc
            .handle_message(window, &message, &self.sessions, &|_, _| true)
    }

    fn endpoint(&mut self, window: &str) -> String {
        self.inc.endpoint_id(window, &self.sessions).unwrap()
    }

    fn list(&mut self, window: &str) -> Value {
        self.send(window, json!({"type":"inc.channel.list","id":"list"}))[0].1["channels"].clone()
    }

    fn open_request(&mut self, target: &str) -> Value {
        json!({"type":"inc.channel.open","id":"open","target":self.endpoint(target)})
    }

    fn open(&mut self, source: &str, target: &str) -> String {
        let request = self.open_request(target);
        let sent = self.send(source, request);
        assert_eq!(sent[0].0, target);
        assert_eq!(sent[0].1["type"], "inc.channel.opened");
        assert_eq!(sent[1].0, source);
        assert_eq!(sent[1].1["type"], "inc.channel.open.result");
        assert_eq!(sent[0].1["channelId"], sent[1].1["channelId"]);
        sent[0].1["channelId"].as_str().unwrap().to_owned()
    }
}

fn closed(channel: &str, reason: &str) -> Value {
    json!({"type":"inc.channel.closed","channelId":channel,"reason":reason})
}

#[test]
fn endpoint_ids_hide_host_identity_and_do_not_cross_registrations() {
    let mut host = Host::new();
    assert!(host.inc.endpoint_id("missing", &host.sessions).is_none());
    let first = host.endpoint("a");
    let second = host.endpoint("b");
    let root = host.endpoint("c");
    for id in [&first, &second, &root] {
        assert_eq!(id.len(), 32);
        assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
    }
    assert_ne!(first, second);
    assert_ne!(second, root);
    assert_eq!(first, host.endpoint("a"));
    let channel = host.open("a", "b");
    host.send(
        "a",
        json!({"type":"inc.subscribe","id":"sub","topic":"notes"}),
    );
    assert_eq!(
        host.inc.retire_endpoint("a"),
        vec![("b".into(), closed(&channel, "peer destroyed"))]
    );
    assert!(host.inc.retire_endpoint("a").is_empty());
    host.sessions
        .register(SessionEntry::new("a", "mixer", "a".repeat(64)));
    assert_ne!(host.endpoint("a"), first);
    assert!(
        host.send("b", json!({"type":"inc.emit","topic":"notes"}))
            .is_empty()
    );
    assert!(
        host.send("a", json!({"type":"inc.channel.emit","channelId":channel}))
            .is_empty()
    );
    let sent = host.send(
        "b",
        json!({"type":"inc.channel.open","id":"old","target":first}),
    );
    assert_eq!(sent[0].1["error"], "target not found");
    assert_eq!(host.list("b"), json!([]));
}

#[test]
fn deny_stale_source_and_recipient_even_before_the_host_finishes_teardown() {
    let mut host = Host::new();
    let first = host.open("a", "b");
    let second = host.open("b", "a");
    let before = host.endpoint("b");
    host.send(
        "b",
        json!({"type":"inc.subscribe","id":"s","topic":"notes"}),
    );
    host.sessions
        .register(SessionEntry::new("b", "mixer", "b".repeat(64)));
    assert!(host.inc.endpoint_id("b", &host.sessions).is_none());
    let open = host.send(
        "a",
        json!({"type":"inc.channel.open","id":"o","target":before}),
    );
    assert_eq!(open[0].1["error"], "target not found");
    assert!(
        host.send("a", json!({"type":"inc.emit","topic":"notes"}))
            .is_empty()
    );
    assert_eq!(host.list("b"), json!([]));
    assert_eq!(host.list("a"), json!([]));
    assert!(
        host.send("b", json!({"type":"inc.channel.broadcast"}))
            .is_empty()
    );
    assert!(
        host.send("b", json!({"type":"inc.channel.close","channelId":first}))
            .is_empty()
    );
    assert_eq!(
        host.send("a", json!({"type":"inc.channel.emit","channelId":first})),
        vec![("a".into(), closed(&first, "peer destroyed"))]
    );
    assert_eq!(
        host.send("a", json!({"type":"inc.channel.close","channelId":second})),
        vec![("a".into(), closed(&second, "peer destroyed"))]
    );
}

#[test]
fn destroy_and_revoke_drop_routes_while_the_live_address_remains_stable() {
    let mut host = Host::new();
    let address = host.endpoint("b");
    let channel = host.open("a", "b");
    host.send(
        "b",
        json!({"type":"inc.subscribe","id":"s","topic":"notes"}),
    );
    let end = json!({"type":"inc.channel.closed","channelId":channel});
    assert_eq!(
        host.inc.revoke_window("b"),
        vec![("a".into(), end.clone()), ("b".into(), end)]
    );
    assert!(host.inc.revoke_window("b").is_empty());
    assert!(
        host.send("a", json!({"type":"inc.emit","topic":"notes"}))
            .is_empty()
    );
    assert_eq!(host.endpoint("b"), address);
    let next = host.open("b", "c");
    assert_eq!(
        host.inc.destroy_window("b"),
        vec![("c".into(), closed(&next, "peer destroyed"))]
    );
    assert_eq!(host.endpoint("b"), address);
    host.open("a", "b");
    host.inc.clear();
    assert_eq!(host.list("a"), json!([]));
    assert_ne!(host.endpoint("b"), address);
}

#[test]
fn only_live_d_tags_trigger_one_redacted_retirement_diagnostic() {
    let mut host = Host::new();
    let reports = Arc::new(Mutex::new(Vec::new()));
    let output = Arc::clone(&reports);
    host.inc = host
        .inc
        .with_diagnostics(move |line| output.lock().unwrap().push(line.to_owned()));
    host.open("a", "b");
    for target in [
        json!("unknown"),
        json!("b"),
        json!(""),
        json!(42),
        Value::Null,
    ] {
        let result = host.send(
            "a",
            json!({"type":"inc.channel.open","id":"o","target":target}),
        );
        assert_eq!(result[0].1["error"], "target not found");
    }
    assert!(reports.lock().unwrap().is_empty());
    for name in ["mixer", "mixer", "hidden-app"] {
        let result = host.send(
            "a",
            json!({"type":"inc.channel.open","id":"o","target":name}),
        );
        assert_eq!(result[0].1["error"], "target not found");
    }
    let warnings = reports.lock().unwrap();
    assert_eq!(warnings.len(), 1);
    let warning = &warnings[0];
    assert!(warning.contains(KEHTO_INC_DTAG_TARGET_RETIRED));
    assert!(warning.contains("endpoint identifier"));
    assert!(warning.contains("once per runtime"));
    assert!(!warning.contains("mixer"));
    assert!(!warning.contains("hidden-app"));
}

#[test]
fn unregistered_or_unexposed_endpoints_never_get_a_channel() {
    let mut host = Host::new();
    let request = host.open_request("b");
    for source in ["missing", "hidden"] {
        assert!(host.send(source, request.clone()).is_empty());
    }
    let hidden = host.open_request("hidden");
    assert_eq!(host.send("a", hidden)[0].1["error"], "target denied");
    let refused = host
        .inc
        .handle_message("a", &request, &host.sessions, &|target, cap| {
            assert_eq!((target, cap), ("b", "relay:read"));
            false
        });
    assert_eq!(refused[0].1["error"], "target denied");
    assert_eq!(host.list("b"), json!([]));
    let denied = host.send(
        "c",
        json!({"type":"inc.channel.open","id":"d","target":"mixer"}),
    );
    assert_eq!(denied[0].1["error"], "target not found");
}

#[test]
fn retired_or_colliding_ids_are_never_reused() {
    let mut host = Host::new();
    let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = Arc::clone(&attempts);
    host.inc = host.inc.with_id_source(move || {
        counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some([1; 16])
    });
    let selected = host.open_request("b");
    let failed = host.send("a", selected);
    assert_eq!(failed[0].1["error"], "endpoint unavailable");
    assert_eq!(attempts.load(std::sync::atomic::Ordering::Relaxed), 5);
    host.send(
        "b",
        json!({"type":"inc.subscribe","id":"s","topic":"notes"}),
    );
    assert!(
        host.send("a", json!({"type":"inc.emit","topic":"notes"}))
            .is_empty()
    );
    host.inc.retire_endpoint("b");
    assert!(host.inc.endpoint_id("c", &host.sessions).is_none());
    host.inc = host.inc.with_id_source(|| None);
    assert!(host.inc.endpoint_id("a", &host.sessions).is_none());
}

#[test]
fn unavailable_channel_id_never_creates_a_handle() {
    let mut host = Host::new();
    let mut ids = [[1; 16], [2; 16], [3; 16], [3; 16]].into_iter();
    host.inc = host.inc.with_id_source(move || ids.next());
    let channel = host.open("a", "b");
    host.send("a", json!({"type":"inc.channel.close","channelId":channel}));
    let second = host.open_request("b");
    let deliveries = host.send("a", second);
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].1["error"], "channel unavailable");
    assert_eq!(host.list("b"), json!([]));
}

#[test]
fn opaque_topics_have_exact_membership_and_no_host_commands() {
    let mut host = Host::new();
    let mut message = json!({"type":"inc.subscribe","id":"topic","topic":"shell:state-get"});
    host.send("b", message.clone());
    host.send("c", message.clone());
    message["type"] = json!("inc.unsubscribe");
    host.send("b", message.clone());
    let event = json!({"type":"inc.emit","topic":"shell:state-get","payload":{"bytes":[1,2,3]}});
    let sent = host.send("a", event.clone());
    assert_eq!(
        sent,
        vec![(
            "c".into(),
            json!({
                "type":"inc.event","topic":"shell:state-get","sender":host.endpoint("a"),"payload":{"bytes":[1,2,3]}
            })
        )]
    );
    assert!(
        host.inc
            .handle_message("a", &event, &host.sessions, &|_, _| false)
            .is_empty()
    );
    host.send("c", message.clone());
    host.send("c", message);
    assert!(host.send("a", event).is_empty());
    for kind in [
        "inc.event",
        "inc.channel.opened",
        "inc.channel.closed",
        "other.emit",
        "inc.unknown",
    ] {
        assert!(
            host.send("a", json!({"type":kind,"sender":"b","peer":"c"}))
                .is_empty()
        );
    }
}

#[test]
fn no_channel_exists_when_either_open_handoff_fails() {
    let mut host = Host::new();
    for refused in ["inc.channel.opened", "inc.channel.open.result"] {
        let request = host.open_request("b");
        let mut sent = Vec::new();
        host.inc.handle_message_with_delivery(
            "a",
            &request,
            &host.sessions,
            &|_, _| true,
            &mut |window, event| {
                if event["type"] == refused {
                    return false;
                }
                sent.push((window.to_owned(), event));
                true
            },
        );
        if refused == "inc.channel.opened" {
            assert_eq!(
                sent,
                vec![(
                    "a".into(),
                    json!({
                        "type":"inc.channel.open.result", "id":"open", "error":"target unavailable"
                    })
                )]
            );
        } else {
            assert_eq!(sent.len(), 2);
            assert_eq!(sent[0].0, "b");
            assert_eq!(sent[0].1["type"], "inc.channel.opened");
            assert_eq!(
                sent[1],
                (
                    "b".into(),
                    json!({
                        "type":"inc.channel.closed","channelId":sent[0].1["channelId"]
                    })
                )
            );
        }
        assert_eq!(host.list("a"), json!([]));
        assert_eq!(host.list("b"), json!([]));
    }
}

#[test]
fn a_failed_broadcast_closes_only_that_channel_and_never_rechecks_grants() {
    for unwinds in [false, true] {
        let mut host = Host::new();
        let ab = host.open("a", "b");
        let ac = host.open("a", "c");
        let mut sent = Vec::new();
        host.inc.handle_message_with_delivery(
            "a",
            &json!({"type":"inc.channel.broadcast","payload":false}),
            &host.sessions,
            &|_, _| panic!("re-authorized an established channel"),
            &mut |window, event| {
                if window == "b" && event["type"] == "inc.channel.event" {
                    assert!(!unwinds, "closed port");
                    return false;
                }
                sent.push((window.to_owned(), event));
                true
            },
        );
        let failed = closed(&ab, INC_CHANNEL_DELIVERY_FAILED);
        assert_eq!(
            sent,
            vec![
                ("a".into(), failed.clone()),
                ("b".into(), failed),
                (
                    "c".into(),
                    json!({
                        "type": "inc.channel.event", "channelId": ac,
                        "sender": host.endpoint("a"), "payload": false
                    })
                )
            ]
        );
        assert_eq!(host.list("b"), json!([]));
        assert_eq!(host.list("a"), json!([{"id":ac,"peer":host.endpoint("c")}]));
    }
}

#[test]
fn channel_limits_apply_to_both_ends_and_release_on_close() {
    let mut host = Host::new();
    let first = host.open("a", "b");
    for _ in 1..INC_MAX_CHANNELS_PER_WINDOW {
        host.open("a", "b");
    }
    for (from, to) in [("a", "c"), ("c", "b")] {
        let request = host.open_request(to);
        assert_eq!(
            host.send(from, request)[0].1["error"],
            "channel limit reached"
        );
    }
    host.send("b", json!({"type":"inc.channel.close","channelId":first}));
    host.open("a", "c");
    host.open("c", "b");
}

#[test]
fn a_broadcast_always_excludes_the_sender() {
    let mut host = Host::new();
    // kehto/web permits a host to select a loopback endpoint. NAP-INC still
    // excludes the sender from the recipients of inc.channel.broadcast.
    let own = host.open("a", "a");
    let other = host.open("a", "b");
    let sent = host.send("a", json!({"type":"inc.channel.broadcast"}));
    assert_eq!(
        sent,
        vec![(
            "b".into(),
            json!({
                "type":"inc.channel.event","sender":host.endpoint("a"),"channelId":other
            })
        )]
    );
    assert_eq!(host.list("a")[0]["id"], own);
    host.send(
        "a",
        json!({"type": "inc.channel.close", "channelId": other}),
    );
    let terminal = json!({"type": "inc.channel.closed", "channelId": own});
    assert_eq!(
        host.send("a", json!({"type": "inc.channel.close", "channelId": own})),
        vec![("a".into(), terminal.clone()), ("a".into(), terminal)]
    );
    assert_eq!(host.list("a"), json!([]));
}

#[test]
fn one_mebibyte_is_a_utf8_json_limit_for_topics_and_channels() {
    let mut host = Host::new();
    host.send(
        "b",
        json!({"type":"inc.subscribe","topic":"notes","id":"s"}),
    );
    // The string's two quotes also count in the encoded value.
    let mut payload = "é".repeat((INC_MAX_PAYLOAD_BYTES - 2) / 2);
    let at_limit = host.send(
        "a",
        json!({"type":"inc.emit","topic":"notes","payload":payload}),
    );
    assert_eq!(at_limit[0].1["payload"], payload);
    payload.push('x');
    assert!(
        host.send(
            "a",
            json!({"type":"inc.emit","topic":"notes","payload":payload})
        )
        .is_empty()
    );
    let channel = host.open("a", "b");
    let events = host.send(
        "a",
        json!({"type":"inc.channel.emit","channelId":channel, "payload":payload}),
    );
    let failed = closed(&channel, INC_CHANNEL_DELIVERY_FAILED);
    assert_eq!(
        events,
        vec![("a".into(), failed.clone()), ("b".into(), failed)]
    );
    assert_eq!(host.list("b"), json!([]));
}
