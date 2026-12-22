//! Named web exports must refer to the same data as dynamic lookup.

use kehto_mocks::*;
use serde_json::json;

#[test]
fn web_names_follow_the_registry_without_copying_descriptors() {
    let names = [
        (*BLE_MOCK_ENTRY, *BLE_SPEC_REF),
        (*BLOSSOM_MOCK_ENTRY, *BLOSSOM_SPEC_REF),
        (*CAPTURE_MOCK_ENTRY, *CAPTURE_SPEC_REF),
        (*CATALOG_MOCK_ENTRY, *CATALOG_SPEC_REF),
        (*COMMON_MOCK_ENTRY, *COMMON_SPEC_REF),
        (*CONFIG_MOCK_ENTRY, *CONFIG_SPEC_REF),
        (*COUNT_MOCK_ENTRY, *COUNT_SPEC_REF),
        (*CVM_MOCK_ENTRY, *CVM_SPEC_REF),
        (*DISPLAY_MOCK_ENTRY, *DISPLAY_SPEC_REF),
        (*DM_MOCK_ENTRY, *DM_SPEC_REF),
        (*FS_MOCK_ENTRY, *FS_SPEC_REF),
        (*GAMEPAD_MOCK_ENTRY, *GAMEPAD_SPEC_REF),
        (*GIT_MOCK_ENTRY, *GIT_SPEC_REF),
        (*HASHTREE_MOCK_ENTRY, *HASHTREE_SPEC_REF),
        (*IDENTITY_MOCK_ENTRY, *IDENTITY_SPEC_REF),
        (*INC_MOCK_ENTRY, *INC_SPEC_REF),
        (*INTENT_MOCK_ENTRY, *INTENT_SPEC_REF),
        (*KEYS_MOCK_ENTRY, *KEYS_SPEC_REF),
        (*LINK_MOCK_ENTRY, *LINK_SPEC_REF),
        (*LISTS_MOCK_ENTRY, *LISTS_SPEC_REF),
        (*LOCATION_MOCK_ENTRY, *LOCATION_SPEC_REF),
        (*MEDIA_MOCK_ENTRY, *MEDIA_SPEC_REF),
        (*MOTION_MOCK_ENTRY, *MOTION_SPEC_REF),
        (*NAVIGATION_MOCK_ENTRY, *NAVIGATION_SPEC_REF),
        (*NOTIFY_MOCK_ENTRY, *NOTIFY_SPEC_REF),
        (*NZB_MOCK_ENTRY, *NZB_SPEC_REF),
        (*OUTBOX_MOCK_ENTRY, *OUTBOX_SPEC_REF),
        (*POW_MOCK_ENTRY, *POW_SPEC_REF),
        (*RELAY_MOCK_ENTRY, *RELAY_SPEC_REF),
        (*RESOURCE_MOCK_ENTRY, *RESOURCE_SPEC_REF),
        (*SERIAL_MOCK_ENTRY, *SERIAL_SPEC_REF),
        (*SHELL_MOCK_ENTRY, *SHELL_SPEC_REF),
        (*SOULSEEK_MOCK_ENTRY, *SOULSEEK_SPEC_REF),
        (*STORAGE_MOCK_ENTRY, *STORAGE_SPEC_REF),
        (*SYSTEM_MOCK_ENTRY, *SYSTEM_SPEC_REF),
        (*THEME_MOCK_ENTRY, *THEME_SPEC_REF),
        (*TORRENT_MOCK_ENTRY, *TORRENT_SPEC_REF),
        (*UPLOAD_MOCK_ENTRY, *UPLOAD_SPEC_REF),
        (*VALUE_MOCK_ENTRY, *VALUE_SPEC_REF),
        (*WEBRTC_MOCK_ENTRY, *WEBRTC_SPEC_REF),
        (*WORKER_MOCK_ENTRY, *WORKER_SPEC_REF),
    ];
    assert_eq!(names.len(), DOMAIN_ENTRIES.len());
    for (entry, (named, spec)) in DOMAIN_ENTRIES.iter().zip(names) {
        assert!(std::ptr::eq(named, entry));
        assert!(std::ptr::eq(spec, &entry.spec));
        let factory = named.create(MockOptions::default());
        match named.kind {
            MockDomainKind::Extension | MockDomainKind::Service => {
                let mock = factory.unwrap().mock;
                assert_eq!(mock.routes(), named.routes);
            }
            MockDomainKind::RuntimeOwned | MockDomainKind::Adapter => assert!(factory.is_none()),
        }
    }
}

#[test]
fn typed_exports_preserve_captured_web_values() {
    macro_rules! compare {
        ($($name:ident),*) => {
            $(
                assert_eq!(json!(*$name), FIXTURES[stringify!($name)]);
                assert!(!FIXTURES[stringify!($name)].is_null());
            )*
        };
    }
    compare!(
        ALL_FS_PERMISSIONS,
        DEFAULT_BLOSSOM_SERVERS,
        KEYS_RESERVED_COMBOS,
        MEDIA_SHELL_CONTROLS,
        MOCK_FALLBACK_RELAYS,
        MOCK_RELAY_URLS,
        SYSTEM_SCOPE_NAMES
    );
    compare!(
        DEFAULT_FS_ROOTS,
        DEFAULT_RESOURCE_SCHEMES,
        DEFAULT_UPLOAD_RAILS,
        LINUX_DISTROS,
        MOCK_ACCOUNTS,
        MOCK_DISPLAYS,
        MOCK_GAMEPADS,
        MOCK_LIST_SUPPORT,
        MOCK_MEDIA_PLAYLIST,
        MOCK_ROUTE,
        MOCK_SERIAL_PORTS,
        NZB_DOWNLOADERS
    );
    compare!(
        DEFAULT_FS_LIMITS,
        MOCK_BLE_DEVICE,
        MOCK_BLE_UUIDS,
        MOCK_CAPTURE_INFO,
        MOCK_CONFIG_SCHEMA,
        MOCK_CONFIG_VALUES,
        MOCK_INC_TOPICS,
        MOCK_RELAYS,
        MOCK_THEMES,
        MOCK_WORKER_LIMITS,
        TORRENT_CAPABILITIES
    );
    compare!(MOCK_BLURHASH, MOCK_SPAM_PUBKEY, MOCK_WEBRTC_LOOPBACK_PUBKEY);
    let events = &MOCK_STORE_EVENTS[..MOCK_EVENTS.len()];
    let lists = &MOCK_STORE_EVENTS[MOCK_EVENTS.len()..];
    assert_eq!(events, *MOCK_EVENTS);
    assert_eq!(lists, *MOCK_LIST_EVENTS);
    assert_eq!(MOCK_ACCOUNTS[0]["pubkey"], events[0]["pubkey"]);
    assert_eq!(MOCK_RELAY_URLS[0], MOCK_RELAYS["primary"]);
    assert_eq!(MOCK_WORKER_LIMITS["maxWorkers"], 4);
    assert!(lists.iter().any(|e| e["kind"] == 10_000));
}
