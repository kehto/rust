//! Verified applet iframe and web projection for Kehto hosts.
//!
//! The shell owns the transition from a verified document to a live runtime session.
//! The caller picks the webview, native event loop and user interface.

mod intent;

pub use intent::*;

pub mod placement;
pub use placement::*;

pub mod projection;
pub use projection::*;

mod records;
pub use records::*;

mod environment;
pub use environment::*;

mod host;
pub use host::*;

mod bridge;
pub use bridge::*;

mod storage;
pub use storage::*;

// Keep the shell's host-facing contracts available at the same entry point
// as its factories. Their implementations stay in the owning crates.
pub use kehto_nip::{NostrEvent, VerifiedArtifact};
pub use kehto_runtime::{
    ALL_CAPABILITIES, AclStateContainer as AclStore, ApprovalAnswer, ApprovalCancellation,
    ApprovalFailure, ApprovalPrompt, ApprovalSignal, DefaultPolicy, EnforceResult, Identity,
    ManifestCache, ManifestCacheEntry, MemoryStorage, NappletMessage, PendingUpdate,
    PermissionAdapter, PermissionAdmission, PermissionAdmissionRequest, PermissionLifetime,
    PermissionPersistence, PermissionPrincipal, PermissionRateEvent, PermissionStorageFailure,
    Runtime, RuntimeAdapter as ShellAdapter, RuntimePermissions, ServiceDescriptor, ServiceHandler,
    ServiceRegistry, SessionEntry, SessionRegistry, StatePersistence as StorageLike,
    TemporalDecision, TemporalObservation, TemporalPolicy, create_enforce_gate,
    create_nap_enforce_gate, format_denial_reason,
};
