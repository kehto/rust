//! NAP social services and private-message adapters.
//!
//! Register services with a Kehto runtime to use its per-window access
//! checks. Keep signer keys, relay clients and catalog decisions in the host.
//!
//! - [Common actions](create_common_service) include offline NIP-19 conversion.
//!   Add the lookup and publication hooks your host supports.
//! - [Lists](create_lists_service) asks the host which kinds it can edit. Use
//!   [`ListRef::resolve`] to check items against that same support registry.
//! - [Intent dispatch](create_intent_service) needs the caller's verified catalog
//!   identity. Build a [resolver](create_catalog_intent_resolver) from installed
//!   [manifest entries](manifest_to_intent_catalog_entry).
//! - [Link opening](create_link_service) passes a parsed URL to the host opener.
//!   The host decides whether to open it and which UI to use.
//!
//! # Private messages
//!
//! Give [`create_dm_service`] one adapter per signed-in account. Keep each
//! [`DmMemoryStore`] with that account. The same service handles history,
//! subscriptions and cancellation for all three adapters.
//!
//! | Adapter | Host supplies | Send behavior |
//! | --- | --- | --- |
//! | [NIP-17](create_nip17_dm_adapter) | Account key and [`DmRelayPool`] | One encrypted sender archive and one gift per distinct recipient |
//! | [NDR](create_ndr_dm_adapter) | Authenticated [`NdrRuntimeLike`] sessions | Exactly one recipient. Multiple recipients return `unsupported` before session setup |
//! | [Cordn](create_cordn_dm_adapter) | Encrypted client or coordinator with [`CordnMessageCodec`] | Coordinator mode requires authenticated encryption. Base64 alone provides no privacy |
//!
//! When runtime permissions are enabled, plan relay destinations before network
//! access. A DM operation requiring a relay fails closed when the adapter supplies
//! no destinations. Use the approved URLs for retries and stop on cancellation.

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
