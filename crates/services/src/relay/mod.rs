//! Host-owned relay, event count and NIP-65 outbox services.
//!
//! The runtime owns the identity, grants, signing and decryption boundary for
//! NAP-RELAY. The service receives approved destinations and signed events.
//! NAP-OUTBOX has its own planning and signing hooks. None of these services
//! grants an applet a raw socket or fetches URLs in event content.
//!
//! ## Choose the host adapter
//!
//! - [`create_relay_pool_service`] delegates NAP-RELAY to a native relay pool.
//!   [`create_coordinated_relay`] also serves local events and caches arrivals.
//!   An explicit relay selects that URL alone. It bypasses the unscoped cache.
//! - [`create_count_service`] asks a provider to count matching events. The
//!   result carries no event payloads, even when the provider uses a local index.
//! - [`create_outbox_service`] selects a read router per source and keeps signing
//!   on the main router. [`create_relay_pool_outbox_router`] uses NIP-65 lists
//!   and checks event IDs and signatures before delivery or publication.
//!
//! ## Planning and callbacks
//!
//! Both relay factories expose planning and execution together through
//! [`kehto_runtime::ServiceHandler::relay_planner`]. A wrapper must forward
//! this method to keep both operations available. Planning uses a shell-owned index and
//! must never open an applet-selected URL. The runtime checks the resulting
//! destinations before it signs a publish or starts a subscription.
//! Execute only the approved plan and carry its cancellation signal through
//! each callback. Transports still check DNS and the connected address.
//!
//! Provider callbacks can run on a worker. Release provider locks before
//! calling them. A configured [`kehto_runtime::RuntimeAdapter::on_deliveries_pending`]
//! callback schedules [`kehto_runtime::Runtime::poll`]. Hosts should also poll
//! at deadlines when a silent relay might time out.
//!
//! ```
//! use kehto_runtime::Runtime;
//! use kehto_services::{CountRequest, CountResult, RelayReply, create_count_service};
//! use serde_json::Value;
//!
//! fn local_counts(
//!     runtime: &mut Runtime,
//!     mut enqueue: impl FnMut(Vec<Value>, RelayReply<CountResult>) + Send + 'static,
//! ) {
//!     let service = create_count_service(move |request: &CountRequest<'_>| {
//!         let (reply, task) = request.pending();
//!         enqueue(request.filters.to_owned(), reply);
//!         Ok(task)
//!     });
//!     runtime.register_service("count", service);
//! }
//! ```

mod budget;
mod count;
mod delivery;
mod discovery;
mod outbox;
mod outbox_types;
mod outbox_wire;
mod policy;
mod pool;
mod readers;
mod router;

pub use budget::*;
pub use count::*;
pub use delivery::*;
pub use outbox::*;
pub use outbox_types::*;
pub use policy::{default_relay_allowed, parse_relay_url, relay_origin};
pub use pool::*;
pub use router::*;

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
