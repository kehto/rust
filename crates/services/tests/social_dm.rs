//! Real NIP-17 interoperability. kehto/web cce65053 createNip17DmAdapter
//! published this gift at Unix time 1790337600, with test secrets [1;32]
//! and [2;32]. The expected history is the recipient web adapter's output.
use kehto_nip::NostrEvent;
use kehto_runtime::{ApprovalSignal, ServiceHandler};
use kehto_services::*;
use nostr::{
    event::{Event, FinalizeEvent, Kind, Tag, UnsignedEvent},
    key::{Keys, SecretKey},
    nips::nip59::{GiftWrapBuilder, UnwrappedGift},
    types::Timestamp,
};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};

const A: &str = "1b84c5567b126440995d3ed5aaba0565d71e1834604819ff9c17f5e9d5dd078f";
const B: &str = "4d4b6cd1361032ca9bd2aeb9d900aa4d45d9ead80ac9423374c451a7254d0766";
const RELAY: &str = "wss://relay.example";
const WRAP: &str = r#"{"kind":1059,"content":"AnQccjnPRTph8ZuZZVpw6ZHQpnJ9oGVC6dePl14jn2e2RKQMdrK9knbD3PjEDFiuOC9i3tsVAanCGxMJAP5SnMxhZFwK+/Y62iiJjAyACOY9Vh/8O4liTg6X4vMcBVBK+vaRTK00v0WJtCtM0fxwIzHH32xZlb8sAS18oUJvbGwmQI9ATiD3MPsfBDS34iED9UwHUnXJU94xr4KxZHitnZxkjCdwdrj8LT/36k5vC4up3v5rqapZsAlBDJCWuNoxp89JMPIL9VGZgUVM/JM41VKeEOUIYYz1fr2Z8Mx2/AlNX8lVraO71WyfbHTh2VopVUzJQZGzzXl6hW2iPnG7nShOb2jL2vUInf1MKMYE098+wnb/bREcAoznUa3Zg/5ABB9qO2NgLqoeejSP+5JUGT69tIfdCbmQUEA/FrkqPKkrOr+MNaL+ZsuVIEKjVixBxfSw8s/nFsENv8MSbQiknLdyYVyMrrgQJwmIM8vb1vHqUNKeVebFnJtbLUmwDE2jM8EmVnEpJsS16GT/MwBq94WR9fIMrHQtgGA0eE0FB4kOWRgLL3/W/wpBpuqNIlr+9XgUn+W/dzee7qWVg+cGObZztvn5DbLC9Ewr3kGs+09tVa1M87PYhF0NhKB5O36PLz18Ob9jS18RIPx6aaZaV+z4lRIeXutXd4xqTPvDNih9Dx1XSBK/JyIIWqDI8sTSPNYm5ZLqdxLqTbV1lidqY6KexEf3MW824tAXKz7V8z8hmHaukFsRFgYbiGs1l/YnmOnRG70LzH2yFr3Ry/7k/3DmK13R/oCKqTP7dRw9+SihkRsWbFlPh+b1m4AhPdLdexnX4BV9PQQ7B7wV4fcjWBsGPWfmNiGUG3VF8hJRgy/PCHQm3A6L/2ioonDjz/uzZU6L2al8pMZAs3/k6YBb9wDOrOIVZTR8RhSOZ9QQ1uQxMhZCRl03JbVddVB7A2Ms3Nlhq5Bur3hebIKO2INXAlwMIT+YLxTYrVwXbKgOT3gdErUzrSyaEQGuebKc5olCJ+8zirxQEPsSujjwmaKnJAbZPO/fZlOh3v0moGPd2IVTqRuu+rPSou3x8yXG3IX6NzzeUwH2bltr77BRrXPVHmVnpwZkP3vjkbIq5QLf4nq6dVVEwScxmAdBfH51q2lXhH1J7vIK+tKGY9uFdWGyDj0v3EfnYgrwqut76Y16gWMbPsLuaanJyT6Y43pJuFW5ErFivu8CCFY7ceejabEw8nMkc3TuNRnjX6bX94uBgR+e28NykEMOLMIxIiS9WgcZ04oF","created_at":1790236155,"tags":[["p","4d4b6cd1361032ca9bd2aeb9d900aa4d45d9ead80ac9423374c451a7254d0766"]],"pubkey":"c61570693618049af9d58eeb43b04aa76d3c08259990a0cd7d01281a1e687799","id":"334532b0da096c5ba6b7aad9eb5a8bf8d730cb55500ef63f9a283b9da9c58a70","sig":"a6cb8e25ba7885cc06b3f9d7a4f2a0e8eac333e333fe62b104aed2549559fd804f9fdb8caccd9566c4791acc548a07ec66612f9154e08328a1362076787a5478"}"#;

fn secret(n: u8) -> SecretKey {
    SecretKey::from_slice(&[n; 32]).unwrap()
}
fn conversation() -> String {
    format!("direct:{A},{B}")
}
fn fixture() -> NostrEvent {
    serde_json::from_str(WRAP).unwrap()
}
fn web() -> Value {
    let mut fixture: Value = serde_json::from_str(include_str!("social-web.json")).unwrap();
    fixture["nip17"].take()
}

fn from_web() -> DmMessage {
    serde_json::from_value(web()["page"]["messages"][0].take()).unwrap()
}
fn send_request(text: &str) -> DmSendRequest {
    DmSendRequest {
        conversation_id: None,
        recipients: vec![B.into(), B.into()],
        content: text.into(),
        client_message_id: None,
    }
}

#[derive(Default)]
struct Pool {
    events: Mutex<Vec<NostrEvent>>,
    callbacks: Mutex<Vec<DmRelayListener>>,
    stopped: Arc<AtomicUsize>,
    queries: AtomicUsize,
    offline: AtomicBool,
    retry: AtomicBool,
}

impl Pool {
    fn emit(&self, event: &NostrEvent) {
        for cb in self.callbacks.lock().unwrap().iter() {
            cb(DmRelayItem::Event(event.clone()));
        }
    }
}

impl DmRelayPool for Pool {
    fn select_relay_tier(&self, filters: &[Value]) -> Vec<String> {
        assert_eq!(filters[0]["kinds"], json!([1059]));
        vec![RELAY.into(), RELAY.into()]
    }
    fn is_available(&self) -> bool {
        !self.offline.load(Ordering::SeqCst)
    }
    fn subscribe(
        &self,
        filters: &[Value],
        cb: DmRelayListener,
        urls: &[String],
    ) -> DmResult<DmDetach> {
        assert_eq!(filters, &[json!({"kinds":[1059],"#p":[B]})]);
        assert_eq!(urls, [RELAY]);
        for event in self.events.lock().unwrap().iter() {
            cb(DmRelayItem::Event(event.clone()));
        }
        cb(DmRelayItem::Eose);
        self.callbacks.lock().unwrap().push(cb);
        let stopped = self.stopped.clone();
        Ok(DmDetach::new(move || {
            stopped.fetch_add(1, Ordering::SeqCst);
        }))
    }
    fn query(&self, filters: &[Value], urls: &[String]) -> DmResult<Vec<NostrEvent>> {
        assert_eq!(filters[0]["limit"], 1000);
        assert_eq!(urls, [RELAY]);
        self.queries.fetch_add(1, Ordering::SeqCst);
        if self.retry.swap(false, Ordering::SeqCst) {
            return Err("relay unavailable");
        }
        Ok(self.events.lock().unwrap().clone())
    }
    fn publish(&self, event: &NostrEvent, urls: &[String]) -> DmResult<()> {
        assert_eq!(urls, [RELAY]);
        self.events.lock().unwrap().push(event.clone());
        self.emit(event);
        Ok(())
    }
}

fn adapter(n: u8, pool: &Arc<Pool>) -> Nip17DmAdapter {
    create_nip17_dm_adapter(Nip17DmAdapterOptions::new(secret(n), pool.clone()))
}

#[test]
fn web_gift_normalizes_once_and_history_retries_after_failure() {
    let pool = Arc::new(Pool::default());
    let event = fixture();
    assert!(event.verify());
    let mut forged = event.clone();
    forged.content.push('0');
    let mut wrong = event.clone();
    wrong.tags[0][1] = A.into();
    let signer = Keys::new(secret(1));
    let recipient = Keys::new(secret(2)).public_key();
    let rumor = UnsignedEvent::new(
        signer.public_key(),
        Timestamp::from_secs(1790337600),
        Kind::TextNote,
        [Tag::public_key(recipient)],
        "public",
    );
    let other: Event = GiftWrapBuilder::new(recipient, rumor)
        .finalize(&signer)
        .unwrap();
    let other = serde_json::from_value(json!(other)).unwrap();
    pool.events
        .lock()
        .unwrap()
        .extend([event.clone(), forged, wrong, other, event]);
    pool.retry.store(true, Ordering::SeqCst);
    let mut bob = adapter(2, &pool);
    let reference = web();
    assert_eq!(json!(bob.status().unwrap()), reference["status"]);
    assert_eq!(
        bob.conversations(&Default::default()),
        Err("relay unavailable")
    );
    assert_eq!(
        json!(bob.conversations(&Default::default()).unwrap()),
        reference["conversations"]
    );
    let query = DmMessageQuery {
        conversation_id: conversation(),
        ..Default::default()
    };
    assert_eq!(json!(bob.messages(&query).unwrap()), reference["page"]);
    assert_eq!(pool.queries.load(Ordering::SeqCst), 2);
}

#[test]
fn live_nip17_has_encrypted_sender_copy_and_cancellable_receivers() {
    let pool = Arc::new(Pool::default());
    let mut alice = adapter(1, &pool);
    let mut options = Nip17DmAdapterOptions::new(secret(2), pool.clone());
    options.relays = vec![RELAY.into()];
    options.replay_capacity = 1;
    let mut bob = create_nip17_dm_adapter(options);
    let (tx, rx) = mpsc::channel();
    let request = DmSubscribeRequest {
        conversation_id: Some(conversation()),
    };
    let subscription = bob
        .subscribe(&request, Arc::new(move |m| tx.send(m).unwrap()))
        .unwrap();
    let wrong_thread = DmSubscribeRequest {
        conversation_id: Some("other".into()),
    };
    bob.subscribe(&wrong_thread, Arc::new(|_| panic!("wrong conversation")))
        .unwrap();
    let sent = alice
        .send(&send_request("A private hello"))
        .unwrap()
        .message;
    assert_eq!(sent.conversation_id, conversation());
    assert_eq!(sent.status, DmMessageStatus::Sent);
    let received = rx.try_recv().unwrap();
    assert_eq!(received.status, DmMessageStatus::Received);
    assert_eq!(received.content, sent.content);
    assert_eq!(received.sender_pubkey, A);
    let events = pool.events.lock().unwrap().clone();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].id, sent.id);
    for (n, event) in [1, 2].into_iter().zip(&events) {
        assert_eq!(event.kind, 1059);
        assert!(event.verify());
        assert!(!event.content.contains(&sent.content));
        let gift: Event = serde_json::from_value(json!(event)).unwrap();
        let decrypted = UnwrappedGift::from_gift_wrap(&Keys::new(secret(n)), &gift).unwrap();
        assert_eq!(decrypted.sender.to_hex(), A);
        assert_eq!(decrypted.rumor.kind, Kind::PrivateDirectMessage);
        assert_eq!(decrypted.rumor.content, sent.content);
    }
    pool.emit(&events[1]);
    assert!(rx.try_recv().is_err());
    let mut request = send_request("second");
    request.conversation_id = Some("custom-thread".into());
    request.client_message_id = Some("m1".into());
    assert_eq!(alice.send(&request).unwrap().message.id, "m1");
    assert_eq!(rx.try_recv().unwrap().content, "second");
    assert!(bob.unsubscribe(&subscription.subscription_id).unwrap().ok);
    assert!(!bob.unsubscribe(&subscription.subscription_id).unwrap().ok);
    pool.emit(&fixture());
    assert!(rx.try_recv().is_err());
    bob.close();
    assert_eq!(pool.stopped.load(Ordering::SeqCst), 2);
}

#[test]
fn self_addressed_notes_keep_the_archive_and_deliver_one_live_rumor() {
    let capture = web()["self"].take();
    let request = serde_json::from_value(capture["request"].clone()).unwrap();
    let pool = Arc::new(Pool::default());
    let mut bob = adapter(2, &pool);
    let (tx, rx) = mpsc::channel();
    bob.subscribe(&Default::default(), Arc::new(move |m| tx.send(m).unwrap()))
        .unwrap();
    let sent = bob.send(&request).unwrap();
    assert_eq!(sent.message.conversation_id, capture["conversationId"]);
    let events = pool.events.lock().unwrap();
    let owners: Vec<_> = events.iter().map(|e| &e.tags[0][1]).collect();
    assert_eq!(json!(owners), capture["owners"]);
    assert_ne!(events[0].id, events[1].id);
    assert_eq!(rx.try_recv().unwrap().content, sent.message.content);
    assert!(rx.try_recv().is_err());
}

#[test]
fn invalid_cancelled_unavailable_and_refused_sends_never_publish() {
    let pool = Arc::new(Pool::default());
    let mut alice = adapter(1, &pool);
    for key in ["no", &B.to_uppercase()] {
        let mut req = send_request("msg");
        req.recipients = vec![key.to_string()];
        assert_eq!(alice.send(&req), Err("invalid recipient"));
    }
    assert_eq!(alice.send(&send_request("")), Err("content required"));
    let req = send_request("do not send");
    let cancel = ApprovalSignal::default();
    cancel.cancel();
    assert_eq!(alice.send_with_relays(&req, &[], &cancel), Err("cancelled"));
    assert_eq!(
        alice.messages_with_relays(&Default::default(), &[], &cancel),
        Err("cancelled")
    );
    let mut options = Nip17DmAdapterOptions::new(secret(1), pool.clone());
    options.authorize_send = Some(Box::new(|_| false));
    assert_eq!(
        create_nip17_dm_adapter(options).send(&req),
        Err("forbidden")
    );
    pool.offline.store(true, Ordering::SeqCst);
    assert!(!alice.status().unwrap().available);
    assert_eq!(alice.send(&req), Err("relay unavailable"));
    assert_eq!(
        alice.subscribe(&Default::default(), Arc::new(|_| {})),
        Err("relay unavailable")
    );
    assert!(pool.events.lock().unwrap().is_empty());
}

#[test]
fn web_synchronous_subscription_ack_precedes_notifications() {
    let pool = Arc::new(Pool::default());
    pool.events.lock().unwrap().push(fixture());
    let mut handler = create_dm_service(DmServiceOptions::new(adapter(2, &pool)));
    let mut delivery = web()["delivery"].take();
    let mut messages = vec![];
    handler.handle_message("w", &delivery["request"], &mut |m| messages.push(m));
    let id = messages[0]["subscriptionId"].as_str().unwrap();
    assert!(id.starts_with("dm-nip17-"));
    // Both counters are process-local. Only their correlation is observable.
    let replies = delivery["replies"].as_array_mut().unwrap();
    let original = replies[0]["subscriptionId"].clone();
    assert_eq!(original, "dm-nip17-1");
    assert_eq!(replies.len(), 2);
    for expected in replies.iter_mut() {
        assert_eq!(expected["subscriptionId"], original);
        expected["subscriptionId"] = id.into();
    }
    assert_eq!(&messages, replies);
    handler.on_window_destroyed("w");
    assert_eq!(pool.stopped.load(Ordering::SeqCst), 1);
}

#[test]
fn memory_store_sorts_merges_and_pages_threads_without_mutating_previous_snapshots() {
    let store = DmMemoryStore::default();
    let participants = [B.into(), A.into(), B.into()];
    assert_eq!(store.conversation_id_for(&participants), conversation());
    let mut item = from_web();
    store.upsert_message(item.clone(), &participants);
    item.id = "earlier".into();
    item.created_at -= 1;
    store.upsert_message(item.clone(), &participants);
    let mut query = DmMessageQuery {
        conversation_id: conversation(),
        cursor: Some("bad".into()),
        limit: Some(1),
    };
    let snapshot = store.messages(&query);
    assert_eq!(snapshot.messages, std::slice::from_ref(&item));
    assert_eq!(snapshot.cursor.as_deref(), Some("1"));
    query.cursor = snapshot.cursor.clone();
    assert_eq!(store.messages(&query).messages, [from_web()]);
    item.status = DmMessageStatus::Delivered;
    store.upsert_message(item.clone(), &participants);
    assert_eq!(snapshot.messages[0].status, DmMessageStatus::Received);
    item.conversation_id = "group:team".into();
    item.created_at += 10;
    store.upsert_message(item, &participants);
    let first = store.conversations(&DmConversationQuery {
        cursor: None,
        limit: Some(1),
    });
    assert_eq!(first.conversations[0].kind, DmConversationKind::Group);
    let second = store.conversations(&DmConversationQuery {
        cursor: first.cursor,
        limit: None,
    });
    assert_eq!(second.conversations[0].unread, 1);
    assert_eq!(second.conversations[0].participants.len(), 2);
    assert_eq!(second.conversations[0].kind, DmConversationKind::Direct);
    assert_eq!(store.messages(&Default::default()), Default::default());
}
