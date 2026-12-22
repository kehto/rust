//! Optional native worker placement for a Kehto runtime and its services.
//!
//! The webview adapter owns the private browser port and checks its source.
//! A worker receives only messages already bound to a runtime session. Per-service
//! channels preserve the order of requests, capability changes and teardown.
//! These are host threads. They do not execute applet-supplied worker programs.

mod policy;

pub use policy::*;
