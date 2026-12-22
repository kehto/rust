//! Direction vectors transcribed from the upstream wire tables at the cited refs.

use kehto_runtime::{eligible_push, is_extension_domain, is_nap_request, is_nap_response};
use std::collections::{BTreeMap, BTreeSet};

#[test]
fn accepts_only_the_specified_direction_and_exact_actions() {
    for row in include_str!("fixtures/nap-directions.tsv").lines() {
        let mut fields = row.split('\t');
        let direction = fields.next().unwrap();
        let kind = fields.next().unwrap();
        assert_eq!(is_nap_request(kind), direction != "out", "{row}");
        assert_eq!(is_nap_response(kind), direction != "in", "{row}");
        let bogus = format!("{kind}.unexpected");
        assert!(!is_nap_request(&bogus));
        assert!(!is_nap_response(&bogus));
    }
    for kind in [
        "",
        "invalid",
        "notify.ping",
        "signer.signEvent",
        "storage.clear",
        "relay.close.result",
        "outbox.close.result",
        "media.command.result",
        "gamepad.subscribe.result",
        "inc.emit.result",
        "resource.cancel.result",
        "keys.forward.result",
        "config.get.result",
    ] {
        assert!(!is_nap_request(kind), "{kind}");
        assert!(!is_nap_response(kind), "{kind}");
    }
}

#[test]
fn extension_pushes_require_exact_known_policy_entries() {
    let rules = BTreeMap::from([
        ("player.changed".into(), Some("relay:read".into())),
        ("player.opened".into(), None),
        ("player.spoof".into(), Some("grant:any".into())),
        ("storage.clear".into(), None),
    ]);
    let caps = BTreeSet::from([
        "relay:read".into(),
        "grant:any".into(),
        "identity:read".into(),
    ]);
    assert!(eligible_push("player.changed", &caps, &rules));
    assert!(!eligible_push("player.changed", &BTreeSet::new(), &rules));
    assert!(eligible_push("player.opened", &caps, &rules));
    for kind in [
        "player.spoof",
        "player.any",
        "storage.clear",
        "theme.changed",
        "identity.getProfile",
        "serial.open",
        "bad",
        "player.",
    ] {
        assert!(!eligible_push(kind, &caps, &rules), "{kind}");
    }
    for kind in [
        "gamepad.state",
        "serial.event",
        "ble.event",
        "webrtc.event",
        "identity.changed",
    ] {
        assert!(eligible_push(kind, &caps, &rules), "{kind}");
    }
    assert!(is_extension_domain("new-channel2"));
    for domain in ["", "shell", "napplet", "signer", "theme", "Custom", "x.y"] {
        assert!(!is_extension_domain(domain));
    }
}

#[test]
fn native_async_events_recheck_their_owning_service_grants() {
    for (kind, cap) in [
        ("media.command", "media:control"),
        ("media.controls", "media:control"),
        ("media.session.ended", "media:control"),
        ("keys.bindings", "keys:bind"),
        ("keys.action", "keys:bind"),
        ("notify.clicked", "notify:send"),
        ("notify.controls", "notify:send"),
        ("notify.dismissed", "notify:send"),
    ] {
        assert!(eligible_push(
            kind,
            &BTreeSet::from([cap.to_owned()]),
            &BTreeMap::new()
        ));
        assert!(!eligible_push(kind, &BTreeSet::new(), &BTreeMap::new()));
    }
}
