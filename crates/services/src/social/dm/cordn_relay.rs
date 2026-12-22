use super::service::check;
use super::transport::{fetch, select, sign, subscribe_verified};
use super::{DmDetach, DmRelayOperation, DmRelayPool, DmResult};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use kehto_nip::NostrEvent;
use kehto_runtime::ApprovalSignal;
use nostr::{
    key::{Keys, SecretKey},
    types::Timestamp,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

/// An opaque authenticated group payload, encoded by the host.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct CordnCodecResult {
    /// Exact routing group.
    pub gid: String,
    /// Base64-encoded protected message.
    pub msg_64: String,
}

/// A coordinator record. Authenticating the inner sender belongs to the codec.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct CordnGroupMessage {
    /// Monotonic coordinator cursor.
    pub cursor: u64,
    /// Group identifier.
    pub gid: String,
    /// Protected message bytes in base64.
    pub msg_64: String,
    /// Coordinator timestamp in Unix seconds.
    pub at: u64,
}

/// Callback for new coordinator records.
pub type CordnGroupListener = Arc<dyn Fn(CordnGroupMessage) + Send + Sync>;
/// Dropping the handle aborts the coordinator's stream.
pub type CordnCoordinatorSubscription = DmDetach;

/// Structural boundary to a Cordn coordinator. Implementations retain authority
/// over membership and return only records the current account may read.
pub trait CordnCoordinatorClient: Send {
    /// Return the destination plan without contacting the network.
    fn plan_relays(&self, operation: DmRelayOperation) -> Vec<String>;
    /// Post a protected message and return its assigned cursor.
    fn post_group_message(
        &mut self,
        input: &CordnCodecResult,
        urls: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<CordnGroupMessage>;
    /// Read stored records newer than the exclusive cursor.
    fn fetch_group_messages(
        &mut self,
        gid: &str,
        after: u64,
        urls: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<Vec<CordnGroupMessage>>;
    /// Receive authenticated records after the exclusive cursor.
    fn subscribe_group_messages(
        &mut self,
        gid: &str,
        after: u64,
        listener: CordnGroupListener,
        urls: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<CordnCoordinatorSubscription>;
    /// Release resources owned by the coordinator.
    fn close(&mut self) {}
}

/// Configuration for the relay-backed Cordn group record transport.
pub struct CordnRelayCoordinatorOptions {
    /// Relay pool for already encrypted records.
    pub relay_pool: Arc<dyn DmRelayPool>,
    /// Key for outer signed records. This is separate from group encryption.
    pub owner_secret_key: SecretKey,
    /// Fixed destinations. Empty selects the host relay tier.
    pub relays: Vec<String>,
    /// Signed relay record kind. Defaults to 30383.
    pub kind: u16,
    /// History fetch bound. Defaults to 500 ms.
    pub fetch_timeout: Duration,
}

impl CordnRelayCoordinatorOptions {
    /// Use the web relay kind and the host's default routing tier.
    pub fn new(relay_pool: Arc<dyn DmRelayPool>, owner_secret_key: SecretKey) -> Self {
        Self {
            relay_pool,
            owner_secret_key,
            relays: vec![],
            kind: 30383,
            fetch_timeout: Duration::from_millis(500),
        }
    }
}

/// A relay-backed coordinator. The outer Nostr event authenticates the record
/// publisher. A host-supplied message codec authenticates each group member.
pub struct CordnRelayCoordinatorClient {
    pool: Arc<dyn DmRelayPool>,
    keys: Keys,
    relays: Vec<String>,
    kind: u16,
    timeout: Duration,
    cursors: BTreeMap<String, u64>,
}

/// Build a signed-record transport for a single coordinating writer. Group
/// message confidentiality must already be provided by the host's codec.
pub fn create_cordn_relay_coordinator_client(
    options: CordnRelayCoordinatorOptions,
) -> CordnRelayCoordinatorClient {
    CordnRelayCoordinatorClient {
        pool: options.relay_pool,
        keys: Keys::new(options.owner_secret_key),
        relays: options.relays,
        kind: options.kind,
        timeout: options.fetch_timeout,
        cursors: Default::default(),
    }
}

fn parse(
    event: &NostrEvent,
    kind: u16,
    coordinator: &str,
    gid: &str,
    after: u64,
) -> Option<CordnGroupMessage> {
    if event.pubkey != coordinator
        || event.kind != kind
        || !event
            .tags
            .iter()
            .any(|tag| matches!(tag.as_slice(),[key,value,..] if key=="g" && value==gid))
    {
        return None;
    }
    let group: CordnGroupMessage = serde_json::from_str(&event.content).ok()?;
    (group.gid == gid && group.cursor > after).then_some(group)
}

impl CordnCoordinatorClient for CordnRelayCoordinatorClient {
    fn plan_relays(&self, _: DmRelayOperation) -> Vec<String> {
        select(
            self.pool.as_ref(),
            &self.relays,
            &json!({"kinds":[self.kind]}),
        )
    }

    fn post_group_message(
        &mut self,
        input: &CordnCodecResult,
        urls: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<CordnGroupMessage> {
        check(signal)?;
        if input.gid.is_empty() {
            return Err("group id required");
        }
        if input.msg_64.is_empty() || STANDARD.decode(&input.msg_64).is_err() {
            return Err("invalid message");
        }
        let current = self.cursors.entry(input.gid.clone()).or_default();
        let cursor = current.checked_add(1).ok_or("send failed")?;
        let row = CordnGroupMessage {
            cursor,
            gid: input.gid.clone(),
            msg_64: input.msg_64.clone(),
            at: Timestamp::now().as_secs(),
        };
        let tags = vec![
            vec!["g".into(), row.gid.clone()],
            vec!["p".into(), self.keys.public_key().to_hex()],
        ];
        let event = sign(&self.keys, self.kind, row.at, tags, json!(row).to_string())?;
        check(signal)?;
        self.pool.publish(&event, urls)?;
        *current = cursor;
        Ok(row)
    }

    fn fetch_group_messages(
        &mut self,
        gid: &str,
        after: u64,
        urls: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<Vec<CordnGroupMessage>> {
        check(signal)?;
        let coordinator = self.keys.public_key().to_hex();
        let filter = json!({"kinds":[self.kind],"authors":[coordinator],"#g":[gid]});
        let events = fetch(self.pool.as_ref(), &filter, urls, self.timeout)?;
        check(signal)?;
        let mut rows: Vec<_> = events
            .iter()
            .filter(|event| event.verify())
            .filter_map(|event| parse(event, self.kind, &coordinator, gid, after))
            .collect();
        rows.sort_by_key(|row| row.cursor);
        if let Some(last) = rows.last() {
            let current = self.cursors.entry(gid.into()).or_default();
            *current = (*current).max(last.cursor);
        }
        Ok(rows)
    }

    fn subscribe_group_messages(
        &mut self,
        gid: &str,
        after: u64,
        listener: CordnGroupListener,
        urls: &[String],
        signal: &ApprovalSignal,
    ) -> DmResult<CordnCoordinatorSubscription> {
        check(signal)?;
        let kind = self.kind;
        let coordinator = self.keys.public_key().to_hex();
        let filter = json!({"kinds":[kind],"authors":[coordinator],"#g":[gid]});
        let group = gid.to_owned();
        let gate = signal.clone();
        let callback = move |event: NostrEvent| {
            if !gate.aborted()
                && let Some(message) = parse(&event, kind, &coordinator, &group, after)
            {
                listener(message);
            }
        };
        subscribe_verified(self.pool.as_ref(), &filter, urls, callback)
    }
}
