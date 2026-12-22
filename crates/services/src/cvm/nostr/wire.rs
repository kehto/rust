use super::super::{CvmResult, CvmTransportError::*, mcp_message_form};
use ::nostr::prelude::{
    Event, EventBuilder, FinalizeEvent, Keys, Kind, Nip44, PublicKey, Tag, Timestamp,
};
use serde_json::Value;
use std::time::Duration;
use uuid::Uuid;

pub(super) fn wrap(
    client: &Keys,
    server: PublicKey,
    message: &Value,
    ephemeral: bool,
    negotiate: bool,
) -> CvmResult<Event> {
    let mut inner = EventBuilder::new(Kind::from(25910), message.to_string())
        .tag(Tag::public_key(server))
        .tag(Tag::custom("support_encryption", Vec::<String>::new()))
        .tag(Tag::custom(
            "support_oversized_transfer",
            Vec::<String>::new(),
        ))
        .tag(Tag::custom("support_open_stream", Vec::<String>::new()));
    if negotiate {
        inner = inner.tag(Tag::custom("payment_interaction", ["explicit_gating"]));
    }
    if ephemeral {
        inner = inner.tag(Tag::custom(
            "support_encryption_ephemeral",
            Vec::<String>::new(),
        ));
    }
    let inner = inner.finalize(client).map_err(|_| InvalidMessage)?;
    let wrap_keys = Keys::generate();
    let payload = wrap_keys
        .nip44_encrypt(&server, &inner.as_json())
        .map_err(|_| InvalidMessage)?;
    let mut outer = EventBuilder::new(Kind::from(if ephemeral { 21059 } else { 1059 }), payload)
        .tag(Tag::public_key(server));
    if !ephemeral {
        let jitter = Uuid::new_v4().as_u128() % 172_800;
        outer = outer.custom_created_at(Timestamp::now() - Duration::from_secs(jitter as u64));
    }
    outer.finalize(&wrap_keys).map_err(|_| InvalidMessage)
}

fn addressed(event: &Event, recipient: PublicKey) -> bool {
    let key = recipient.to_hex();
    event
        .tags
        .iter()
        .any(|tag| tag.kind() == "p" && tag.content() == Some(&key))
}

pub(super) struct Incoming {
    pub message: Value,
    pub reference: Option<String>,
    pub explicit_gating: bool,
}

pub(super) fn unwrap_event(client: &Keys, server: PublicKey, outer: &Event) -> Option<Incoming> {
    if !matches!(outer.kind.as_u16(), 1059 | 21059) || !addressed(outer, client.public_key()) {
        return None;
    }
    outer.verify().ok()?;
    let payload = client.nip44_decrypt(&outer.pubkey, &outer.content).ok()?;
    let inner = Event::from_json(payload).ok()?;
    if inner.kind.as_u16() != 25910
        || inner.pubkey != server
        || !addressed(&inner, client.public_key())
    {
        return None;
    }
    inner.verify().ok()?;
    let message: Value = serde_json::from_str(&inner.content).ok()?;
    mcp_message_form(&message)?;
    let event_id = inner
        .tags
        .iter()
        .find(|t| t.kind() == "e")
        .and_then(|t| t.content())
        .map(str::to_owned);
    let mut modes = inner
        .tags
        .iter()
        .filter(|t| t.kind() == "payment_interaction");
    let explicit_gating =
        modes.next().and_then(|t| t.content()) == Some("explicit_gating") && modes.next().is_none();
    Some(Incoming {
        message,
        reference: event_id,
        explicit_gating,
    })
}
