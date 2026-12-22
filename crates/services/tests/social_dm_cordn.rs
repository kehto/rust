//! Client delegation follows kehto/web cce65053 createCordnDmAdapter.
use kehto_runtime::ApprovalSignal;
use kehto_services::*;
use serde_json::{Value, json};
use std::sync::Arc;

const OWNER: &str = "1b84c5567b126440995d3ed5aaba0565d71e1834604819ff9c17f5e9d5dd078f";
const PEER: &str = "4d4b6cd1361032ca9bd2aeb9d900aa4d45d9ead80ac9423374c451a7254d0766";

fn request() -> DmSendRequest {
    DmSendRequest {
        content: "hello cordn".into(),
        recipients: vec![PEER.into()],
        conversation_id: None,
        client_message_id: None,
    }
}

fn message() -> DmMessage {
    DmMessage {
        id: "cordn-1".into(),
        conversation_id: "group:g".into(),
        sender_pubkey: OWNER.into(),
        created_at: 1,
        content: "hello cordn".into(),
        status: DmMessageStatus::Sent,
    }
}

struct Client;
impl CordnDmClient for Client {
    fn status(&self) -> DmResult<DmStatus> {
        Ok(DmStatus {
            available: true,
            capabilities: vec!["group".into()],
            ..Default::default()
        })
    }
    fn conversations_with_relays(
        &mut self,
        _: &DmConversationQuery,
        _: &[String],
        _: &ApprovalSignal,
    ) -> DmResult<DmConversationPage> {
        Ok(Default::default())
    }
    fn messages_with_relays(
        &mut self,
        _: &DmMessageQuery,
        _: &[String],
        _: &ApprovalSignal,
    ) -> DmResult<DmMessagePage> {
        Ok(DmMessagePage {
            messages: vec![message()],
            cursor: None,
        })
    }
    fn send_with_relays(
        &mut self,
        req: &DmSendRequest,
        urls: &[String],
        _: &ApprovalSignal,
    ) -> DmResult<DmSendResult> {
        assert!(urls.is_empty());
        assert_eq!(req, &request());
        Ok(DmSendResult {
            ok: true,
            message: message(),
        })
    }
    fn subscribe_with_relays(
        &mut self,
        _: &DmSubscribeRequest,
        listener: DmListener,
        _: &[String],
        _: &ApprovalSignal,
    ) -> DmResult<DmSubscription> {
        listener(message());
        Ok(DmSubscription {
            subscription_id: "cordn-sub".into(),
        })
    }
    fn unsubscribe(&mut self, id: &str) -> DmResult<DmOk> {
        Ok(DmOk {
            ok: id == "cordn-sub",
        })
    }
    fn close(&mut self) {}
}

#[test]
fn normalized_client_preserves_owner_and_extends_status() {
    let mut dm = create_cordn_dm_adapter(CordnDmAdapterOptions {
        client: Some(Box::new(Client)),
        owner_pubkey: Some(OWNER.into()),
        ..Default::default()
    })
    .unwrap();
    let reference: Value = serde_json::from_str(include_str!("social-web.json")).unwrap();
    let expected = &reference["cordn"];
    assert_eq!(json!(dm.status().unwrap()), expected["status"]);
    let sent = dm.send(&request()).unwrap();
    assert_eq!(json!(sent), expected["sent"]);
    let query = DmMessageQuery {
        conversation_id: sent.message.conversation_id,
        ..Default::default()
    };
    assert_eq!(
        json!(dm.conversations(&Default::default()).unwrap()),
        expected["conversations"]
    );
    assert_eq!(json!(dm.messages(&query).unwrap()), expected["page"]);
    let subscription = dm
        .subscribe(&Default::default(), Arc::new(|m| assert_eq!(m, message())))
        .unwrap();
    assert!(dm.unsubscribe(&subscription.subscription_id).unwrap().ok);
    dm.close();
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    EncodingGroup,
    ReturnedGroup,
    Payload,
    Sender,
    Thread,
}

impl CordnMessageCodec for Fault {
    fn encode_message(&self, _: &DmSendRequest, gid: &str, _: &str) -> DmResult<CordnCodecResult> {
        assert_eq!(gid, PEER);
        Ok(CordnCodecResult {
            gid: if *self == Self::EncodingGroup {
                "wrong"
            } else {
                gid
            }
            .into(),
            msg_64: "b3BhcXVl".into(),
        })
    }
    fn decode_message(&self, row: &CordnGroupMessage, _: &str) -> DmResult<DmMessage> {
        Ok(DmMessage {
            conversation_id: if *self == Self::Thread {
                "other".into()
            } else {
                format!("group:{}", row.gid)
            },
            sender_pubkey: if *self == Self::Sender { PEER } else { OWNER }.into(),
            ..message()
        })
    }
}

impl CordnCoordinatorClient for Fault {
    fn plan_relays(&self, _: DmRelayOperation) -> Vec<String> {
        vec![]
    }
    fn post_group_message(
        &mut self,
        input: &CordnCodecResult,
        _: &[String],
        _: &ApprovalSignal,
    ) -> DmResult<CordnGroupMessage> {
        Ok(CordnGroupMessage {
            gid: if *self == Self::ReturnedGroup {
                "wrong".into()
            } else {
                input.gid.clone()
            },
            msg_64: if *self == Self::Payload {
                "changed".into()
            } else {
                input.msg_64.clone()
            },
            cursor: 1,
            at: 1,
        })
    }
    fn fetch_group_messages(
        &mut self,
        _: &str,
        _: u64,
        _: &[String],
        _: &ApprovalSignal,
    ) -> DmResult<Vec<CordnGroupMessage>> {
        Err("unavailable")
    }
    fn subscribe_group_messages(
        &mut self,
        _: &str,
        _: u64,
        _: CordnGroupListener,
        _: &[String],
        _: &ApprovalSignal,
    ) -> DmResult<CordnCoordinatorSubscription> {
        Err("unavailable")
    }
}

#[test]
fn refused_group_or_record_substitution_does_not_change_history() {
    for fault in [
        Fault::EncodingGroup,
        Fault::ReturnedGroup,
        Fault::Payload,
        Fault::Sender,
        Fault::Thread,
    ] {
        let options = CordnDmAdapterOptions {
            coordinator: Some(Box::new(fault)),
            codec: Some(Arc::new(fault)),
            owner_pubkey: Some(OWNER.into()),
            ..Default::default()
        };
        let mut dm = create_cordn_dm_adapter(options).unwrap();
        assert_eq!(dm.send(&request()), Err("invalid message"));
        assert!(
            dm.conversations(&Default::default())
                .unwrap()
                .conversations
                .is_empty()
        );
        let missing = DmSendRequest {
            conversation_id: Some("group:".into()),
            ..request()
        };
        assert_eq!(dm.send(&missing), Err("group id required"));
        assert_eq!(
            dm.subscribe(&Default::default(), Arc::new(|_| {})),
            Err("group id required")
        );
    }
}
