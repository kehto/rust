#![doc = include_str!("../README.md")]

mod intent;

pub use intent::*;

pub mod placement;
pub use placement::*;

pub mod projection;
pub use projection::*;

pub mod approval;
pub use approval::*;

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
pub use kehto_runtime::flow::*;
pub use kehto_runtime::{
    ALL_CAPABILITIES, AclCheckEvent, AclCheckHook, AclCheckIdentity, AclChecker,
    AclStateContainer as AclStore, DefaultPolicy, EnforceConfig, EnforceResult, Identity,
    IdentityResolver, NapEnforceConfig, create_enforce_gate, create_enforce_gate_with,
    create_nap_enforce_gate, create_nap_enforce_gate_with, format_denial_reason,
};
pub use kehto_runtime::{
    ApprovalAnswer, ApprovalCancellation, ApprovalFailure, ApprovalListener, ApprovalPrompt,
    ApprovalSignal, ConsentHandler, ConsentRequest, FirewallEvent, PermissionAdapter,
    PermissionAdmission, PermissionAdmissionRequest, PermissionLifetime, PermissionPersistence,
    PermissionPrincipal, PermissionRateEvent, PermissionStorageFailure, RuntimePermissions,
    TemporalDecision, TemporalObservation, TemporalPolicy,
};
pub use kehto_runtime::{
    ManifestCache, ManifestCacheEntry, MemoryStorage, NappletMessage, PendingUpdate,
    PendingUpdateAction, PendingUpdateNotifier, Runtime, RuntimeAdapter as ShellAdapter,
    SessionEntry, SessionRegistry, SessionToken, StatePersistence as StorageLike,
};
pub use kehto_runtime::{
    RelayOperationPlan, RelayPlanPoller, RelayPlanningServiceHandler, ServiceDescriptor,
    ServiceEndpoint, ServiceHandler, ServiceRegistry, ServiceRuntimeContext,
    is_relay_planning_service_handler,
};
