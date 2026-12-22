//! Signed-event relay fixtures for host-managed DM protocols.
use base64::{Engine, engine::general_purpose::STANDARD};
use kehto_nip::NostrEvent;
use kehto_services::*;
use nostr::key::SecretKey;
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
    mpsc,
};
use std::time::Duration;

const RELAY: &str = "wss://relay.example";
const OWNER: &str = "1b84c5567b126440995d3ed5aaba0565d71e1834604819ff9c17f5e9d5dd078f";

#[derive(Default)]
struct Pool {
    events: Mutex<Vec<NostrEvent>>,
    listeners: Mutex<Vec<DmRelayListener>>,
    detached: Arc<AtomicUsize>,
}

impl Pool {
    fn emit(&self, event: &NostrEvent) {
        for cb in self.listeners.lock().unwrap().iter() {
            cb(DmRelayItem::Event(event.clone()));
        }
    }
}

impl DmRelayPool for Pool {
    fn subscribe(
        &self,
        filters: &[Value],
        callback: DmRelayListener,
        urls: &[String],
    ) -> DmResult<DmDetach> {
        assert_eq!(urls, [RELAY]);
        if filters[0]["offline"] == true {
            return Err("unavailable");
        }
        assert_eq!(filters.len(), 1);
        for event in self.events.lock().unwrap().iter() {
            callback(DmRelayItem::Event(event.clone()));
        }
        callback(DmRelayItem::Eose);
        self.listeners.lock().unwrap().push(callback);
        let detached = self.detached.clone();
        Ok(DmDetach::new(move || {
            detached.fetch_add(1, Ordering::SeqCst);
        }))
    }
    fn publish(&self, event: &NostrEvent, urls: &[String]) -> DmResult<()> {
        assert_eq!(urls, [RELAY]);
        assert!(event.verify());
        self.events.lock().unwrap().push(event.clone());
        self.emit(event);
        Ok(())
    }
    fn select_relay_tier(&self, filters: &[Value]) -> Vec<String> {
        assert_eq!(filters.len(), 1);
        vec![RELAY.into()]
    }
    fn is_available(&self) -> bool {
        true
    }
}

fn secret() -> SecretKey {
    SecretKey::from_slice(&[1; 32]).unwrap()
}

fn encrypted() -> NdrPublishEvent {
    NdrPublishEvent::Unsigned(NdrUnsignedEvent {
        content: "host ciphertext".into(),
        tags: vec![vec!["p".into(), OWNER.into()]],
        ..Default::default()
    })
}

#[test]
fn signed_ndr_relay_delivery_and_untrusted_inputs() {
    let pool = Arc::new(Pool::default());
    let transport = create_ndr_relay_transport(NdrRelayTransportOptions::new(pool.clone()));
    assert_eq!(
        transport.nostr_publish(encrypted()),
        Err("publishSecretKey required for unsigned NDR events")
    );
    let mut options = NdrRelayTransportOptions::new(pool.clone());
    options.publish_secret_key = Some(secret());
    options.relays = vec![RELAY.into()];
    let device = create_ndr_relay_transport(options);
    let bad = NdrPublishEvent::Unsigned(NdrUnsignedEvent {
        tags: vec![vec![]],
        ..Default::default()
    });
    assert_eq!(device.nostr_publish(bad), Err("invalid event"));
    assert_eq!(
        device.nostr_fetch(&json!({"offline":true})),
        Err("unavailable")
    );
    let signed = device.nostr_publish(encrypted()).unwrap();
    assert!(signed.verify());
    assert_eq!(signed.pubkey, OWNER);
    assert_eq!(signed.kind, 1060);
    let filter = json!({"kinds":[1060]});
    let (tx, rx) = mpsc::channel();
    let live = transport
        .nostr_subscribe(&filter, move |item| tx.send(item).unwrap())
        .unwrap();
    assert_eq!(rx.try_recv().unwrap(), signed);
    let mut forged = signed.clone();
    forged.content.push('0');
    pool.emit(&forged);
    assert!(rx.try_recv().is_err());
    assert_eq!(
        transport.nostr_publish(NdrPublishEvent::Signed(forged.clone())),
        Err("invalid event")
    );
    pool.events.lock().unwrap().push(forged);
    assert_eq!(
        transport.nostr_fetch(&filter).unwrap(),
        std::slice::from_ref(&signed)
    );
    assert_eq!(
        transport
            .nostr_publish(NdrPublishEvent::Signed(signed.clone()))
            .unwrap(),
        signed
    );
    assert_eq!(rx.try_recv().unwrap(), signed);
    live.unsubscribe();
    pool.emit(&signed);
    assert!(rx.try_recv().is_err());
    assert_eq!(pool.detached.load(Ordering::SeqCst), 2);
    let mut timeout = NdrRelayTransportOptions::new(pool.clone());
    timeout.fetch_timeout = Duration::ZERO;
    assert_eq!(
        create_ndr_relay_transport(timeout)
            .nostr_fetch(&filter)
            .unwrap()
            .len(),
        1
    );
    let mut nip17 = create_nip17_dm_adapter(Nip17DmAdapterOptions::new(secret(), pool.clone()));
    assert!(
        nip17
            .conversations(&Default::default())
            .unwrap()
            .conversations
            .is_empty()
    );
}
// The fixture codec binds the routing group to the encrypted payload and uses
// the account's own NIP-44 key for a single-member test group.
struct PrivateNotes;
impl CordnMessageCodec for PrivateNotes {
    fn encode_message(
        &self,
        req: &DmSendRequest,
        gid: &str,
        owner: &str,
    ) -> DmResult<CordnCodecResult> {
        let key = nostr::key::PublicKey::from_hex(owner).unwrap();
        let body = json!({"gid":gid,"content":req.content}).to_string();
        let msg_64 =
            nostr::nips::nip44::encrypt(&secret(), &key, body, Default::default()).unwrap();
        Ok(CordnCodecResult {
            gid: gid.into(),
            msg_64,
        })
    }
    fn decode_message(&self, row: &CordnGroupMessage, owner: &str) -> DmResult<DmMessage> {
        let key = nostr::key::PublicKey::from_hex(owner).unwrap();
        let clear = nostr::nips::nip44::decrypt(&secret(), &key, &row.msg_64)
            .map_err(|_| "invalid message")?;
        let body: Value = serde_json::from_str(&clear).map_err(|_| "invalid message")?;
        if body["gid"] != row.gid {
            return Err("invalid message");
        }
        Ok(DmMessage {
            id: format!("cordn:{}:{}", row.gid, row.cursor),
            conversation_id: format!("group:{}", row.gid),
            sender_pubkey: owner.into(),
            created_at: row.at,
            content: body["content"].as_str().unwrap().into(),
            status: DmMessageStatus::Sent,
        })
    }
}

fn client(pool: &Arc<Pool>) -> CordnRelayCoordinatorClient {
    create_cordn_relay_coordinator_client(CordnRelayCoordinatorOptions::new(pool.clone(), secret()))
}

fn group(pool: &Arc<Pool>) -> CordnDmAdapter {
    create_cordn_dm_adapter(CordnDmAdapterOptions {
        coordinator: Some(Box::new(client(pool))),
        owner_pubkey: Some(OWNER.into()),
        default_group_id: Some("journal".into()),
        codec: Some(Arc::new(PrivateNotes)),
        ..Default::default()
    })
    .unwrap()
}

fn entry(content: &str) -> DmSendRequest {
    DmSendRequest {
        content: content.into(),
        recipients: vec![OWNER.into()],
        conversation_id: None,
        client_message_id: None,
    }
}

#[test]
fn encrypted_cordn_history_and_live_events_have_strict_group_and_cursor_boundaries() {
    let pool = Arc::new(Pool::default());
    let mut writer = group(&pool);
    let status = writer.status().unwrap();
    assert_eq!(
        json!(status),
        json!({"available":true,"ownerPubkey":OWNER,"implementations":["cordn"],"capabilities":["send","receive","subscribe","history","contextvm"]})
    );
    for text in ["first secret", "second secret"] {
        let sent = writer.send(&entry(text)).unwrap();
        assert_eq!(sent.message.content, text);
        assert_eq!(sent.message.conversation_id, "group:journal");
    }
    let old = pool.events.lock().unwrap().clone();
    assert_eq!(old.len(), 2);
    assert_eq!(old[0].kind, 30383);
    assert_eq!(old[0].tags, [["g", "journal"], ["p", OWNER]]);
    let row: CordnGroupMessage = serde_json::from_str(&old[0].content).unwrap();
    let ciphertext = STANDARD.decode(&row.msg_64).unwrap();
    assert!(!String::from_utf8_lossy(&ciphertext).contains("first secret"));
    assert_eq!(
        PrivateNotes.decode_message(&row, OWNER).unwrap().content,
        "first secret"
    );
    let mut invalid = old[0].clone();
    invalid.content = "forged".into();
    pool.events
        .lock()
        .unwrap()
        .extend([old[0].clone(), invalid]);
    let other_opts =
        CordnRelayCoordinatorOptions::new(pool.clone(), SecretKey::from_slice(&[2; 32]).unwrap());
    let mut outside = create_cordn_relay_coordinator_client(other_opts);
    let approved = vec![RELAY.into()];
    let signal = kehto_runtime::ApprovalSignal::default();
    let input = CordnCodecResult {
        gid: "journal".into(),
        msg_64: "bm90LXByb3RlY3RlZA==".into(),
    };
    outside
        .post_group_message(&input, &approved, &signal)
        .unwrap();
    writer
        .send(&DmSendRequest {
            conversation_id: Some("group:other".into()),
            ..entry("other group")
        })
        .unwrap();
    let mut reader = group(&pool);
    let query = DmMessageQuery {
        conversation_id: "group:journal".into(),
        ..Default::default()
    };
    let history = reader.messages(&query).unwrap();
    assert_eq!(history.messages.len(), 2);
    assert_eq!(
        reader
            .conversations(&Default::default())
            .unwrap()
            .conversations
            .len(),
        1
    );
    let (tx, rx) = mpsc::channel();
    let sub = reader
        .subscribe(&Default::default(), Arc::new(move |m| tx.send(m).unwrap()))
        .unwrap();
    assert_eq!(rx.try_recv().unwrap().content, "first secret");
    assert_eq!(rx.try_recv().unwrap().content, "second secret");
    assert!(rx.try_recv().is_err());
    let next = reader.send(&entry("third secret")).unwrap().message;
    assert_eq!(next.id, "cordn:journal:3");
    assert_eq!(rx.try_recv().unwrap(), next);
    let replay = pool.events.lock().unwrap().last().unwrap().clone();
    pool.emit(&replay);
    assert!(rx.try_recv().is_err());
    assert!(reader.unsubscribe(&sub.subscription_id).unwrap().ok);
    writer.send(&entry("late")).unwrap();
    assert!(rx.try_recv().is_err());
    reader.close();
    assert!(!reader.status().unwrap().available);
    assert_eq!(reader.send(&entry("closed")), Err("unavailable"));
}

#[test]
fn coordinator_requires_authenticated_codec_and_valid_group_records() {
    let pool = Arc::new(Pool::default());
    assert!(matches!(
        create_cordn_dm_adapter(Default::default()),
        Err("exactly one client or coordinator is required")
    ));
    for (owner, error) in [
        (None, "not signed in"),
        (Some(OWNER.to_string()), "encrypted group codec required"),
    ] {
        let options = CordnDmAdapterOptions {
            coordinator: Some(Box::new(client(&pool))),
            owner_pubkey: owner,
            ..Default::default()
        };
        assert!(matches!(create_cordn_dm_adapter(options),Err(actual) if actual==error));
    }
    assert!(pool.events.lock().unwrap().is_empty());
    let mut coordinator = client(&pool);
    let signal = kehto_runtime::ApprovalSignal::default();
    let urls = coordinator.plan_relays(DmRelayOperation::Send);
    for (gid, body, error) in [
        ("", "hello", "group id required"),
        ("g", "%%%", "invalid message"),
    ] {
        let input = CordnCodecResult {
            gid: gid.into(),
            msg_64: body.into(),
        };
        assert_eq!(
            coordinator.post_group_message(&input, &urls, &signal),
            Err(error)
        );
    }
    // A valid signed envelope containing the web coordinator's default
    // base64 JSON must never be treated as an authenticated private message.
    let plaintext = json!({
        "gid": "journal", "pubkey": OWNER, "created_at": 1790337600,
        "kind": 9, "tags": [], "content": "not protected"
    });
    let input = CordnCodecResult {
        gid: "journal".into(),
        msg_64: STANDARD.encode(plaintext.to_string()),
    };
    coordinator
        .post_group_message(&input, &urls, &signal)
        .unwrap();
    let mut reader = group(&pool);
    let history = reader
        .messages(&DmMessageQuery {
            conversation_id: "group:journal".into(),
            ..Default::default()
        })
        .unwrap();
    assert!(history.messages.is_empty());
    reader
        .subscribe(
            &Default::default(),
            Arc::new(|_| panic!("unauthenticated payload")),
        )
        .unwrap();
    signal.cancel();
    assert_eq!(
        coordinator.fetch_group_messages("journal", 0, &urls, &signal),
        Err("cancelled")
    );
}
