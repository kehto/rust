//! Deterministic applet service fixtures for Kehto hosts.
//!
//! The accounts, events and service data are synthetic. They never require
//! a signing key, provider credentials or a network connection.

mod fixtures;
mod rng;

pub use fixtures::*;
pub use rng::*;
mod store;
pub use store::*;
mod domains;
mod environment;
mod handler;
pub use domains::*;
pub use environment::*;
pub use handler::*;
