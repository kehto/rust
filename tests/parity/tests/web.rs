//! Replays deterministic traces captured from the pinned kehto/web build.

use kehto_nip::{NostrEvent, VerifiedArtifact, verify_artifact};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

#[path = "traces/boundaries.rs"]
mod boundaries;
#[path = "traces/host.rs"]
mod host;
#[path = "traces/policy.rs"]
mod policy;
#[path = "traces/relay.rs"]
mod relay;
#[path = "traces/storage.rs"]
mod storage;

const HTML: &[u8] = include_bytes!("../../../crates/nip/tests/fixtures/named.html");

fn event(name: &str) -> NostrEvent {
    let source = match name {
        "named" => include_str!("../../../crates/nip/tests/fixtures/named.json"),
        "root" => include_str!("../../../crates/nip/tests/fixtures/root.json"),
        "snapshot" => include_str!("../../../crates/nip/tests/fixtures/snapshot.json"),
        _ => panic!("unknown signed fixture {name}"),
    };
    serde_json::from_str(source).unwrap()
}

fn verified(name: &str) -> VerifiedArtifact {
    verify_artifact(&event(name), HTML).unwrap()
}

fn trace<T: DeserializeOwned>(key: &str) -> T {
    let mut snapshot: Value =
        serde_json::from_str(include_str!("../fixtures/behavior.json")).unwrap();
    serde_json::from_value(snapshot[key].take()).unwrap()
}

#[test]
fn signed_artifacts_produce_the_same_principals() {
    let expected: Value = trace("verified");
    for name in ["named", "root", "snapshot"] {
        let artifact = verified(name);
        assert_eq!(
            json!({
                "dTag": artifact.d_tag(),
                "hash": artifact.artifact_hash(),
                "catalogId": artifact.catalog_id(),
            }),
            expected[name],
            "{name}"
        );
        assert_eq!(artifact.bytes(), HTML);
        assert!(verify_artifact(artifact.event(), &HTML[..HTML.len() - 1]).is_err());
    }
}
