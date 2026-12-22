//! Relay mediation for NAP-RELAY (napplet/naps#2 at `9f30b35`).
//!
//! A host may register a planned relay service or supply a [`RelayPoolAdapter`].
//! Both routes use the same permission requirements and immutable destinations.
//! Call [`RelayHandler::poll`] on the host's event loop for asynchronous pool
//! deliveries, authorization cancellation and end-of-stored-events deadlines.

mod buffer;
mod result;

pub use buffer::*;
pub use result::*;
