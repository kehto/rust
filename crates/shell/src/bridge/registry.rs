use crate::{OriginIdentity, ShellEnvironment};
use kehto_runtime::{Delivery, DeliveryLease, PermissionAdmission, SessionEntry, SessionToken};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Opaque identifier created once per prepared document. It cannot be
/// deserialized from applet data. Retain it in the trusted parent adapter.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct FrameId(uuid::Uuid);

/// One message for one document. Never deliver by reusable window ID alone.
/// Preserve this value until the last [`super::ShellBridge::can_deliver`]
/// check at the native transport.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FrameDelivery {
    /// Handle captured before the request was dispatched.
    pub frame_id: FrameId,
    /// NIP-5D envelope to pass to the parent projection's `send` method.
    pub message: Value,
    pub(super) token: SessionToken,
    pub(super) lease: Option<DeliveryLease>,
}

impl FrameDelivery {
    pub(super) fn from_runtime(frame_id: FrameId, reply: Delivery) -> Option<Self> {
        (!reply.is_revoked()).then(|| Self {
            frame_id,
            lease: Some(reply.lease()),
            token: reply.token,
            message: reply.message,
        })
    }

    /// True if the runtime withdrew the underlying grant or provider.
    /// The frame registration still needs a separate live check.
    pub fn is_revoked(&self) -> bool {
        self.lease.as_ref().is_some_and(DeliveryLease::is_revoked)
    }
}

pub(super) enum Phase {
    Prepared(Option<PermissionAdmission>),
    Bound(SessionToken),
}

pub(super) enum PendingRequest {
    Incoming(Value),
    Filtered(Value),
}

pub(super) struct Frame {
    pub window_id: String,
    pub instance_id: String,
    pub identity: OriginIdentity,
    pub grants: Vec<String>,
    pub environment: ShellEnvironment,
    pub intent_contracts: BTreeSet<String>,
    pub phase: Phase,
    pub init_sent: bool,
    pub waiting: VecDeque<PendingRequest>,
    pub deferred: VecDeque<Value>,
    pub outgoing: VecDeque<Delivery>,
}

impl Frame {
    pub fn session(&self) -> SessionEntry {
        let mut entry = SessionEntry::new(
            &self.window_id,
            &self.identity.d_tag,
            &self.identity.aggregate_hash,
        )
        .with_domains(self.environment.capabilities.domains.clone())
        .with_instance_id(&self.instance_id)
        .with_manifest_key(&self.identity.manifest_key);
        entry.origin = "null".into();
        entry.applet_type = "nip5d".into();
        entry
    }

    pub fn token(&self) -> Option<&SessionToken> {
        match &self.phase {
            Phase::Prepared(_) => None,
            Phase::Bound(token) => Some(token),
        }
    }
}

/// Read-only index of the documents managed by one shell bridge.
///
/// A record exists while the document awaits its first hello. Only
/// [`super::ShellBridge::is_bound`] confirms a live transport.
#[derive(Default)]
pub struct OriginRegistry {
    pub(super) frames: BTreeMap<FrameId, Frame>,
    windows: BTreeMap<String, FrameId>,
}

impl OriginRegistry {
    pub(super) fn insert(&mut self, frame: Frame) -> FrameId {
        let frame_id = FrameId(uuid::Uuid::new_v4());
        self.windows.insert(frame.window_id.clone(), frame_id);
        self.frames.insert(frame_id, frame);
        frame_id
    }

    pub(super) fn remove(&mut self, frame_id: FrameId) -> Option<Frame> {
        let frame = self.frames.remove(&frame_id)?;
        self.windows.remove(&frame.window_id);
        Some(frame)
    }

    /// Look up the current document for a trusted host slot.
    pub fn get_frame_id(&self, window_id: &str) -> Option<FrameId> {
        self.windows.get(window_id).copied()
    }

    /// Resolve a live or pending document to its host slot.
    pub fn get_window_id(&self, frame_id: FrameId) -> Option<&str> {
        self.frames.get(&frame_id).map(|f| f.window_id.as_str())
    }

    /// List prepared and bound window IDs in host slot order. Use this for
    /// the shell UI. Keep [`FrameId`] for source checks and asynchronous work.
    pub fn get_all_window_ids(&self) -> Vec<&str> {
        self.windows.keys().map(String::as_str).collect()
    }

    /// Has this document already claimed its port or been retired?
    ///
    /// Foreign handles are unusable here and count as spent. A fresh handle
    /// still requires [`super::ShellBridge::can_mount`] before a delayed mount.
    pub fn is_spent(&self, frame_id: FrameId) -> bool {
        !matches!(
            self.frames.get(&frame_id).map(|f| &f.phase),
            Some(Phase::Prepared(_))
        )
    }

    /// Retrieve the document's verified identity.
    pub fn get_identity(&self, frame_id: FrameId) -> Option<&OriginIdentity> {
        self.frames.get(&frame_id).map(|f| &f.identity)
    }

    /// Inspect the frozen host grants. This method cannot change them.
    pub fn get_environment(&self, frame_id: FrameId) -> Option<&ShellEnvironment> {
        self.frames.get(&frame_id).map(|f| &f.environment)
    }

    /// Return handles for all prepared and bound frames in host slot order.
    pub fn frame_ids(&self) -> impl Iterator<Item = FrameId> + '_ {
        self.windows.values().copied()
    }
}
