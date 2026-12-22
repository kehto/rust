//! Destination policy for host configuration, authored NIP-65 lists and caller hints.

use kehto_services::{default_relay_allowed, parse_relay_url, relay_origin};

#[test]
fn rejects_malformed_even_when_host_configured() {
    for value in [
        "https://relay.example",
        "wss:relay.example",
        "wss:/relay.example",
        "wss:///relay.example",
        "wss://",
        "wss://u:p@relay.example",
        "wss://@relay.example",
        "wss://relay.example#x",
        "wss://relay.example#",
        "wss://relay.example\\room",
        "wss://relay.example/ note",
        "wss://relay.example\n",
        "wss://[invalid]",
    ] {
        assert!(parse_relay_url(value).is_none(), "{value}");
        assert!(!default_relay_allowed(value, &[value.into()]), "{value}");
    }
}

#[test]
fn rejects_private_targets_without_overgranting_a_host_exception() {
    for host in [
        "localhost",
        "private.local.",
        "relay.internal",
        "lan",
        "lan.",
        "0.0.0.0",
        "127.1",
        "0x7f000001",
        "10.1.1.1",
        "100.64.1.1",
        "100.127.1.1",
        "169.254.169.254",
        "172.16.0.0",
        "172.31.0.1",
        "192.168.10.1",
        "198.18.1.1",
        "198.19.255.255",
        "224.1.2.3",
        "255.255.255.255",
        "[::1]",
        "[::ffff:7f00:1]",
        "[fc00::1]",
        "[fdff::2]",
        "[fe80::3]",
        "[ff02::1]",
    ] {
        let value = format!("wss://{host}/a");
        let allowlist = [value.clone()];
        assert!(!default_relay_allowed(&value, &[]), "{host}");
        assert!(default_relay_allowed(&value, &allowlist), "{host}");
        assert!(!default_relay_allowed(
            &format!("wss://{host}/b"),
            &allowlist
        ));
    }
}

#[test]
fn accepts_websocket_origins_and_groups_paths() {
    for host in [
        "relay.example",
        "relay.example.",
        "1.1.1.1",
        "172.32.0.1",
        "[2606:4700:4700::1111]",
    ] {
        assert!(
            default_relay_allowed(&format!("ws://{host}"), &[]),
            "{host}"
        );
    }
    assert_eq!(
        relay_origin("WSS://Relay.Example:443/a?ref=2").as_deref(),
        Some("wss://relay.example")
    );
    assert_eq!(
        relay_origin("ws://Relay.Example:81/other").as_deref(),
        Some("ws://relay.example:81")
    );
    assert_eq!(relay_origin("https://relay.example"), None);
    assert!(default_relay_allowed(
        "ws://localhost",
        &["ws://LOCALHOST:80/".into()]
    ));
}
