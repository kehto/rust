//! Web export names borrow the same records as the registry and fixture table.
//! Lazy lookup avoids allocating a second copy of any descriptor or JSON object.

use crate::{FIXTURES, MockDomainEntry, NapSpecRef, find_mock_domain};
use serde_json::Value;
use std::sync::LazyLock;

/// Domain descriptors in the web source's declaration order, currently alphabetical.
pub use crate::MOCK_NAP_REGISTRY as DOMAIN_ENTRIES;

macro_rules! entries {
    ($($domain:literal => $row:ident, $spec:ident;)*) => {
        $(
            #[doc = concat!("Registry metadata and factory for `", $domain, "`.")]
            pub static $row: LazyLock<&MockDomainEntry> = LazyLock::new(|| {
                find_mock_domain($domain).expect("bundled registry row")
            });

            #[doc = concat!("Pinned protocol revision for `", $domain, "`.")]
            pub static $spec: LazyLock<&NapSpecRef> = LazyLock::new(|| &$row.spec);
        )*
    };
}

entries! {
    "ble" => BLE_MOCK_ENTRY, BLE_SPEC_REF;
    "blossom" => BLOSSOM_MOCK_ENTRY, BLOSSOM_SPEC_REF;
    "capture" => CAPTURE_MOCK_ENTRY, CAPTURE_SPEC_REF;
    "catalog" => CATALOG_MOCK_ENTRY, CATALOG_SPEC_REF;
    "common" => COMMON_MOCK_ENTRY, COMMON_SPEC_REF;
    "config" => CONFIG_MOCK_ENTRY, CONFIG_SPEC_REF;
    "count" => COUNT_MOCK_ENTRY, COUNT_SPEC_REF;
    "cvm" => CVM_MOCK_ENTRY, CVM_SPEC_REF;
    "display" => DISPLAY_MOCK_ENTRY, DISPLAY_SPEC_REF;
    "dm" => DM_MOCK_ENTRY, DM_SPEC_REF;
    "fs" => FS_MOCK_ENTRY, FS_SPEC_REF;
    "gamepad" => GAMEPAD_MOCK_ENTRY, GAMEPAD_SPEC_REF;
    "git" => GIT_MOCK_ENTRY, GIT_SPEC_REF;
    "hashtree" => HASHTREE_MOCK_ENTRY, HASHTREE_SPEC_REF;
    "identity" => IDENTITY_MOCK_ENTRY, IDENTITY_SPEC_REF;
    "inc" => INC_MOCK_ENTRY, INC_SPEC_REF;
    "intent" => INTENT_MOCK_ENTRY, INTENT_SPEC_REF;
    "keys" => KEYS_MOCK_ENTRY, KEYS_SPEC_REF;
    "link" => LINK_MOCK_ENTRY, LINK_SPEC_REF;
    "lists" => LISTS_MOCK_ENTRY, LISTS_SPEC_REF;
    "location" => LOCATION_MOCK_ENTRY, LOCATION_SPEC_REF;
    "media" => MEDIA_MOCK_ENTRY, MEDIA_SPEC_REF;
    "motion" => MOTION_MOCK_ENTRY, MOTION_SPEC_REF;
    "navigation" => NAVIGATION_MOCK_ENTRY, NAVIGATION_SPEC_REF;
    "notify" => NOTIFY_MOCK_ENTRY, NOTIFY_SPEC_REF;
    "nzb" => NZB_MOCK_ENTRY, NZB_SPEC_REF;
    "outbox" => OUTBOX_MOCK_ENTRY, OUTBOX_SPEC_REF;
    "pow" => POW_MOCK_ENTRY, POW_SPEC_REF;
    "relay" => RELAY_MOCK_ENTRY, RELAY_SPEC_REF;
    "resource" => RESOURCE_MOCK_ENTRY, RESOURCE_SPEC_REF;
    "serial" => SERIAL_MOCK_ENTRY, SERIAL_SPEC_REF;
    "shell" => SHELL_MOCK_ENTRY, SHELL_SPEC_REF;
    "soulseek" => SOULSEEK_MOCK_ENTRY, SOULSEEK_SPEC_REF;
    "storage" => STORAGE_MOCK_ENTRY, STORAGE_SPEC_REF;
    "system" => SYSTEM_MOCK_ENTRY, SYSTEM_SPEC_REF;
    "theme" => THEME_MOCK_ENTRY, THEME_SPEC_REF;
    "torrent" => TORRENT_MOCK_ENTRY, TORRENT_SPEC_REF;
    "upload" => UPLOAD_MOCK_ENTRY, UPLOAD_SPEC_REF;
    "value" => VALUE_MOCK_ENTRY, VALUE_SPEC_REF;
    "webrtc" => WEBRTC_MOCK_ENTRY, WEBRTC_SPEC_REF;
    "worker" => WORKER_MOCK_ENTRY, WORKER_SPEC_REF;
}

/// The optional torrent selector is pinned separately from the base MEDIA contract.
pub static MEDIA_TORRENT_SPEC_REF: LazyLock<NapSpecRef> = LazyLock::new(|| NapSpecRef {
    pr: Some(133),
    sha: "8ea49c337cf3c36c3fb5d8cd0819dc21b4f688b2".into(),
    ..(**MEDIA_SPEC_REF).clone()
});

fn strings(value: &'static Value) -> Vec<&'static str> {
    crate::store::strings(value).collect()
}

fn records(value: &'static Value) -> &'static [Value] {
    value.as_array().expect("bundled record list")
}

fn text(value: &'static Value) -> &'static str {
    value.as_str().expect("bundled fixture text")
}

macro_rules! fixtures {
    ($kind:ty, $read:path, $($name:ident => $description:literal;)*) => {
        $(
            #[doc = $description]
            pub static $name: LazyLock<$kind> =
                LazyLock::new(|| $read(&FIXTURES[stringify!($name)]));
        )*
    };
}

fixtures! { Vec<&str>, strings,
    ALL_FS_PERMISSIONS => "Access names recognized by the filesystem mock.";
    DEFAULT_BLOSSOM_SERVERS => "Default Blossom upload origins.";
    KEYS_RESERVED_COMBOS => "Shortcut combinations reserved by the host.";
    MEDIA_SHELL_CONTROLS => "Available shell-owned playback controls.";
    MOCK_FALLBACK_RELAYS => "Fallback relay URLs for accounts without relay metadata.";
    MOCK_RELAY_URLS => "All seeded relay URLs.";
    SYSTEM_SCOPE_NAMES => "Snapshot names recognized by the system mock.";
}

fixtures! { &[Value], records,
    DEFAULT_FS_ROOTS => "Default filesystem roots with their permissions.";
    DEFAULT_RESOURCE_SCHEMES => "Resource schemes with their initial availability.";
    DEFAULT_UPLOAD_RAILS => "Upload providers offered by the mock chooser.";
    LINUX_DISTROS => "Linux distribution fixtures shared by transfers and files.";
    MOCK_ACCOUNTS => "Seeded account names, keys and profiles.";
    MOCK_DISPLAYS => "Simulated display dimensions and limits.";
    MOCK_GAMEPADS => "Gamepad fixtures in pad index order.";
    MOCK_LIST_SUPPORT => "List kinds and item types advertised by the list service.";
    MOCK_MEDIA_PLAYLIST => "Playlist entries in playback order.";
    MOCK_ROUTE => "Latitude and longitude samples for the location mock.";
    MOCK_SERIAL_PORTS => "Chooser records for serial ports.";
    NZB_DOWNLOADERS => "Downloaders available to the NZB fixture.";
}

fixtures! { &Value, std::convert::identity,
    DEFAULT_FS_LIMITS => "Default filesystem request limits.";
    MOCK_BLE_DEVICE => "Simulated Bluetooth device and services.";
    MOCK_BLE_UUIDS => "UUIDs used by the Bluetooth fixture.";
    MOCK_CAPTURE_INFO => "Microphone capture formats, quotas and retention defaults.";
    MOCK_CONFIG_SCHEMA => "Settings schema used by the configuration mock.";
    MOCK_CONFIG_VALUES => "Default values for the settings schema.";
    MOCK_INC_TOPICS => "Names of the seeded inter-applet channels.";
    MOCK_RELAYS => "Named relay origins used in seeded events.";
    MOCK_THEMES => "Initial named color palettes.";
    MOCK_WORKER_LIMITS => "Default worker, queue and byte limits.";
    TORRENT_CAPABILITIES => "Transport and source features advertised by the torrent mock.";
}

fixtures! { &str, text,
    MOCK_BLURHASH => "Synthetic blur hash for image uploads.";
    MOCK_SPAM_PUBKEY => "Synthetic account included by the mute-list fixture.";
    MOCK_WEBRTC_LOOPBACK_PUBKEY => "Peer identity for automatic WebRTC answers.";
}
