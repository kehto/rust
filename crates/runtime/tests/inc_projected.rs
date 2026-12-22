//! The standalone router borrows projection values for one dispatch.

use kehto_runtime::{
    INC_CHANNEL_DELIVERY_FAILED, INC_MAX_CHANNELS_PER_WINDOW, IncRuntime, ProjectedIncMessage,
    SessionEntry, SessionRegistry, SessionToken, format_denial_reason,
};
use serde_json::{Value, json};

struct Host {
    sessions: SessionRegistry,
    router: IncRuntime,
    denied: Option<(&'static str, &'static str)>,
    unavailable: Option<&'static str>,
}

type Frame = (String, Value, bool);

fn entry(window: &str) -> SessionEntry {
    SessionEntry::new_at(window, "series", "a".repeat(64), 171).with_domains(["inc"])
}

impl Host {
    fn new() -> Self {
        let mut sessions = SessionRegistry::default();
        for window in ["a", "b", "c"] {
            sessions.register(entry(window));
        }
        sessions.register(entry("hidden").with_domains(["theme"]));
        Self {
            sessions,
            router: IncRuntime::default(),
            denied: None,
            unavailable: None,
        }
    }

    fn token(&self, window: &str) -> SessionToken {
        self.sessions.token(window).unwrap()
    }

    fn dispatch(
        &mut self,
        token: &SessionToken,
        envelope: Value,
        payload: Option<&[u32]>,
        size: usize,
    ) -> Vec<Frame> {
        let mut frames = Vec::new();
        self.router.handle_projected_message(
            token,
            ProjectedIncMessage {
                envelope: &envelope,
                payload,
                payload_bytes: size,
                max_payload_bytes: 12,
            },
            &self.sessions,
            &|window, cap| self.denied != Some((window, cap)),
            &mut |target, message, value| {
                assert!(self.sessions.is_current(target));
                assert!(message.get("payload").is_none());
                if matches!(
                    message["type"].as_str(),
                    Some("inc.event" | "inc.channel.event")
                ) {
                    if let Some(expected) = payload {
                        assert!(std::ptr::eq(value.unwrap(), expected));
                    }
                } else {
                    assert!(value.is_none());
                }
                let id = target.window_id();
                frames.push((id.to_string(), message, value.is_some()));
                self.unavailable != Some(id)
            },
        );
        frames
    }

    fn send(&mut self, window: &str, message: Value, value: Option<&[u32]>) -> Vec<Frame> {
        let token = self.token(window);
        self.dispatch(
            &token,
            message,
            value,
            value.map_or(0, std::mem::size_of_val),
        )
    }

    fn open_request(&mut self, target: &str) -> Value {
        let endpoint = self.router.endpoint_id(target, &self.sessions).unwrap();
        json!({"type":"inc.channel.open","id":"open","target":endpoint})
    }

    fn open(&mut self, target: &str) -> Value {
        let request = self.open_request(target);
        let frames = self.send("a", request, None);
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].0, target);
        assert_eq!(frames[0].1["type"], "inc.channel.opened");
        assert_eq!(frames[1].0, "a");
        assert_eq!(frames[1].1["type"], "inc.channel.open.result");
        assert_eq!(frames[0].1["channelId"], frames[1].1["channelId"]);
        frames[1].1["channelId"].clone()
    }
}

const BITS: &[u32] = &[0x80000000, 0x7fc00045, 0x3f800000];

#[test]
fn topics_use_the_bound_registration_and_borrow_the_same_snapshot_in_order() {
    let mut host = Host::new();
    assert_eq!(
        host.sessions
            .get_entry_by_window_id("a")
            .unwrap()
            .registered_at,
        171
    );
    let subscribe = json!({"type":"inc.subscribe","topic":"series","id":"watch"});
    let emit = json!({"type":"inc.emit","topic":"series","sender":"forged","payloadBytes":1});
    for window in ["c", "a", "b", "b"] {
        let frames = host.send(window, subscribe.clone(), None);
        assert_eq!(
            frames[0].1,
            json!({"type":"inc.subscribe.result","id":"watch"})
        );
    }
    let sender = host.router.endpoint_id("a", &host.sessions).unwrap();
    let event = json!({"type":"inc.event","topic":"series","sender":sender});
    assert_eq!(
        host.send("a", emit.clone(), Some(BITS)),
        [
            ("c".into(), event.clone(), true),
            ("b".into(), event.clone(), true),
        ]
    );
    host.denied = Some(("c", "relay:read"));
    assert_eq!(
        host.send("a", emit.clone(), None),
        [("b".into(), event, false)]
    );
    assert!(host.send("a", emit.clone(), Some(&[0; 4])).is_empty());
    host.denied = Some(("a", "relay:write"));
    assert!(host.send("a", emit.clone(), Some(BITS)).is_empty());
    host.denied = None;
    host.send(
        "c",
        json!({"type":"inc.unsubscribe","topic":"series"}),
        None,
    );
    assert!(host.router.revoke_window("b").is_empty());
    assert!(host.send("a", emit, Some(BITS)).is_empty());
}

#[test]
fn reject_unbound_messages_before_dispatch_and_denied_opens_before_delivery() {
    let mut host = Host::new();
    let request = host.open_request("b");
    let old = host.token("a");
    host.router.retire_endpoint("a");
    let current = host.sessions.register(entry("a"));
    assert!(host.dispatch(&old, request.clone(), None, 0).is_empty());
    assert!(host.send("hidden", request.clone(), None).is_empty());
    assert!(host.send("a", request.clone(), Some(BITS)).is_empty());
    assert!(host.dispatch(&current, request.clone(), None, 1).is_empty());
    for message in [
        json!({"type":"inc.channel.open","payload":null}),
        json!({"type":"inc.channel.opened"}),
        json!({"type":"relay.subscribe"}),
        Value::Null,
    ] {
        assert!(host.send("a", message, None).is_empty());
    }
    host.denied = Some(("a", "relay:read"));
    let denied = host.send("a", request.clone(), None);
    assert_eq!(
        denied,
        [(
            "a".into(),
            json!({
                "type":"inc.channel.open.result","id":"open","error":format_denial_reason("relay:read")
            }),
            false
        )]
    );
    host.denied = Some(("b", "relay:read"));
    assert_eq!(
        host.send("a", request.clone(), None)[0].1["error"],
        "target denied"
    );
    host.denied = None;
    host.unavailable = Some("b");
    assert_eq!(
        host.send("a", request, None)[1].1["error"],
        "target unavailable"
    );
}

#[test]
fn channel_failure_is_terminal_and_does_not_skip_the_next_recipient() {
    let mut host = Host::new();
    let first = host.open("b");
    let next = host.open("c");
    let direct = json!({"type":"inc.channel.emit","channelId":first});
    assert!(host.send("c", direct.clone(), Some(BITS)).is_empty());
    host.denied = Some(("a", "relay:read"));
    assert_eq!(host.send("a", direct.clone(), Some(BITS))[0].0, "b");
    host.unavailable = Some("b");
    let broadcast = json!({"type":"inc.channel.broadcast"});
    let frames = host.send("a", broadcast.clone(), Some(BITS));
    assert_eq!(frames.len(), 4);
    assert_eq!(frames[0].0, "b");
    assert_eq!(frames[0].1["type"], "inc.channel.event");
    let closed =
        json!({"type":"inc.channel.closed","channelId":first,"reason":INC_CHANNEL_DELIVERY_FAILED});
    assert_eq!(frames[1], ("a".into(), closed.clone(), false));
    assert_eq!(frames[2], ("b".into(), closed, false));
    assert_eq!(frames[3].0, "c");
    assert_eq!(frames[3].1["channelId"], next);
    assert!(host.send("a", direct, Some(BITS)).is_empty());
    let overflow = host.send("a", broadcast.clone(), Some(&[0; 4]));
    assert_eq!(overflow.len(), 2);
    assert_eq!(overflow[0].1["reason"], INC_CHANNEL_DELIVERY_FAILED);
    assert_eq!(overflow[1].1["channelId"], next);
    assert!(host.send("a", broadcast, Some(BITS)).is_empty());
}

#[test]
fn revocation_and_retirement_end_fanout_before_a_replacement_can_bind() {
    let mut host = Host::new();
    let first = host.open("b");
    let second = host.open("c");
    let revoked = host.router.revoke_window("b");
    assert_eq!(revoked.len(), 2);
    assert_eq!(revoked[0].1["channelId"], first);
    let retired = host.router.retire_endpoint("c");
    assert_eq!(retired.len(), 1);
    assert_eq!(retired[0].1["channelId"], second);
    assert_eq!(retired[0].1["reason"], "peer destroyed");
    host.sessions.register(entry("c"));
    let result = host.send("a", json!({"type":"inc.channel.list","id":"list"}), None);
    assert_eq!(result[0].1["channels"], json!([]));
    assert!(
        host.send("a", json!({"type":"inc.channel.broadcast"}), Some(BITS))
            .is_empty()
    );
}

#[test]
fn direct_handoffs_select_one_link_even_when_the_window_is_full() {
    let mut host = Host::new();
    let first = host.open("b");
    let own = host.open("a");
    for _ in 3..INC_MAX_CHANNELS_PER_WINDOW {
        host.open("b");
    }
    let last = host.open("c");
    let emit = |id: &Value| json!({"type":"inc.channel.emit","channelId":id});
    for (from, to, id) in [
        ("a", "b", &first),
        ("a", "a", &own),
        ("a", "c", &last),
        ("c", "a", &last),
    ] {
        let sender = host.router.endpoint_id(from, &host.sessions).unwrap();
        let event = json!({"type":"inc.channel.event","channelId":id,"sender":sender});
        assert_eq!(
            host.send(from, emit(id), Some(BITS)),
            [(to.into(), event, true)]
        );
    }
    for request in [
        emit(&Value::Null),
        emit(&json!("absent")),
        json!({"type":"inc.channel.emit"}),
    ] {
        assert!(host.send("a", request, Some(&[0; 4])).is_empty());
    }
    assert!(host.send("b", emit(&last), Some(&[0; 4])).is_empty());

    host.unavailable = Some("c");
    let failed = host.send("a", emit(&last), Some(BITS));
    assert_eq!(failed.len(), 3);
    assert_eq!(failed[0].0, "c");
    let closed =
        json!({"type":"inc.channel.closed","channelId":last,"reason":INC_CHANNEL_DELIVERY_FAILED});
    assert_eq!(failed[1], ("a".into(), closed.clone(), false));
    assert_eq!(failed[2], ("c".into(), closed, false));
    assert!(host.send("a", emit(&last), Some(BITS)).is_empty());

    let remaining = host.send("a", json!({"type":"inc.channel.broadcast"}), Some(BITS));
    assert_eq!(remaining.len(), INC_MAX_CHANNELS_PER_WINDOW - 2);
    assert_eq!(remaining[0].1["channelId"], first);
    assert!(remaining.iter().all(|(window, _, _)| window == "b"));
}

#[test]
fn a_replacement_never_inherits_a_direct_channel() {
    let mut host = Host::new();
    let first = host.open("b");
    let second = host.open("c");
    let message = json!({"type":"inc.channel.emit","channelId":first});
    let retired = host.token("b");
    host.sessions.register(entry("b"));
    assert!(
        host.dispatch(&retired, message.clone(), Some(BITS), 12)
            .is_empty()
    );
    assert!(host.send("b", message.clone(), Some(BITS)).is_empty());
    let destroyed =
        json!({"type":"inc.channel.closed","channelId":first,"reason":"peer destroyed"});
    assert_eq!(
        host.send("a", message.clone(), Some(BITS)),
        [("a".into(), destroyed, false)]
    );
    assert!(host.send("a", message, Some(BITS)).is_empty());
    let surviving = json!({"type":"inc.channel.emit","channelId":second});
    assert_eq!(host.send("a", surviving.clone(), Some(BITS))[0].0, "c");
    assert_eq!(host.router.revoke_window("c").len(), 2);
    assert!(host.send("a", surviving, Some(BITS)).is_empty());
}
