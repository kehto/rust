//! Host-owned serial, Bluetooth, WebRTC and controller access.
//!
//! Only protocol data crosses the applet boundary. Device selectors, native
//! handles and signaling credentials belong to the embedding host.

mod bytes;

pub use bytes::{decode_webrtc_bytes, encode_webrtc_bytes};

mod gamepad;
pub use gamepad::*;

mod ports;
mod serial;
mod session;

pub use ports::*;
pub use serial::*;
pub use session::{DeviceError, DeviceResult};

mod ble;
mod ble_types;

pub use ble::*;
pub use ble_types::*;

mod webrtc;
mod webrtc_peer;
pub use webrtc::*;
pub use webrtc_peer::*;
