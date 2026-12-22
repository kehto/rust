//! Manifest contracts, signed fixtures and negative parser cases.

use kehto_nip::{
    ManifestFormat, NAPPLET_KINDS, NappletResolutionErrorCode as Code, NostrEvent,
    get_napplet_catalog_id, is_napplet_manifest_kind, parse_napplet_manifest,
};
use serde_json::{Value, json};

fn named() -> NostrEvent {
    serde_json::from_str(include_str!("fixtures/named.json")).unwrap()
}

fn tag(fields: &[&str]) -> Vec<String> {
    fields.iter().copied().map(String::from).collect()
}

#[test]
fn web_projection_of_signed_inputs_matches_including_optional_fields() {
    let output: Value = serde_json::from_str(include_str!("fixtures/web-manifests.json")).unwrap();
    for (name, fixture) in [
        ("named", include_str!("fixtures/named.json")),
        ("root", include_str!("fixtures/root.json")),
        ("snapshot", include_str!("fixtures/snapshot.json")),
        ("legacy", include_str!("fixtures/legacy.json")),
        ("alias", include_str!("fixtures/alias.json")),
    ] {
        let event: NostrEvent = serde_json::from_str(fixture).unwrap();
        assert!(event.verify());
        let manifest = parse_napplet_manifest(&event).unwrap();
        assert_eq!(serde_json::to_value(manifest).unwrap(), output[name]);
    }
}

#[test]
fn catalog_identifiers_are_publisher_and_kind_specific() {
    assert_eq!(NAPPLET_KINDS, [5129, 15129, 35129]);
    let mut event = named();
    event.tags[0][1] = "Case:Sensitive".into();
    let id = get_napplet_catalog_id(&event).unwrap();
    assert_eq!(id, format!("nip5d:35129:{}:Case:Sensitive", event.pubkey));
    event.pubkey = "ab".repeat(32);
    assert_ne!(get_napplet_catalog_id(&event).unwrap(), id);
    event.tags.push(tag(&["d", "duplicate"]));
    assert!(get_napplet_catalog_id(&event).is_err());
    event.tags.clear();
    assert!(get_napplet_catalog_id(&event).is_err());
    event.kind = 15129;
    assert_eq!(
        get_napplet_catalog_id(&event).unwrap(),
        format!("nip5d:15129:{}", event.pubkey)
    );
    event.kind = 5129;
    assert_eq!(
        get_napplet_catalog_id(&event).unwrap(),
        format!("nip5d:5129:{}", event.id)
    );
    event.id.clear();
    assert!(get_napplet_catalog_id(&event).is_err());
    event.kind = 35128;
    assert!(!is_napplet_manifest_kind(event.kind));
    assert!(get_napplet_catalog_id(&event).is_err());
    assert!(parse_napplet_manifest(&event).is_err());
    event.pubkey.clear();
    assert!(get_napplet_catalog_id(&event).is_err());
}

#[test]
fn malformed_current_events_never_switch_to_the_legacy_parser() {
    let mut event = named();
    let hash = event.tags[1][1].clone();
    for tags in [
        json!([["d", "ok"]]),
        json!([["d", "ok"], ["x", hash], ["x", hash]]),
        json!([["d", "one"], ["d", "two"], ["x", hash]]),
        json!([["d", "ok"], ["x", hash, "unknown"]]),
        json!([["d", "ok"], ["x", hash.to_uppercase()]]),
        json!([["d", "ok"], ["x", hash], ["R", "NAP-RELAY"]]),
        json!([["d", "ok"], ["x", hash], ["R", "2domain"]]),
        json!([["d", "ok"], ["x", hash], ["O", "relay.subscribe"]]),
        json!([["d", "ok"], ["x", hash], ["title", "foo"], ["title", "bar"]]),
        json!([
            ["d", "ok"],
            ["x", hash],
            ["a", format!("35129:{}:id", event.pubkey)]
        ]),
        json!([["x", hash]]),
    ] {
        event.tags = serde_json::from_value(tags).unwrap();
        assert_eq!(
            parse_napplet_manifest(&event).unwrap_err().code,
            Code::InvalidManifest
        );
    }
    let mut event = named();
    event.content = " \t\n".into();
    event.tags.push(tag(&["path", "/index.html", &hash]));
    assert!(
        parse_napplet_manifest(&event)
            .unwrap_err()
            .message
            .contains("description")
    );
    for kind in [5129, 15129] {
        let mut event = named();
        event.kind = kind;
        assert!(parse_napplet_manifest(&event).is_err());
    }
}

#[test]
fn advertisements_are_order_independent_and_do_not_widen_authority() {
    let mut event = named();
    event.tags.extend([
        tag(&["i", "napplet:bookmark/edit", "kind:1", "folder"]),
        tag(&["z", "bookmark"]),
        tag(&["z", "bookmark"]),
        tag(&["z", ""]),
        tag(&["z", "-invalid"]),
        tag(&["z", "no", "extra"]),
        tag(&["i", "napplet:missing-action"]),
        tag(&["i", "napplet:other/open"]),
        tag(&["i", "napplet:feed/edit?query"]),
        tag(&["i", "napplet:feed/edit#fragment"]),
        tag(&["i", "napplet:feed/edit", "two words"]),
        tag(&["i", "napplet:feed/edit", ""]),
        tag(&["i", "napplet:feed/a/b"]),
        tag(&["i"]),
        tag(&["archetype", "admin", "napplet:admin/open"]),
        tag(&["O", "experimental-nap"]),
        tag(&["O", "experimental-nap"]),
        tag(&["R", "relay"]),
        tag(&["requires", "keys"]),
        tag(&["description", "ignored"]),
        tag(&["path", "/index.html", "incorrect"]),
    ]);
    let parsed = parse_napplet_manifest(&event).unwrap();
    assert_eq!(parsed.format, ManifestFormat::Current);
    assert_eq!(parsed.requires, ["relay"]);
    assert_eq!(parsed.optional, ["theme", "experimental-nap"]);
    assert_eq!(parsed.description.as_deref(), Some(event.content.as_str()));
    assert_eq!(parsed.archetype_slugs.unwrap(), ["feed", "bookmark"]);
    assert_eq!(parsed.archetypes.len(), 2);
    assert_eq!(parsed.archetypes[1].slug, "bookmark");
    assert_eq!(parsed.archetypes[1].params, ["kind:1", "folder"]);
    assert_eq!(parsed.intents.unwrap()[1].identity, "napplet:bookmark/edit");
    assert_eq!(parsed.paths.len(), 1);
}

#[test]
fn snapshot_lineage_is_parsed_as_provenance_only() {
    let mut event: NostrEvent =
        serde_json::from_str(include_str!("fixtures/snapshot.json")).unwrap();
    let parent = format!("15129:{}:", event.pubkey);
    event.tags.push(tag(&["A", &parent]));
    assert_eq!(parse_napplet_manifest(&event).unwrap().root, Some(parent));
    event.tags.pop();
    for lineage in ["missing", "35129::empty", "15129:bad:", "5129:abc:"] {
        event.tags.push(tag(&["a", lineage]));
        assert!(parse_napplet_manifest(&event).is_err());
        event.tags.pop();
    }
    event.tags.push(tag(&["A", "invalid"]));
    assert!(parse_napplet_manifest(&event).is_err());
}

#[test]
fn invalid_icons_do_not_hide_the_applet_and_valid_icons_do_not_change_identity() {
    let mut event = named();
    let hash = "b3".repeat(32);
    for declaration in [
        tag(&["icon"]),
        tag(&["icon", "bad", "image/png"]),
        tag(&["icon", &hash, "image/svg+xml"]),
    ] {
        event.tags.push(declaration);
        assert!(parse_napplet_manifest(&event).unwrap().icon.is_none());
        event.tags.pop();
    }
    event.tags.push(tag(&["icon", &hash, "image/jpeg"]));
    let manifest = parse_napplet_manifest(&event).unwrap();
    assert_eq!(manifest.icon.unwrap().sha256, hash);
    assert_ne!(manifest.artifact_hash, hash);
    event.tags.push(tag(&["icon", &hash, "image/png"]));
    assert!(parse_napplet_manifest(&event).unwrap().icon.is_none());
}

#[test]
fn legacy_paths_and_catalog_pairs_are_checked_independently() {
    let mut event: NostrEvent = serde_json::from_str(include_str!("fixtures/legacy.json")).unwrap();
    let hash = event.tags[1][2].clone();
    for bad_tag in [
        tag(&["path", "/", &hash]),
        tag(&["path", "/index.html", &hash]),
        tag(&["path", "index.html", &hash]),
        tag(&["path", "/about.txt", &hash]),
        tag(&["path", "/stray\nfile", &hash]),
        tag(&["path", "/new", "bad"]),
        tag(&["archetype", "extra"]),
        tag(&["archetype", "feed", "NAP-100"]),
        tag(&["archetype", "-bad", "napplet:feed/open"]),
        tag(&["archetype", "feed", "napplet:feed/with?query"]),
    ] {
        event.tags.push(bad_tag);
        assert!(parse_napplet_manifest(&event).is_err());
        event.tags.pop();
    }
    event.kind = 15129;
    assert!(parse_napplet_manifest(&event).is_err());
    event.kind = 35129;
    event.tags[3][1].clear();
    assert!(parse_napplet_manifest(&event).is_err());
    event.tags.retain(|tag| tag[0] != "path");
    assert!(parse_napplet_manifest(&event).is_err());
}

#[test]
fn both_schemas_reject_an_invalid_publisher() {
    for input in [
        include_str!("fixtures/named.json"),
        include_str!("fixtures/legacy.json"),
    ] {
        let mut event: NostrEvent = serde_json::from_str(input).unwrap();
        event.pubkey.clear();
        assert_eq!(
            parse_napplet_manifest(&event).unwrap_err().code,
            Code::InvalidManifest
        );
    }
}
