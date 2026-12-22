//! Pure, scoped approval policy for Kehto hosts.
//!
//! The host supplies verified identity, request tokens and policy. This crate
//! opens no connections and performs no I/O. Use the runtime to connect its
//! decisions to prompts, session teardown and service execution.

mod error;
mod scopes;
mod types;

pub use error::PermissionError;
pub use scopes::{normalize_permission_scope, normalize_requirement};
pub use types::*;

mod decision;
mod grants;
pub use decision::{PermissionConsumeResult, consume_permission_grants, evaluate_permissions};
pub use grants::*;
