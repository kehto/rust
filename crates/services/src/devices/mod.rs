//! Host-owned serial, Bluetooth, WebRTC and controller access.
//!
//! Only protocol data crosses the applet boundary. Device selectors, native
//! handles and signaling credentials belong to the embedding host.

mod bytes;

pub use bytes::{decode_webrtc_bytes, encode_webrtc_bytes};

mod gamepad;
pub use gamepad::*;
