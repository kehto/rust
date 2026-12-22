//! NAP social services and private-message adapters.
//!
//! Register services with a Kehto runtime to use its per-window access
//! checks. Keep signer keys, relay clients and catalog decisions in the host.

mod access;
mod common;
mod dm;
mod intent;
mod link;
mod lists;
mod nip19;

pub use access::*;
pub use common::*;
pub use dm::*;
pub use intent::*;
pub use link::*;
pub use lists::*;
pub use nip19::*;

fn lower_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
