//! Host session vectors from kehto/web cce65053 createNdrDmAdapter.
use kehto_runtime::ApprovalSignal;
use kehto_services::*;
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
    mpsc,
};

const A: &str = "1b84c5567b126440995d3ed5aaba0565d71e1834604819ff9c17f5e9d5dd078f";
const B: &str = "4d4b6cd1361032ca9bd2aeb9d900aa4d45d9ead80ac9423374c451a7254d0766";

#[derive(Default, Clone)]
struct Device {
    unavailable: bool,
    callback: Arc<Mutex<Option<NdrSessionListener>>>,
    detached: Arc<AtomicUsize>,
}

impl Device {
    fn receive(&self, peer: &str, event: NdrRumorLike) {
        let callback = self.callback.lock().unwrap().clone().unwrap();
        callback(event, peer);
    }
}

impl NdrRuntimeLike for Device {
    fn send_message(
        &mut self,
        recipient: &str,
        content: &str,
        owner: &str,
        _: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<NdrRumorLike> {
        assert!(!signal.aborted());
        assert_eq!((recipient, owner), (B, A));
        Ok(NdrRumorLike {
            id: "ndr-rumor-1".into(),
            created_at: (content == "hello ndr").then_some(7),
            content: Some("encrypted elsewhere".into()),
            pubkey: None,
        })
    }
    fn on_session_event(&mut self, listener: NdrSessionListener) -> DmResult<DmDetach> {
        if self.unavailable {
            return Err("unavailable");
        }
        *self.callback.lock().unwrap() = Some(listener);
        let count = self.detached.clone();
        Ok(DmDetach::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        }))
    }
}

#[test]
fn authenticated_sessions_notify_only_the_selected_thread() {
    let missing = Device {
        unavailable: true,
        ..Default::default()
    };
    assert!(matches!(
        create_ndr_dm_adapter(NdrDmAdapterOptions::new(missing, A)),
        Err("unavailable")
    ));
    let device = Device::default();
    let mut adapter = create_ndr_dm_adapter(NdrDmAdapterOptions::new(device.clone(), A)).unwrap();
    let reference: Value = serde_json::from_str(include_str!("social-web.json")).unwrap();
    let expected = &reference["ndr"];
    assert_eq!(json!(adapter.status().unwrap()), expected["status"]);
    let direct = format!("direct:{A},{B}");
    let query = DmMessageQuery {
        conversation_id: direct.clone(),
        ..Default::default()
    };
    let (tx, rx) = mpsc::channel();
    let sub = adapter
        .subscribe(
            &DmSubscribeRequest {
                conversation_id: Some(direct.clone()),
            },
            Arc::new(move |m| tx.send(m).unwrap()),
        )
        .unwrap();
    adapter
        .subscribe(
            &DmSubscribeRequest {
                conversation_id: Some("other".into()),
            },
            Arc::new(|_| panic!("wrong thread")),
        )
        .unwrap();
    let mut send = DmSendRequest {
        recipients: vec![B.into()],
        conversation_id: None,
        content: "hello ndr".into(),
        client_message_id: None,
    };
    let sent = adapter.send(&send).unwrap();
    assert_eq!(json!(sent), expected["sent"]);
    assert_eq!(json!(adapter.messages(&query).unwrap()), expected["page"]);
    assert_eq!(
        json!(adapter.conversations(&Default::default()).unwrap()),
        expected["conversations"]
    );
    let event = NdrRumorLike {
        id: "ndr-rumor-2".into(),
        content: Some("back".into()),
        created_at: Some(8),
        pubkey: None,
    };
    device.receive("bad", event.clone());
    device.receive(B, event.clone());
    assert_eq!(rx.try_recv().unwrap().content, "back");
    assert!(rx.try_recv().is_err());
    assert_eq!(adapter.messages(&query).unwrap().messages.len(), 2);
    assert_eq!(
        adapter
            .conversations(&Default::default())
            .unwrap()
            .conversations[0]
            .unread,
        1
    );
    assert!(adapter.unsubscribe(&sub.subscription_id).unwrap().ok);
    assert!(!adapter.unsubscribe(&sub.subscription_id).unwrap().ok);
    device.receive(
        B,
        NdrRumorLike {
            id: "ndr-rumor-3".into(),
            ..Default::default()
        },
    );
    assert!(rx.try_recv().is_err());
    send.content = "second".into();
    send.client_message_id = Some("client".into());
    assert_eq!(adapter.send(&send).unwrap().message.id, "client");
    adapter.close();
    device.receive(B, event);
    assert!(!adapter.status().unwrap().available);
    assert_eq!(adapter.send(&send), Err("unavailable"));
    assert_eq!(
        adapter.subscribe(&Default::default(), Arc::new(|_| {})),
        Err("unavailable")
    );
    drop(adapter);
    assert_eq!(device.detached.load(Ordering::SeqCst), 1);
    assert!(matches!(
        create_ndr_dm_adapter(NdrDmAdapterOptions::new(device, "")),
        Err("not signed in")
    ));
}

#[test]
fn multiple_recipients_are_refused_before_any_peer_session_is_opened() {
    // The pinned web implementation only visits recipients[0]. A successful
    // Rust send acknowledges every recipient, so NDR must refuse this request.
    struct SinglePeer;
    impl NdrRuntimeLike for SinglePeer {
        fn setup_user(
            &mut self,
            _: &str,
            _: &str,
            _: &[String],
            _: &ApprovalSignal,
        ) -> DmResult<()> {
            panic!("a group request opened a peer session")
        }
        fn send_message(
            &mut self,
            _: &str,
            _: &str,
            _: &str,
            _: &[String],
            _: &ApprovalSignal,
        ) -> DmResult<NdrRumorLike> {
            panic!("a group request leaked to the first peer")
        }
        fn on_session_event(&mut self, _: NdrSessionListener) -> DmResult<DmDetach> {
            Ok(DmDetach::new(|| {}))
        }
    }
    let mut dm = create_ndr_dm_adapter(NdrDmAdapterOptions::new(SinglePeer, A)).unwrap();
    let request = DmSendRequest {
        recipients: vec![B.into(), A.into()],
        conversation_id: None,
        content: "private".into(),
        client_message_id: None,
    };
    assert_eq!(dm.send(&request), Err("unsupported"));
    assert!(
        dm.conversations(&Default::default())
            .unwrap()
            .conversations
            .is_empty()
    );
}
