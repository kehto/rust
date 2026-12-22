//! Migration support for the behavioral policies in `@kehto/rate-limit/legacy`.
//!
//! Use [`crate::create_rate_limiter`] and scoped runtime permissions for new
//! hosts. This module retains the old rule precedence, key formats and JSON
//! settings. Pure functions have no logging side effects. An integrating runtime
//! can warn once per instance at the point of use (`FW-RUNTIME-LEGACY-GATE-001`).
//!
//! ```
//! use kehto_rate_limit::legacy::*;
//! let config = set_policy(&default_config(), "chat", NappletPolicy::Ask);
//! let request = Observation {
//!     napplet: "chat".into(), op_class: "relay:write".into(), focused: true,
//!     now: 1_000.0, ..Default::default()
//! };
//! let decision = evaluate(&config, &create_state(), &request)?;
//! assert_eq!(decision.decision, Decision::Prompt);
//! assert!(decision.new_state.buckets.is_empty());
//! # Ok::<(), kehto_rate_limit::RateLimitError>(())
//! ```

mod config;
mod evaluate;
mod state;
mod types;

pub use config::*;
pub use evaluate::{evaluate, to_key};
pub use state::{FirewallPersistence, FirewallStateContainer, create_firewall_state};
pub use types::*;
