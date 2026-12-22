//! Deterministic file fixtures. No operation reaches a host file, signer or network.

mod blossom;
mod bytes;
mod fs;
mod resource;
mod upload;

pub use bytes::*;
pub use resource::{ResolvedResource, ResourceError};

use crate::{MockOptions, MockRouteContext, handler::Engine};
use serde_json::Value;

fn config<'a>(options: &'a MockOptions, domain: &str) -> &'a Value {
    options.overrides.get(domain).unwrap_or(&Value::Null)
}

fn max_bytes(options: &Value) -> u64 {
    options["maxBytes"].as_u64().unwrap_or(100 * 1024 * 1024)
}

// The native projection carries cloned byte buffers as arrays of octets.
pub(super) fn payload(value: &Value) -> Option<Vec<u8>> {
    value
        .as_array()?
        .iter()
        .map(|n| u8::try_from(n.as_u64()?).ok())
        .collect()
}

fn blob_hash(path: &str) -> Option<&str> {
    let hash = if let Some((hash, extension)) = path.split_once('.') {
        if extension.is_empty() || !extension.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return None;
        }
        hash
    } else {
        path
    };
    crate::is_hex(hash, 64).then_some(hash)
}

pub(crate) fn initial(domain: &str, state: &mut Value, options: &MockOptions) {
    if domain == "blossom" {
        blossom::initial(state, options);
    }
}

pub(crate) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    match c.route.split_once('.').expect("file domain route").0 {
        "fs" => fs::handle(c, state),
        "resource" => resource::handle(c, state),
        "blossom" => blossom::handle(c, state),
        _ => upload::handle(c, state),
    }
}

pub(crate) fn destroy(domain: &str, state: &mut Value, window: &str) {
    if domain == "upload" {
        upload::destroy(state, window);
    } else if domain == "fs" {
        fs::destroy(state, window);
    } else if domain == "resource" {
        resource::destroy(state, window);
    }
}

pub(crate) fn on_due(domain: &str, state: &mut Value, message: &Value, window: &str) -> bool {
    domain != "resource" || resource::on_due(state, message, window)
}

pub(crate) fn advance_clock(domain: &str, engine: &mut Engine, _before_ms: u64) {
    if domain == "upload" {
        upload::advance_clock(engine);
    }
}
