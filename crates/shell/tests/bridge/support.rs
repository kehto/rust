use kehto_nip::{VerifiedArtifact, verify_artifact};
use std::fs;
use std::path::Path;

pub fn artifact(name: &str) -> VerifiedArtifact {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let event = fs::read(dir.join(format!("{name}.json"))).unwrap();
    let html = if name == "nested" {
        "nested"
    } else {
        "artifact"
    };
    let bytes = fs::read(dir.join(format!("{html}.html"))).unwrap();
    verify_artifact(&serde_json::from_slice(&event).unwrap(), &bytes).unwrap()
}
