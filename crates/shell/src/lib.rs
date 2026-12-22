//! Verified applet iframe and web projection for Kehto hosts.
//!
//! The shell owns the transition from a verified document to a live runtime session.
//! The caller picks the webview, native event loop and user interface.

mod intent;

pub use intent::*;

pub mod placement;
pub use placement::*;

pub mod projection;
pub use projection::*;

mod records;
pub use records::*;

mod environment;
pub use environment::*;

mod host;
pub use host::*;

mod bridge;
pub use bridge::*;
