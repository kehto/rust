//! Relay mediation for NAP-RELAY (napplet/naps#2 at `9f30b35`).
//!
//! Most hosts set [`crate::RuntimeAdapter::relay`] and call [`crate::Runtime::poll`]
//! from their event loop. The runtime binds requests to the authenticated
//! document and checks domain access and ACLs before dispatch.
//!
//! Register a planned relay [service](crate::ServiceHandler) or provide a
//! [`RelayPoolAdapter`]. Both routes use the approved destination snapshot.
//! A scoped subscription bypasses shared relay selection and local replay.
//! Network hints require [`crate::RuntimePermissions`] and approval for
//! each WebSocket origin. The host still checks destination and DNS policy.
//!
//! The signing provider owns keys, encryption and decryption. Set
//! [`RelayOptions::is_encrypted`] for any additional encrypted event kinds the
//! host recognizes. A decryption failure suppresses the event. Resource
//! sidecars stay off until the host supplies [`RelayOptions::allow_resource`].
//!
//! # Local subscriptions
//!
//! This example uses the standalone handler after the host has verified the
//! source and granted read access. Shell events never require a relay pool.
//!
//! ```
//! use kehto_runtime::RelayHandler;
//! use serde_json::json;
//!
//! let mut relay = RelayHandler::default();
//! let request = json!({
//!     "type":"relay.subscribe", "id":"a1", "subId":"status",
//!     "filters":[{"kinds":[29000],"#t":["sync"]}]
//! });
//! let mut replies = Vec::new();
//! relay.handle_message("reader", &request, None, &mut |m| replies.push(m));
//! assert_eq!(replies[0], json!({"type":"relay.eose","subId":"status"}));
//!
//! let deliveries = relay.inject_event("sync", json!({"state":"ready"}));
//! assert_eq!(deliveries[0].0, "reader");
//! assert_eq!(deliveries[0].1["result"]["event"]["kind"], 29000);
//! relay.destroy_window("reader");
//! assert!(relay.inject_event("sync", json!({})).is_empty());
//! ```
//!
//! Standalone hosts call [`RelayHandler::poll_with_permissions`] with the same
//! authority used during dispatch. Forward service callbacks through
//! [`RelayHandler::receive`] only while the original endpoint remains current.
//! Queries collect through end of stored events or a 15-second deadline.
//! [`RelayOptions::max_query_events`] and [`RelayOptions::max_recent_event_ids`]
//! bound query results and live deduplication separately.

mod buffer;
mod deferred;
mod failure;
mod handler;
mod lifecycle;
mod plan;
mod publish;
mod read;
mod result;
mod transport;

pub use buffer::*;
pub use failure::*;
pub use handler::*;
pub use plan::relay_requirements;
pub use result::*;
pub use transport::*;
