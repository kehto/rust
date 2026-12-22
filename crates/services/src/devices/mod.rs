//! Host-owned serial, Bluetooth, WebRTC and controller access.
//!
//! Only protocol data crosses the applet boundary. Device selectors, native
//! handles and signaling credentials belong to the embedding host.

//!
//! # Attach a device service
//!
//! Register a handler under its domain on a runtime with scoped permissions.
//! Each installed handler serves all admitted windows. The runtime binds a
//! request to its verified source and the handler owns its session IDs.
//!
//! ```
//! use kehto_runtime::Runtime;
//! use kehto_services::{SerialServiceOptions, create_serial_service};
//!
//! fn install(runtime: &mut Runtime, hooks: SerialServiceOptions) {
//!     runtime.register_service("serial", create_serial_service(hooks));
//! }
//! ```
//!
//! - [Serial](create_serial_service) and [Bluetooth](create_ble_service) first
//!   request chooser access. Return a host-private key from `select`. Only
//!   open native resources in `open`, after the selected key is approved.
//!   The key identifies a backend resource, while the public session ID
//!   identifies one connection. Use a fresh opaque ID for each connection.
//! - [WebRTC](create_webrtc_service) authorizes a [plan](WebrtcOpenPlan)
//!   before the host starts signaling. Pass only authenticated signaling
//!   keys to [`WebrtcServiceContext::bind_peer`]. The host signs signaling
//!   data and checks delivery settings for every joining peer.
//! - [Gamepad](create_gamepad_service) reads once for all subscribers on each
//!   host refresh. Keep a [`GamepadRefresh`] handle and update it immediately
//!   on focus changes.
//!
//! # Deliver background input
//!
//! Keep a clone of the relevant context with the native receive loop.
//! The service attaches the original session ID. The host drains
//! [`kehto_runtime::Runtime::drain_deliveries`] and routes each delivery to
//! its original registration. Closing the connection withdraws pending
//! events. For Bluetooth notifications use the context received by the
//! `subscribe` hook so unsubscribe can cancel that specific callback.
//!
//! ```
//! use kehto_services::SerialServiceContext;
//! use std::io::{self, Read};
//!
//! fn read_port(mut port: impl Read, owner: SerialServiceContext) -> io::Result<()> {
//!     let mut frame = [0; 1024];
//!     while owner.active() {
//!         let count = port.read(&mut frame)?;
//!         if count == 0 {
//!             owner.emit_closed(None);
//!             break;
//!         }
//!         if !owner.emit_data(&frame[..count]) {
//!             break;
//!         }
//!     }
//!     Ok(())
//! }
//! ```
//!
//! Keep the native handle in host code. Arrange for the close hook to
//! interrupt a blocked read. A failed enqueue can also indicate a full
//! runtime queue, so choose the backend's retry or disconnect policy there.

mod ble;
mod ble_types;
mod bytes;
mod gamepad;
mod ports;
mod serial;
mod session;
mod webrtc;
mod webrtc_peer;

pub use ble::*;
pub use ble_types::*;
pub use bytes::{decode_webrtc_bytes, encode_webrtc_bytes};
pub use gamepad::*;
pub use ports::*;
pub use serial::*;
pub use session::{DeviceError, DeviceResult};
pub use webrtc::*;
pub use webrtc_peer::*;

fn descriptor(domain: &str, description: &str) -> kehto_runtime::ServiceDescriptor {
    kehto_runtime::ServiceDescriptor {
        description: Some(description.to_owned()),
        ..kehto_runtime::ServiceDescriptor::new(domain, "1.0.0")
    }
}
