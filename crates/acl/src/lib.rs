//! Pure access control for Kehto hosts.
//!
//! Use verified manifest and artifact values as the identity. Mutations return
//! new snapshots, so an earlier decision can be reproduced without rolling back
//! the host. A blocked identity fails every check, even for bits it still owns.
//!
//! ```
//! use kehto_acl::{CAP_RELAY_READ, DefaultPolicy, Identity, block, check, create_state, grant};
//!
//! let chat = Identity::new("chat", "ff00");
//! let initial = create_state(DefaultPolicy::Restrictive);
//! let enabled = grant(&initial, &chat, CAP_RELAY_READ);
//! let suspended = block(&enabled, &chat);
//! assert!(!check(&initial, &chat, CAP_RELAY_READ));
//! assert!(check(&enabled, &chat, CAP_RELAY_READ));
//! assert!(!check(&suspended, &chat, CAP_RELAY_READ));
//! ```
//!
//! The default `json` feature adds web-compatible persistence. Disable default
//! features for a dependency-free core. The host owns storage and diagnostics.

pub mod capabilities;
mod migration;
#[cfg(feature = "json")]
mod persistence;
mod resolve;
mod state;

pub use capabilities::*;
pub use migration::*;
#[cfg(feature = "json")]
pub use persistence::*;
pub use resolve::{CapabilityResolution, NapMessage, resolve_capabilities_nap};
pub use state::*;
