//! Relay mediation for NAP-RELAY (napplet/naps#2 at `9f30b35`).
//!
//! A host may register a planned relay service or supply a [`RelayPoolAdapter`].
//! Both routes use the same permission requirements and immutable destinations.
//! Call [`RelayHandler::poll`] on the host's event loop for asynchronous pool
//! deliveries, authorization cancellation and end-of-stored-events deadlines.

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
