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

use kehto_firewall::{PermissionCategory, PermissionRequirement, PermissionScope};

fn network_requirements(
    domain: &str,
    operation: &str,
    urls: &[String],
) -> Result<Vec<PermissionRequirement>, &'static str> {
    let mut requests = vec![PermissionRequirement::interface(domain)];
    requests.extend(
        relay_origins(urls)?
            .into_iter()
            .map(|origin| PermissionRequirement {
                category: PermissionCategory::Network,
                domain: domain.into(),
                operation: operation.into(),
                scope: PermissionScope::origin(origin),
            }),
    );
    Ok(requests)
}

mod count;
pub use count::*;

mod outbox_types;
pub use outbox_types::*;
mod router;
pub use router::*;
mod readers;

mod outbox;
mod outbox_wire;
pub use outbox::*;
mod discovery;
