//! Verified applet iframe and web projection for Kehto hosts.
//!
//! The shell owns the transition from a verified document to a live runtime session.
//! The caller picks the webview, native event loop and user interface.

mod intent;

pub use intent::*;

pub mod placement;
pub use placement::*;
