//! NAP-WEBRTC at napplet/naps#59, fb4dd6f0.
//!
//! The transport authenticates keys and negotiates delivery during signaling.
//! The applet cannot set the authenticated sender by changing its payload.

use super::encode_webrtc_bytes;
use super::session::{DeviceError, DeviceResult, Events};
use kehto_runtime::ApprovalSignal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};

/// Signaling target selected by the applet.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum WebrtcScope {
    /// Connect to exactly one signing key.
    Direct {
        /// Remote public key.
        pubkey: String,
    },
    /// Join a room through the host's signaling implementation.
    Room {
        /// Requested room.
        room: String,
        /// Optional allowlist of remote public keys.
        #[serde(skip_serializing_if = "Option::is_none")]
        peers: Option<Vec<String>>,
    },
}

impl WebrtcScope {
    pub(super) fn valid(&self) -> bool {
        match self {
            Self::Direct { pubkey } => !pubkey.is_empty(),
            Self::Room { room, peers } => {
                !room.is_empty() && peers.iter().flatten().all(|peer| !peer.is_empty())
            }
        }
    }

    fn accepts(&self, key: &str) -> bool {
        match self {
            Self::Direct { pubkey } => pubkey == key,
            Self::Room { peers, .. } => peers
                .as_ref()
                .is_none_or(|list| list.iter().any(|peer| peer == key)),
        }
    }
}

/// A request for a data session. No signaling credentials are accepted.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebrtcOpenRequest {
    /// Requested public peer or room.
    pub scope: WebrtcScope,
    /// Optional data channel label.
    pub channel: Option<String>,
    /// Optional application protocol label.
    pub protocol: Option<String>,
    /// Requested ordering. Omitted means ordered.
    pub ordered: Option<bool>,
    /// Retransmission limit. Omitted means reliable.
    pub max_retransmits: Option<u64>,
}

/// Connection state reported by a native transport.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WebrtcState {
    /// Negotiating.
    Connecting,
    /// Connected.
    Open,
    /// Session ended.
    Closed,
}

/// Public result supplied by the approved host opener. The service fills in
/// the scope from the same immutable request presented during planning.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebrtcSession {
    /// Public opaque session ID.
    pub id: String,
    /// Actual channel label.
    pub channel: String,
    /// Actual connection state.
    pub state: WebrtcState,
    /// Selected application protocol label.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol: Option<String>,
    /// Actual delivery ordering.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ordered: Option<bool>,
    /// Actual retransmission limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_retransmits: Option<u64>,
    /// Largest serialized JSON or binary message accepted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_payload_bytes: Option<usize>,
}

/// Effective settings for all current and future peers on one session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WebrtcDelivery {
    /// Whether data is delivered in order.
    pub ordered: bool,
    /// None means reliable. Zero disables retransmission.
    pub max_retransmits: Option<u64>,
}

impl From<&WebrtcSession> for WebrtcDelivery {
    fn from(session: &WebrtcSession) -> Self {
        Self {
            ordered: session.ordered.unwrap_or(true),
            max_retransmits: session.max_retransmits,
        }
    }
}

struct Peer {
    lease: Option<Arc<()>>,
    last_stats: Option<u64>,
}

struct Channel {
    scope: WebrtcScope,
    delivery: OnceLock<WebrtcDelivery>,
    peers: Mutex<BTreeMap<String, Peer>>,
}

/// A single approved session's host context. A clone can accompany the
/// native receive loop without exposing raw handles to the applet.
#[derive(Clone)]
pub struct WebrtcServiceContext {
    /// Registered source that requested the session.
    pub window_id: String,
    /// Check for cancellation before any delayed native work.
    pub signal: ApprovalSignal,
    pub(super) events: Events,
    channel: Arc<Channel>,
}

impl WebrtcServiceContext {
    pub(super) fn new(
        window: &str,
        signal: ApprovalSignal,
        events: Events,
        scope: WebrtcScope,
    ) -> Self {
        Self {
            window_id: window.into(),
            signal,
            events,
            channel: Arc::new(Channel {
                scope,
                delivery: OnceLock::new(),
                peers: Mutex::default(),
            }),
        }
    }

    pub(super) fn establish(&self, session: &WebrtcSession) {
        self.channel.delivery.get_or_init(|| session.into());
    }

    /// Whether this session can still receive events from the host.
    pub fn active(&self) -> bool {
        self.events.live()
    }

    /// Report a connection state, including early progress from the open hook.
    pub fn emit_state(&self, state: WebrtcState) -> bool {
        self.events.emit(json!({"type":"state","state":state}))
    }

    /// End this session. Use a public reason, stripped of signaling data.
    pub fn emit_closed(&self, reason: Option<&str>) -> bool {
        let mut event = json!({"type":"closed"});
        if let Some(reason) = reason {
            event["reason"] = json!(reason);
        }
        self.events.emit(event)
    }

    /// Bind an authenticated **signaling** key to this peer's receive loop.
    ///
    /// Call after the open result. Use only a key the host has verified
    /// through signaling. Peers outside the approved scope or with mismatched
    /// delivery settings are rejected. A new binding retires the old handle.
    pub fn bind_peer(&self, pubkey: &str, delivery: WebrtcDelivery) -> DeviceResult<WebrtcPeer> {
        if self.channel.delivery.get() != Some(&delivery)
            || !self.events.live()
            || !self.channel.scope.accepts(pubkey)
            || pubkey.len() != 64
            || !pubkey
                .bytes()
                .all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase())
        {
            return Err(DeviceError::PEER_UNAVAILABLE);
        }
        let lease = Arc::new(());
        let mut peers = self
            .channel
            .peers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let last_stats = peers.get(pubkey).and_then(|peer| peer.last_stats);
        peers.insert(
            pubkey.into(),
            Peer {
                lease: Some(lease.clone()),
                last_stats,
            },
        );
        Ok(WebrtcPeer {
            context: self.clone(),
            key: pubkey.into(),
            lease,
        })
    }
}

/// An authenticated input path for exactly one peer, scoped to one session.
/// Closed or replaced bindings never forward peer events.
#[derive(Clone)]
pub struct WebrtcPeer {
    context: WebrtcServiceContext,
    key: String,
    lease: Arc<()>,
}

impl WebrtcPeer {
    fn emit(&self, event: Value, time: Option<u64>) -> bool {
        let mut peers = self
            .context
            .channel
            .peers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(peer) = peers.get_mut(&self.key).filter(|p| {
            p.lease
                .as_ref()
                .is_some_and(|lease| Arc::ptr_eq(lease, &self.lease))
        }) else {
            return false;
        };
        if let Some(now) = time {
            if peer
                .last_stats
                .is_some_and(|last| now.saturating_sub(last) < 1_000)
            {
                return false;
            }
            peer.last_stats = Some(now);
            // Keep a departing peer's throttle through fast reconnects. Drop
            // expired records as the next reporting interval begins.
            peers.retain(|_, p| {
                p.lease.is_some()
                    || p.last_stats
                        .is_some_and(|last| now.saturating_sub(last) < 1_000)
            });
        } else if event["type"] == "peer" && event["state"] == "left" {
            if peer.last_stats.is_some() {
                peer.lease = None;
            } else {
                peers.remove(&self.key);
            }
        }
        self.context.events.emit(event)
    }

    /// Publish that an authenticated peer joined.
    pub fn joined(&self) -> bool {
        self.emit(
            json!({"type":"peer","pubkey":self.key,"state":"joined"}),
            None,
        )
    }

    /// Publish that the peer left and retire this binding.
    pub fn left(&self) -> bool {
        self.emit(
            json!({"type":"peer","pubkey":self.key,"state":"left"}),
            None,
        )
    }

    /// Deliver a JSON payload. Fields in the payload cannot alter the sender.
    pub fn message(&self, payload: Value) -> bool {
        self.emit(
            json!({"type":"message","from":self.key,"payload":payload}),
            None,
        )
    }

    /// Deliver exactly one native binary payload.
    pub fn bytes(&self, bytes: &[u8]) -> bool {
        self.emit(
            json!({"type":"bytes","from":self.key,"bytes":encode_webrtc_bytes(bytes)}),
            None,
        )
    }

    /// Publish optional round-trip time and packet loss. Use the host's
    /// monotonic clock. At most one sample per peer per second is forwarded.
    pub fn stats(&self, now_ms: u64, rtt_ms: Option<f64>, loss_ratio: Option<f64>) -> bool {
        let mut event = json!({"type":"stats"});
        if matches!(self.context.channel.scope, WebrtcScope::Room { .. }) {
            event["pubkey"] = json!(self.key);
        }
        if let Some(rtt) = rtt_ms {
            if !rtt.is_finite() || rtt < 0.0 {
                return false;
            }
            event["rttMs"] = json!(rtt);
        }
        if let Some(loss) = loss_ratio {
            if !(0.0..=1.0).contains(&loss) {
                return false;
            }
            event["lossRatio"] = json!(loss);
        }
        self.emit(event, Some(now_ms))
    }
}
