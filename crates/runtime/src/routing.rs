//! Wire direction and capability checks shared by the runtime and services.
//!
//! The request table follows the pinned NAP wire tables. Extension registration
//! cannot override a built-in domain, add unrecognized actions or turn an
//! outbound type into a request. The shell bridge owns optional NAP-SHELL.

use kehto_acl::{ALL_CAPABILITIES, resolve_capabilities_nap};
use std::collections::{BTreeMap, BTreeSet};

/// Return the accepted applet-to-host actions for a built-in runtime domain.
/// Host-specific extensions declare exact message types through their handler.
pub fn request_actions(domain: &str) -> Option<&'static [&'static str]> {
    Some(match domain {
        "relay" => &["subscribe", "close", "publish", "publishEncrypted", "query"],
        "count" => &["query"],
        "identity" => &[
            "getPublicKey",
            "getRelays",
            "getProfile",
            "getFollows",
            "getList",
            "getZaps",
            "getMutes",
            "getBlocked",
            "getBadges",
        ],
        "keys" => &["forward", "registerAction", "unregisterAction"],
        "media" => &[
            "session.create",
            "session.update",
            "session.destroy",
            "state",
            "capabilities",
            "command",
        ],
        "notify" => &[
            "send",
            "dismiss",
            "badge",
            "channel.register",
            "permission.request",
        ],
        "storage" => &["get", "set", "remove", "keys"],
        "inc" => &[
            "emit",
            "subscribe",
            "unsubscribe",
            "channel.open",
            "channel.emit",
            "channel.broadcast",
            "channel.list",
            "channel.close",
        ],
        "theme" => &["get"],
        "config" => &[
            "registerSchema",
            "get",
            "subscribe",
            "unsubscribe",
            "openSettings",
        ],
        "resource" => &["info", "bytes", "bytesMany", "cancel"],
        "cvm" => &[
            "discover",
            "request",
            "close",
            "registry.list",
            "registry.has",
            "registry.describe",
            "registry.call",
        ],
        "outbox" => &[
            "getEvent",
            "query",
            "subscribe",
            "close",
            "publish",
            "resolveRelays",
        ],
        "upload" => &["info", "upload", "status"],
        "intent" => &["invoke", "available", "handlers"],
        "dm" => &[
            "status",
            "conversations",
            "messages",
            "send",
            "subscribe",
            "unsubscribe",
        ],
        "fs" => &[
            "info",
            "pickFile",
            "pickFiles",
            "pickDirectory",
            "pickSaveFile",
            "stat",
            "list",
            "read",
            "write",
            "mkdir",
            "remove",
            "move",
            "watch",
            "unwatch",
        ],
        "common" => &[
            "getProfile",
            "follows",
            "follow",
            "unfollow",
            "react",
            "report",
            "encodeNip19",
            "decodeNip19",
        ],
        "lists" => &["supported", "add", "remove"],
        "serial" => &["open", "write", "close"],
        "ble" => &[
            "open",
            "services",
            "read",
            "write",
            "subscribe",
            "unsubscribe",
            "close",
        ],
        "webrtc" => &["open", "send", "sendBytes", "close"],
        "link" => &["open"],
        "gamepad" => &["subscribe", "unsubscribe"],
        _ => return None,
    })
}

/// Check the exact direction of an incoming built-in envelope.
pub fn is_nap_request(message_type: &str) -> bool {
    message_type
        .split_once('.')
        .is_some_and(|(domain, action)| {
            request_actions(domain).is_some_and(|actions| actions.contains(&action))
        })
}

/// Validate a host-owned domain name. A domain cannot shadow a built-in
/// interface or take over the transport's reserved handoff and readiness names.
pub fn is_extension_domain(domain: &str) -> bool {
    domain
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_lowercase)
        && domain
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        && !matches!(
            domain,
            "shell" | "flow" | "napplet" | "signer" | "relay-pool"
        )
        && request_actions(domain).is_none()
}

/// Return true for a recognized push type admitted by the recipient ACL.
/// Callers still need a live source and an explicit grant for extensions.
pub fn eligible_push(
    message_type: &str,
    capabilities: &BTreeSet<String>,
    push_capabilities: &BTreeMap<String, Option<String>>,
) -> bool {
    let Some((domain, action)) = message_type.split_once('.') else {
        return false;
    };
    if is_extension_domain(domain) {
        return !action.is_empty()
            && push_capabilities.get(message_type).is_some_and(|cap| {
                cap.as_ref().is_none_or(|cap| {
                    ALL_CAPABILITIES.contains(&cap.as_str()) && capabilities.contains(cap)
                })
            });
    }
    // Device session events carry no mapped recipient ACL bit. The service
    // enforces ownership of the live device or peer session.
    if matches!(
        message_type,
        "gamepad.state" | "serial.event" | "ble.event" | "webrtc.event"
    ) {
        return true;
    }
    if !is_nap_response(message_type) {
        return false;
    }
    // Callbacks on the web carry the request ACL implicitly. Queued device and
    // notification events need the same check at delivery in a native host.
    let cap = match (domain, action) {
        ("keys", "action" | "bindings") => Some("keys:bind"),
        ("notify", "action" | "clicked" | "dismissed" | "controls") => Some("notify:send"),
        ("media", "session.ended" | "state" | "capabilities" | "command" | "controls") => {
            Some("media:control")
        }
        _ => resolve_capabilities_nap(message_type).recipient_cap,
    };
    cap.is_some_and(|cap| capabilities.contains(cap))
}

/// Test whether an exact envelope belongs to the host-to-applet side.
/// Response shapes are validated by the owning service.
pub fn is_nap_response(message_type: &str) -> bool {
    let Some((domain, action)) = message_type.split_once('.') else {
        return false;
    };
    if let Some(request) = action.strip_suffix(".result") {
        return match domain {
            "relay" => matches!(request, "publish" | "publishEncrypted" | "query"),
            "outbox" => matches!(request, "publish" | "getEvent" | "query" | "resolveRelays"),
            "keys" => request == "registerAction",
            "media" => request == "session.create",
            "notify" => matches!(request, "send" | "permission"),
            "inc" => matches!(request, "subscribe" | "channel.open" | "channel.list"),
            "config" => request == "registerSchema",
            "resource" => matches!(request, "info" | "bytes" | "bytesMany"),
            "gamepad" => false,
            _ => request_actions(domain).is_some_and(|actions| actions.contains(&request)),
        };
    }
    matches!(
        (domain, action),
        ("relay", "event" | "eose" | "closed")
            | ("outbox", "event" | "closed")
            | ("identity" | "theme" | "fs", "changed")
            | ("keys", "action" | "bindings")
            | (
                "media",
                "session.ended" | "state" | "capabilities" | "command" | "controls"
            )
            | ("notify", "action" | "clicked" | "dismissed" | "controls")
            | (
                "inc",
                "event" | "channel.opened" | "channel.closed" | "channel.event"
            )
            | ("config", "values" | "schemaError")
            | ("resource", "info.error" | "bytes.error" | "bytesMany.error")
            | ("cvm" | "serial" | "ble" | "webrtc", "event")
            | ("upload", "status.changed")
            | ("intent", "changed" | "deliver")
            | ("dm", "message")
            | ("gamepad", "state")
    )
}
