//! Transport-independent Nostr applet runtime and service dispatch.

mod diagnostics;
mod replay;

pub use diagnostics::*;
pub use replay::*;

mod session;
pub use kehto_acl::{ALL_CAPABILITIES, DefaultPolicy, Identity, resolve_capabilities_nap};
pub use kehto_firewall::*;
pub use session::*;
pub mod relay;
pub use relay::*;
pub mod flow;
pub use flow::*;
pub mod inc;
pub use inc::*;
pub mod permissions;
pub use permissions::*;

/// Prefix used by older web hosts for grants synthesized from permission rules.
/// Inspect it only when migrating persisted records. New approvals consult
/// [`PermissionAdapter::default_decision`] without persisting a rule grant.
pub const DEFAULT_RULE_GRANT_PREFIX: &str = "rule:";

mod routing;
pub use routing::*;

mod service;
pub use service::*;
mod access;
mod persistence;
mod persistence_events;
pub use access::*;
pub use persistence::*;
pub use persistence_events::{PersistenceErrorObserver, PersistenceOperation, PersistenceStore};
mod manifest;
mod storage;
pub use manifest::*;
pub use storage::*;
mod attachments;
mod authorization;
mod count;
pub use count::is_valid_count_filter;
mod delivery;
pub use delivery::{Delivery, DeliveryLease};
mod dispatch;
mod legacy;
mod results;
mod runtime;
pub use dispatch::*;
pub use legacy::*;
pub use runtime::*;
