//! Ephemeral in-memory account. The NAP receiver only sees signed events.
//! Nothing in this probe publishes to a network transport.

use kehto_runtime::{RelayEncryption, RelaySigner};
use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, Nip44, PublicKey, Tag, Timestamp};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
struct Template {
    kind: u16,
    created_at: u64,
    tags: Vec<Tag>,
    content: String,
}

pub(super) struct ProbeAccount(pub(super) Keys);

fn signer_error(error: nostr::error::Error) -> String {
    error.to_string()
}

impl RelaySigner for ProbeAccount {
    fn sign_event(&mut self, _: &str, template: &Value) -> Result<Value, String> {
        let item: Template =
            serde_json::from_value(template.clone()).map_err(|error| error.to_string())?;
        let event = EventBuilder::new(Kind::from(item.kind), item.content)
            .tags(item.tags)
            .custom_created_at(Timestamp::from_secs(item.created_at))
            .finalize(&self.0)
            .map_err(signer_error)?;
        Ok(json!(event))
    }

    fn can_encrypt(&self, _: &str, scheme: RelayEncryption) -> bool {
        scheme == RelayEncryption::Nip44
    }

    fn encrypt(
        &mut self,
        window: &str,
        recipient: &str,
        scheme: RelayEncryption,
        plaintext: &str,
    ) -> Result<String, String> {
        if !self.can_encrypt(window, scheme) {
            return Err("The probe uses NIP-44 only".into());
        }
        let recipient = PublicKey::from_hex(recipient).map_err(signer_error)?;
        self.0
            .nip44_encrypt(&recipient, plaintext)
            .map_err(signer_error)
    }
}
