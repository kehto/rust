//! ContextVM service for [NAP-CVM draft 28cf1bd](https://github.com/napplet/naps/blob/28cf1bdb5c6412bfbfcecb79a5a5121e18376f2f/naps/NAP-CVM.md).
//!
//! A provider owns signing keys, server authentication and network access. The
//! service owns the napplet endpoint, admission, deadlines and MCP correlation.
//! Registry selectors match a verified tool hash across local family names.

mod message;
mod schema;
mod types;

pub use message::*;
pub use schema::*;
pub use types::*;
