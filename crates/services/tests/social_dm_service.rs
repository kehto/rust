//! NAP-DM direction, ownership, replay and authenticated policy boundaries.
use kehto_runtime::{
    ApprovalSignal, PermissionAdapter, PermissionCategory, PermissionPrincipal,
    PermissionRuleAction, Runtime, RuntimeAdapter, RuntimePermissions, ServiceHandler,
    SessionEntry, create_runtime,
};
use kehto_services::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, mpsc};

const A: &str = "1b84c5567b126440995d3ed5aaba0565d71e1834604819ff9c17f5e9d5dd078f";
const B: &str = "4d4b6cd1361032ca9bd2aeb9d900aa4d45d9ead80ac9423374c451a7254d0766";
const RELAY: &str = "wss://RELAY.example:443/";

fn message(thread: &str) -> DmMessage {
    DmMessage {
        id: "m1".into(),
        conversation_id: thread.into(),
        sender_pubkey: A.into(),
        created_at: 1790337600,
        content: "hello".into(),
        status: DmMessageStatus::Received,
    }
}

#[derive(Default)]
struct Calls {
    listeners: Vec<(DmListener, ApprovalSignal)>,
    stopped: Vec<String>,
    sends: usize,
    closed: usize,
}

#[derive(Default, Clone)]
struct Bridge {
    calls: Arc<Mutex<Calls>>,
    repeat: bool,
    cancel: bool,
    fail: bool,
    urls: Vec<String>,
}

impl Bridge {
    fn emit(&self, index: usize, thread: &str) {
        let callback = self.calls.lock().unwrap().listeners[index].0.clone();
        callback(message(thread));
    }
}

impl DmAdapter for Bridge {
    fn plan_relays(&self, _: DmRelayOperation) -> Vec<String> {
        self.urls.clone()
    }
    fn status(&self) -> DmResult<DmStatus> {
        Ok(DmStatus {
            available: true,
            implementations: vec!["test".into()],
            capabilities: vec!["send".into()],
            ..Default::default()
        })
    }
    fn conversations_with_relays(
        &mut self,
        query: &DmConversationQuery,
        _: &[String],
        _: &ApprovalSignal,
    ) -> DmResult<DmConversationPage> {
        if query.cursor.is_some() {
            Err("history denied")
        } else {
            Ok(Default::default())
        }
    }
    fn messages_with_relays(
        &mut self,
        q: &DmMessageQuery,
        _: &[String],
        _: &ApprovalSignal,
    ) -> DmResult<DmMessagePage> {
        if self.fail {
            return Err("not found");
        }
        Ok(DmMessagePage {
            messages: vec![message(&q.conversation_id), message("wrong")],
            cursor: None,
        })
    }
    fn send_with_relays(
        &mut self,
        req: &DmSendRequest,
        urls: &[String],
        _: &ApprovalSignal,
    ) -> DmResult<DmSendResult> {
        if self.fail {
            return Err("send failed");
        }
        self.calls.lock().unwrap().sends += 1;
        if !self.urls.is_empty() {
            assert_eq!(urls, [RELAY]);
        }
        Ok(DmSendResult {
            ok: true,
            message: DmMessage {
                content: req.content.clone(),
                status: DmMessageStatus::Sent,
                ..message("thread")
            },
        })
    }
    fn subscribe_with_relays(
        &mut self,
        _: &DmSubscribeRequest,
        listener: DmListener,
        _: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<DmSubscription> {
        if self.fail {
            return Err("unavailable");
        }
        listener(message("thread"));
        let mut calls = self.calls.lock().unwrap();
        calls.listeners.push((listener, signal.clone()));
        if self.cancel {
            signal.cancel();
        }
        Ok(DmSubscription {
            subscription_id: format!(
                "live{}",
                if self.repeat {
                    1
                } else {
                    calls.listeners.len()
                }
            ),
        })
    }
    fn unsubscribe(&mut self, id: &str) -> DmResult<DmOk> {
        self.calls.lock().unwrap().stopped.push(id.into());
        Ok(DmOk { ok: true })
    }
    fn close(&mut self) {
        self.calls.lock().unwrap().closed += 1;
    }
}

fn service(bridge: &Bridge) -> DmService {
    create_dm_service(DmServiceOptions::new(bridge.clone()))
}

fn send(service: &mut DmService, window: &str, input: Value) -> Vec<Value> {
    let mut replies = vec![];
    service.handle_message(window, &input, &mut |m| replies.push(m));
    replies
}

fn drain(service: &mut DmService) -> Vec<(String, Value)> {
    let mut replies = vec![];
    service.drain_messages(&mut |w, m| replies.push((w.into(), m)));
    replies
}

#[test]
fn web_status_history_send_and_warning_lifetime() {
    let bridge = Bridge::default();
    let (tx, rx) = mpsc::channel();
    let mut options = DmServiceOptions::new(bridge.clone());
    options.warning = LegacyWarning::new().with_sink(move |s| tx.send(s.to_string()).unwrap());
    let mut handler = create_dm_service(options);
    assert_eq!(handler.descriptor().name, "dm");
    assert_eq!(
        send(&mut handler, "w", json!({"type":"dm.status","id":"s"})),
        [
            json!({"type":"dm.status.result","id":"s","available":true,"implementations":["test"],"capabilities":["send"]})
        ]
    );
    for msg in [
        json!({"recipients":[],"content":"hi"}),
        json!({"recipients":[A],"content":""}),
        json!({"recipients":["B"],"content":"hi"}),
        json!({"recipients":[B.to_uppercase()],"content":"hi"}),
        json!({"recipient":B,"content":"hi"}),
    ] {
        let mut req = msg;
        req["type"] = "dm.send".into();
        req["id"] = "m".into();
        assert_eq!(
            send(&mut handler, "w", req),
            [json!({"type":"dm.send.result","id":"m","error":"invalid recipient"})]
        );
    }
    assert!(rx.try_recv().is_err());
    let sent = send(
        &mut handler,
        "w",
        json!({"type":"dm.send","id":"m","recipients":[B],"content":"hi"}),
    );
    assert_eq!(
        sent,
        [
            json!({"type":"dm.send.result","id":"m","ok":true,"message":{"id":"m1","conversationId":"thread","senderPubkey":A,"createdAt":1790337600,"content":"hi","status":"sent"}})
        ]
    );
    assert_eq!(bridge.calls.lock().unwrap().sends, 1);
    assert_eq!(
        send(
            &mut handler,
            "w",
            json!({"type":"dm.conversations","id":"c"})
        ),
        [json!({"type":"dm.conversations.result","id":"c","conversations":[]})]
    );
    assert_eq!(
        send(
            &mut handler,
            "w",
            json!({"type":"dm.conversations","id":"x","cursor":"expired"})
        ),
        [json!({"type":"dm.conversations.result","id":"x","error":"history denied"})]
    );
    assert_eq!(
        send(
            &mut handler,
            "w",
            json!({"type":"dm.messages","id":"q","conversationId":"thread"})
        ),
        [json!({"type":"dm.messages.result","id":"q","messages":[message("thread")]})]
    );
    assert_eq!(
        send(
            &mut handler,
            "w",
            json!({"type":"dm.messages","id":"missing"})
        )[0]["error"],
        "invalid request"
    );
    for kind in ["dm.status.result", "dm.message", "other"] {
        assert!(send(&mut handler, "w", json!({"type":kind})).is_empty());
    }
    let warning = rx.try_recv().unwrap();
    assert!(
        warning.contains("[FW-DM-LEGACY-001]")
            && warning.contains("immutable relay planning")
            && warning.contains("once per service instance")
    );
    assert!(rx.try_recv().is_err());
}

#[test]
fn synchronous_pushes_follow_ack_and_stop_with_the_source() {
    let bridge = Bridge::default();
    let mut handler = service(&bridge);
    let subscribe = json!({"type":"dm.subscribe","id":"s","conversationId":"thread"});
    let push = json!({"type":"dm.message","subscriptionId":"live1","message":message("thread")});
    assert_eq!(
        send(&mut handler, "a", subscribe.clone()),
        [
            json!({"type":"dm.subscribe.result","id":"s","subscriptionId":"live1"}),
            push.clone()
        ]
    );
    let unsubscribe = json!({"type":"dm.unsubscribe","id":"u","subscriptionId":"live1"});
    assert_eq!(
        send(&mut handler, "b", unsubscribe.clone())[0]["error"],
        "subscription not found"
    );
    bridge.emit(0, "other");
    bridge.emit(0, "thread");
    assert_eq!(drain(&mut handler), [("a".into(), push)]);
    assert_eq!(
        send(&mut handler, "a", unsubscribe.clone()),
        [json!({"type":"dm.unsubscribe.result","id":"u","ok":true})]
    );
    assert_eq!(
        send(&mut handler, "a", unsubscribe)[0]["error"],
        "subscription not found"
    );
    bridge.emit(0, "thread");
    assert!(drain(&mut handler).is_empty());
    send(&mut handler, "a", subscribe.clone());
    send(&mut handler, "b", subscribe.clone());
    handler.on_capability_revoked("b", Some("dm:write"));
    handler.on_permission_revoked("a");
    bridge.emit(1, "thread");
    bridge.emit(2, "thread");
    assert_eq!(drain(&mut handler).len(), 1);
    handler.on_capability_revoked("b", Some("dm:read"));
    send(&mut handler, "b", subscribe);
    bridge.emit(3, "thread");
    bridge.calls.lock().unwrap().listeners[3].1.cancel();
    assert!(drain(&mut handler).is_empty());
    handler.dispose();
    handler.dispose();
    assert_eq!(
        send(&mut handler, "w", json!({"type":"dm.status","id":"s"}))[0]["error"],
        "unavailable"
    );
    drop(handler);
    let calls = bridge.calls.lock().unwrap();
    assert_eq!(calls.stopped, ["live1", "live2", "live3", "live4"]);
    assert_eq!(calls.closed, 1);
}

#[test]
fn rejected_or_duplicate_subscription_ids_cannot_leak_across_windows() {
    let req = json!({"type":"dm.subscribe","id":"s"});
    let bridge = Bridge {
        repeat: true,
        ..Default::default()
    };
    let mut handler = service(&bridge);
    send(&mut handler, "a", req.clone());
    assert_eq!(
        send(&mut handler, "b", req.clone()),
        [json!({"type":"dm.subscribe.result","id":"s","error":"unavailable"})]
    );
    bridge.emit(0, "thread");
    bridge.emit(1, "thread");
    assert!(drain(&mut handler).is_empty());
    let cancelled = Bridge {
        cancel: true,
        ..Default::default()
    };
    assert_eq!(
        send(&mut service(&cancelled), "a", req)[0]["error"],
        "cancelled"
    );
    assert_eq!(cancelled.calls.lock().unwrap().stopped, ["live1"]);
}

fn runtime(bridge: &Bridge, decision: PermissionRuleAction) -> Runtime {
    let permissions = RuntimePermissions::new(PermissionAdapter {
        default_decision: Some(Box::new(move |req, _| {
            if req
                .requirements
                .iter()
                .all(|r| r.category == PermissionCategory::Interface)
            {
                return PermissionRuleAction::Allow;
            }
            assert!(
                req.requirements
                    .iter()
                    .any(|r| r.category == PermissionCategory::Network
                        && r.scope.value == "wss://relay.example")
            );
            if req.requirements.iter().any(|r| r.operation == "dm.send") {
                assert!(
                    req.requirements
                        .iter()
                        .any(|r| r.category == PermissionCategory::Resource && r.scope.value == B)
                );
            }
            decision
        })),
        ..Default::default()
    })
    .unwrap();
    let mut rt = create_runtime(RuntimeAdapter {
        permissions: Some(permissions),
        ..Default::default()
    });
    let mut entry = SessionEntry::new("w", "chat", "a".repeat(64)).with_domains(["dm"]);
    entry.permission_principal = Some(PermissionPrincipal::Development {
        target: "http://localhost:5173".into(),
        artifact_hash: entry.aggregate_hash.clone(),
    });
    rt.register_session(entry);
    let mut options = DmServiceOptions::new(bridge.clone());
    options.warning = LegacyWarning::new().with_sink(|_| panic!("legacy"));
    rt.register_service("dm", create_dm_service(options));
    rt
}

#[test]
fn approval_requires_immutable_origins_and_recipients() {
    use PermissionRuleAction::*;
    let req = json!({"type":"dm.send","id":"m","recipients":[B],"content":"hello"});
    for (decision, urls, error) in [
        (Allow, vec![], "unavailable"),
        (Allow, vec!["wss://relay.example/path".into()], "forbidden"),
        (Deny, vec![RELAY.into()], "forbidden"),
        (Ask, vec![RELAY.into()], "unavailable"),
    ] {
        let bridge = Bridge {
            urls,
            ..Default::default()
        };
        let mut rt = runtime(&bridge, decision);
        let replies = rt.handle_message("w", &req);
        assert_eq!(
            replies[0].message,
            json!({"type":"dm.send.result","id":"m","error":error})
        );
        assert_eq!(bridge.calls.lock().unwrap().sends, 0);
    }
    let bridge = Bridge {
        urls: vec![RELAY.into(), RELAY.into()],
        ..Default::default()
    };
    let mut rt = runtime(&bridge, Allow);
    assert_eq!(rt.handle_message("w", &req)[0].message["ok"], true);
    let subscribe = json!({"type":"dm.subscribe","id":"s","conversationId":"thread"});
    let replies = rt.handle_message("w", &subscribe);
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0].message["type"], "dm.subscribe.result");
    assert_eq!(replies[1].message["type"], "dm.message");
    bridge.emit(0, "thread");
    assert_eq!(rt.drain_deliveries()[0].message["subscriptionId"], "live1");
    bridge.emit(0, "thread");
    rt.unregister_service("dm");
    assert!(rt.drain_deliveries().is_empty());
    assert_eq!(bridge.calls.lock().unwrap().stopped, ["live1"]);
}
#[test]
fn adapter_errors_have_no_success_fields_and_scoped_denials_do_not_reach_hooks() {
    let bridge = Bridge {
        fail: true,
        urls: vec![RELAY.into()],
        ..Default::default()
    };
    let mut handler = service(&bridge);
    let mut rt = runtime(&bridge, PermissionRuleAction::Deny);
    for (req, error) in [
        (
            json!({"type":"dm.send","id":"m","recipients":[B],"content":"test"}),
            "send failed",
        ),
        (
            json!({"type":"dm.messages","id":"q","conversationId":"thread"}),
            "not found",
        ),
        (json!({"type":"dm.subscribe","id":"s"}), "unavailable"),
    ] {
        let expected = json!({"type":format!("{}.result",req["type"].as_str().unwrap()),"id":req["id"],"error":error});
        assert_eq!(send(&mut handler, "w", req.clone()), [expected]);
        assert_eq!(
            rt.handle_message("w", &req)[0].message["error"],
            "forbidden"
        );
    }
}

#[test]
fn a_slow_window_keeps_bounded_live_queues() {
    let bridge = Bridge::default();
    let mut rt = create_runtime(RuntimeAdapter::default());
    rt.register_session(SessionEntry::new("w", "chat", "a".repeat(64)).with_domains(["dm"]));
    rt.register_service("dm", service(&bridge));
    for n in 0..5 {
        let replies = rt.handle_message("w", &json!({"type":"dm.subscribe","id":format!("s{n}")}));
        assert_eq!(replies.len(), 2);
    }
    for i in 0..5 {
        for _ in 0..1100 {
            bridge.emit(i, "thread");
        }
    }
    let deliveries = rt.drain_deliveries();
    assert_eq!(deliveries.len(), 4096);
    assert!(
        deliveries
            .iter()
            .all(|d| d.window_id == "w" && d.message["type"] == "dm.message")
    );
    rt.destroy_window("w");
    assert!(rt.drain_deliveries().is_empty());
}
#[test]
fn asynchronous_dm_callbacks_wake_the_host_once_per_batch() {
    let (wake, woken) = mpsc::channel();
    let mut rt = create_runtime(RuntimeAdapter {
        on_deliveries_pending: Some(Arc::new(move || wake.send(()).unwrap())),
        ..Default::default()
    });
    let bridge = Bridge::default();
    rt.register_session(SessionEntry::new("w", "chat", "a".repeat(64)).with_domains(["dm"]));
    rt.register_service("dm", service(&bridge));
    rt.handle_message("w", &json!({"type":"dm.subscribe","id":"s"}));
    let _ = woken.try_iter().count();
    let producer = bridge.clone();
    std::thread::spawn(move || {
        producer.emit(0, "thread");
        producer.emit(0, "thread");
    })
    .join()
    .unwrap();
    assert_eq!(woken.try_iter().count(), 1);
    assert_eq!(rt.drain_deliveries().len(), 2);
    rt.destroy_window("w");
    let _ = woken.try_iter().count();
    bridge.emit(0, "thread");
    assert!(woken.try_recv().is_err());
}
