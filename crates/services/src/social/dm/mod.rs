//! NAP-DM, napplet/naps #74 at 2c4e442.
//!
//! The applet receives normalized messages. Credentials, authenticated relay
//! events and private transport state remain with host-selected adapters.

mod cordn;
mod cordn_relay;
mod ndr;
mod ndr_transport;
mod nip17;
mod service;
mod store;
mod transport;
mod types;

pub use cordn::*;
pub use cordn_relay::*;
pub use ndr::*;
pub use ndr_transport::*;
pub use nip17::*;
pub use service::*;
pub use store::*;
pub use transport::*;
pub use types::*;

fn next_id(provider: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    format!("dm-{provider}-{}", COUNTER.fetch_add(1, Ordering::Relaxed))
}
