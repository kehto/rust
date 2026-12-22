//! Signed-event relay fixtures for host-managed DM protocols.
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
