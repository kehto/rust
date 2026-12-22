use crate::capabilities::*;

/// Minimal wire envelope for capability lookup. Extra fields are ignored.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "json", derive(serde::Serialize, serde::Deserialize))]
pub struct NapMessage {
    /// A message type such as `relay.publish`.
    pub r#type: String,
}

impl AsRef<str> for NapMessage {
    fn as_ref(&self) -> &str {
        &self.r#type
    }
}

/// Capabilities checked at each end of a dispatch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
#[cfg_attr(feature = "json", serde(rename_all = "camelCase"))]
pub struct CapabilityResolution {
    /// Required of the sending principal, when mapped.
    pub sender_cap: Option<Capability>,
    /// Required of the receiving principal, when mapped.
    pub recipient_cap: Option<Capability>,
}

fn sender(cap: Capability) -> CapabilityResolution {
    CapabilityResolution {
        sender_cap: Some(cap),
        recipient_cap: None,
    }
}

fn recipient(cap: Capability) -> CapabilityResolution {
    CapabilityResolution {
        sender_cap: None,
        recipient_cap: Some(cap),
    }
}

fn file_access(action: &str) -> CapabilityResolution {
    let result = action
        .strip_suffix(".result")
        .or_else(|| action.strip_suffix(".error"));
    let cap = match result.unwrap_or(action) {
        "pickSaveFile" | "write" | "mkdir" | "remove" | "move" => CAP_FS_WRITE,
        _ => CAP_FS_READ,
    };
    if result.is_some() || action == "changed" {
        recipient(cap)
    } else {
        sender(cap)
    }
}

/// Resolve the web ACL requirements for a wire type.
///
/// This maps policy names. The host still checks wire direction, known types,
/// the active session, exposed domains and the domain's own authorization.
/// An empty resolution alone never authorizes a message.
///
/// ```
/// use kehto_acl::resolve_capabilities_nap;
///
/// let caps = resolve_capabilities_nap("relay.publish");
/// assert_eq!(caps.sender_cap, Some("relay:write"));
/// assert_eq!(caps.recipient_cap, Some("relay:read"));
/// ```
pub fn resolve_capabilities_nap(message: impl AsRef<str>) -> CapabilityResolution {
    let Some((domain, action)) = message.as_ref().split_once('.') else {
        return CapabilityResolution::default();
    };
    let reply = action.ends_with(".result") || action.ends_with(".error");
    match (domain, action) {
        ("relay", "publish") | ("inc", "emit") => CapabilityResolution {
            sender_cap: Some("relay:write"),
            recipient_cap: Some("relay:read"),
        },
        ("relay", "publishEncrypted") => sender("relay:write"),
        // NAP-INC authorizes a channel at open, never again per message.
        ("inc", "channel.emit" | "channel.broadcast" | "channel.list" | "channel.close") => {
            CapabilityResolution::default()
        }
        ("relay" | "inc" | "count", _) => sender("relay:read"),
        ("identity", "changed") => recipient(CAP_IDENTITY_READ),
        ("identity", "getPublicKey" | "getRelays") => CapabilityResolution::default(),
        ("identity", _) => sender(CAP_IDENTITY_READ),
        ("keys", "forward" | "action") => sender(CAP_KEYS_FORWARD),
        ("keys", _) => sender(CAP_KEYS_BIND),
        ("media", _) => sender(CAP_MEDIA_CONTROL),
        ("notify", "channel.register" | "permission.request" | "permission.result") => {
            sender(CAP_NOTIFY_CHANNEL)
        }
        ("notify", _) => sender(CAP_NOTIFY_SEND),
        ("storage", "get" | "keys") => sender("state:read"),
        ("storage", "set" | "remove") => sender("state:write"),
        ("theme", "changed") => recipient(CAP_THEME_READ),
        ("theme", _) => sender(CAP_THEME_READ),
        ("config", "values" | "registerSchema.result" | "schemaError") => {
            recipient(CAP_CONFIG_READ)
        }
        ("config", _) => sender(CAP_CONFIG_READ),
        (
            "resource",
            "info.result" | "info.error" | "bytes.result" | "bytes.error" | "bytesMany.result"
            | "bytesMany.error",
        ) => recipient(CAP_RESOURCE_FETCH),
        ("resource", _) => sender(CAP_RESOURCE_FETCH),
        ("cvm", _) if reply || action == "event" => recipient(CAP_CVM_CALL),
        ("cvm", _) => sender(CAP_CVM_CALL),
        ("outbox", _) if reply || matches!(action, "event" | "closed") => {
            recipient(CAP_OUTBOX_READ)
        }
        ("outbox", "publish") => sender(CAP_OUTBOX_WRITE),
        ("outbox", _) => sender(CAP_OUTBOX_READ),
        ("upload", _) if reply || action == "status.changed" => recipient(CAP_UPLOAD_WRITE),
        ("upload", _) => sender(CAP_UPLOAD_WRITE),
        (
            "intent",
            "changed" | "deliver" | "invoke.result" | "available.result" | "handlers.result",
        ) => recipient(CAP_INTENT_READ),
        ("intent", "invoke") => sender(CAP_INTENT_WRITE),
        ("intent", "available" | "handlers") => sender(CAP_INTENT_READ),
        ("dm", _) if reply || action == "message" => recipient(CAP_DM_READ),
        ("dm", "send") => sender(CAP_DM_WRITE),
        ("dm", _) => sender(CAP_DM_READ),
        ("fs", _) => file_access(action),
        // Web policy extension only. This table does not register a service.
        ("llm", _) if action == "delta" || action.ends_with(".result") => {
            recipient(CAP_LLM_GENERATE)
        }
        ("llm", _) => sender(CAP_LLM_GENERATE),
        _ => CapabilityResolution::default(),
    }
}
