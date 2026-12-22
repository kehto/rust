//! Host record tests. Topic values come from the web package.

use kehto_shell::{AudioManager, TOPICS, random_uuid};
use serde_json::Value;

#[test]
fn command_topics_match_web() {
    let web: Value = serde_json::from_str(include_str!("fixtures/web-shell.json")).unwrap();
    assert_eq!(serde_json::to_value(TOPICS).unwrap(), web["topics"]);
}

#[test]
fn unique_v4_ids() {
    let a = random_uuid();
    assert_ne!(a, random_uuid());
    let id = uuid::Uuid::parse_str(&a).unwrap();
    assert_eq!(id.get_version(), Some(uuid::Version::Random));
    assert_eq!(id.get_variant(), uuid::Variant::RFC4122);
}

#[test]
fn player_state_tracks_lifetime_and_does_not_emit_obsolete_events() {
    let mut players = AudioManager::default();
    players.unregister("missing");
    players.update_state("missing", "Ignored");
    players.mute("missing", true);
    assert_eq!(players.version(), 0);
    players.register("a", "music", "Concert");
    players.register("b", "talk", "Today");
    players.mute("a", true);
    players.update_state("a", "New title");
    assert_eq!(players.version(), 4);
    assert_eq!(players.count(), 2);
    assert_eq!(players.get("a").unwrap().title, "New title");
    assert!(players.get_sources()["a"].muted);
    assert!(!players.get_sources()["b"].muted);
    players.register("a", "music", "Replacement");
    assert!(!players.get("a").unwrap().muted);
    players.unregister("a");
    assert!(!players.has("a"));
    assert_eq!(players.version(), 6);
    players.clear();
    assert_eq!(players.count(), 0);
    assert_eq!(players.version(), 0);
}
