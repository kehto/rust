//! Web-compatible grant masks and capability names.

/// Subscribe to relay events.
pub const CAP_RELAY_READ: u32 = 1 << 0;
/// Publish to relays.
pub const CAP_RELAY_WRITE: u32 = 1 << 1;
/// Read from the host cache.
pub const CAP_CACHE_READ: u32 = 1 << 2;
/// Write to the host cache.
pub const CAP_CACHE_WRITE: u32 = 1 << 3;
/// Forward host shortcuts.
pub const CAP_HOTKEY_FORWARD: u32 = 1 << 4;
/// Historical bit 5, now assigned to `identity:read`.
#[deprecated(
    note = "Kehto has no applet signing endpoint. Use cap_to_bit(CAP_IDENTITY_READ) for bit 5."
)]
pub const CAP_SIGN_EVENT: u32 = 1 << 5;
/// Historical bit 6, now assigned to `keys:bind`.
#[deprecated(
    note = "Kehto has no applet encryption endpoint. Use cap_to_bit(CAP_KEYS_BIND) for bit 6."
)]
pub const CAP_SIGN_NIP04: u32 = 1 << 6;
/// Historical bit 7, now assigned to `keys:forward`.
#[deprecated(
    note = "Kehto has no applet encryption endpoint. Use cap_to_bit(CAP_KEYS_FORWARD) for bit 7."
)]
pub const CAP_SIGN_NIP44: u32 = 1 << 7;
/// Read applet-scoped storage.
pub const CAP_STATE_READ: u32 = 1 << 8;
/// Write applet-scoped storage.
pub const CAP_STATE_WRITE: u32 = 1 << 9;
/// Web ACL's initial permissive mask (bits 0–9). See also [`RUNTIME_CAP_ALL`].
pub const CAP_ALL: u32 = (1 << 10) - 1;
/// No grants.
pub const CAP_NONE: u32 = 0;

/// A host policy name drawn from [`ALL_CAPABILITIES`].
pub type Capability = &'static str;

/// Read user identity data.
pub const CAP_IDENTITY_READ: Capability = "identity:read";
/// Register keyboard actions.
pub const CAP_KEYS_BIND: Capability = "keys:bind";
/// Forward key events.
pub const CAP_KEYS_FORWARD: Capability = "keys:forward";
/// Control media sessions.
pub const CAP_MEDIA_CONTROL: Capability = "media:control";
/// Send or dismiss notifications.
pub const CAP_NOTIFY_SEND: Capability = "notify:send";
/// Register notification channels and request notification permissions.
pub const CAP_NOTIFY_CHANNEL: Capability = "notify:channel";
/// Read theme state.
pub const CAP_THEME_READ: Capability = "theme:read";
/// Read configuration and register a schema.
pub const CAP_CONFIG_READ: Capability = "config:read";
/// Fetch resources via the host.
pub const CAP_RESOURCE_FETCH: Capability = "resource:fetch";
/// Discover and call ContextVM services.
pub const CAP_CVM_CALL: Capability = "cvm:call";
/// Read events or resolve relay destinations with the outbox service.
pub const CAP_OUTBOX_READ: Capability = "outbox:read";
/// Publish through the outbox service.
pub const CAP_OUTBOX_WRITE: Capability = "outbox:write";
/// Upload and inspect the applet's own uploads.
pub const CAP_UPLOAD_WRITE: Capability = "upload:write";
/// Discover intent handlers and receive intents.
pub const CAP_INTENT_READ: Capability = "intent:read";
/// Invoke an intent.
pub const CAP_INTENT_WRITE: Capability = "intent:write";
/// Read and subscribe to direct messages.
pub const CAP_DM_READ: Capability = "dm:read";
/// Send direct messages.
pub const CAP_DM_WRITE: Capability = "dm:write";
/// Read and watch virtual files.
pub const CAP_FS_READ: Capability = "fs:read";
/// Write and move virtual files.
pub const CAP_FS_WRITE: Capability = "fs:write";
/// Web extension policy for inference. A grant does not imply disclosure consent.
pub const CAP_LLM_GENERATE: Capability = "llm:generate";

/// Recognized names in web API order. The order differs from persisted bit positions.
pub const ALL_CAPABILITIES: &[Capability] = &[
    "relay:read",
    "relay:write",
    "cache:read",
    "cache:write",
    "hotkey:forward",
    "state:read",
    "state:write",
    CAP_IDENTITY_READ,
    CAP_KEYS_BIND,
    CAP_KEYS_FORWARD,
    CAP_MEDIA_CONTROL,
    CAP_NOTIFY_SEND,
    CAP_NOTIFY_CHANNEL,
    CAP_THEME_READ,
    CAP_CONFIG_READ,
    CAP_RESOURCE_FETCH,
    CAP_CVM_CALL,
    CAP_OUTBOX_READ,
    CAP_OUTBOX_WRITE,
    CAP_UPLOAD_WRITE,
    CAP_INTENT_READ,
    CAP_INTENT_WRITE,
    CAP_DM_READ,
    CAP_DM_WRITE,
    CAP_FS_READ,
    CAP_FS_WRITE,
    CAP_LLM_GENERATE,
];

/// Web runtime mask for initializing a permissive entry. Bit 16 is permanently retired.
pub const RUNTIME_CAP_ALL: u32 = ((1 << 28) - 1) & !(1 << 16);

/// Convert a web capability name to its persisted bit. Unknown names return
/// [`CAP_NONE`]. Reject those names before calling [`crate::check`].
pub fn cap_to_bit(capability: &str) -> u32 {
    match capability {
        "relay:read" => CAP_RELAY_READ,
        "relay:write" => CAP_RELAY_WRITE,
        "cache:read" => CAP_CACHE_READ,
        "cache:write" => CAP_CACHE_WRITE,
        "hotkey:forward" => CAP_HOTKEY_FORWARD,
        CAP_IDENTITY_READ => 1 << 5,
        CAP_KEYS_BIND => 1 << 6,
        CAP_KEYS_FORWARD => 1 << 7,
        "state:read" => CAP_STATE_READ,
        "state:write" => CAP_STATE_WRITE,
        CAP_MEDIA_CONTROL => 1 << 10,
        CAP_NOTIFY_SEND => 1 << 11,
        CAP_NOTIFY_CHANNEL => 1 << 12,
        CAP_THEME_READ => 1 << 13,
        CAP_CONFIG_READ => 1 << 14,
        CAP_RESOURCE_FETCH => 1 << 15,
        CAP_CVM_CALL => 1 << 17,
        CAP_OUTBOX_READ => 1 << 18,
        CAP_OUTBOX_WRITE => 1 << 19,
        CAP_UPLOAD_WRITE => 1 << 20,
        CAP_INTENT_READ => 1 << 21,
        CAP_INTENT_WRITE => 1 << 22,
        CAP_DM_READ => 1 << 23,
        CAP_DM_WRITE => 1 << 24,
        CAP_FS_READ => 1 << 25,
        CAP_FS_WRITE => 1 << 26,
        CAP_LLM_GENERATE => 1 << 27,
        _ => CAP_NONE,
    }
}

/// List recognized capability names in the web runtime's order, skipping retired bits.
pub fn bits_to_capabilities(bits: u32) -> Vec<Capability> {
    ALL_CAPABILITIES
        .iter()
        .copied()
        .filter(|name| bits & cap_to_bit(name) != 0)
        .collect()
}
