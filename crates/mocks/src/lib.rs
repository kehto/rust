//! Deterministic applet service fixtures for Kehto hosts.
//!
//! The accounts, events and service data are synthetic. They never require
//! a signing key, provider credentials or a network connection.

mod domains;
mod environment;
mod fixtures;
mod handler;
mod loopback;
mod names;
mod rng;
mod storage;
mod store;

pub use domains::*;
pub use environment::*;
pub use fixtures::*;
pub use handler::*;
pub use loopback::*;
pub use names::*;
pub use rng::*;
pub use storage::*;
pub use store::*;
