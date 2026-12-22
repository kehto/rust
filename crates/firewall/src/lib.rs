//! Pure, scoped approval policy for Kehto hosts.
//!
//! The host supplies verified identity, request tokens and policy. This crate
//! opens no connections and performs no I/O. Use the runtime to connect its
//! decisions to prompts, session teardown and service execution.

mod capacity;
mod decision;
mod error;
mod grants;
mod rules;
mod scopes;
mod storage;
mod types;

pub use capacity::{PermissionAdmitResult, admit_permission_grants};
pub use decision::{PermissionConsumeResult, consume_permission_grants, evaluate_permissions};
pub use error::PermissionError;
pub use grants::*;
pub use rules::*;
pub use scopes::{normalize_permission_scope, normalize_requirement};
pub use storage::{PermissionLoadResult, deserialize_permissions, serialize_permissions};
pub use types::*;
