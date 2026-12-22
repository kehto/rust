#![doc = include_str!("../README.md")]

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
