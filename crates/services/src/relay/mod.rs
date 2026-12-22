//! Host-owned relay, event count and NIP-65 outbox services.
//!
//! The runtime owns the identity, grants, signing and decryption boundary for
//! NAP-RELAY. The service receives approved destinations and signed events.
//! NAP-OUTBOX has its own planning and signing hooks. None of these services
//! grants an applet a raw socket or fetches URLs in event content.

mod policy;

pub use policy::{default_relay_allowed, parse_relay_url, relay_origin};

mod budget;
pub use budget::*;

mod delivery;
pub use delivery::*;

mod pool;
pub use pool::*;
