//! Trust and life cycle tests for the verified artifact boundary.

use kehto_nip::{
    ManifestFormat, NappletArtifactCache, NappletResolutionError,
    NappletResolutionErrorCode as Code, NostrEvent, ResolveNappletOptions, VerifiedArtifact,
    fetch_blob, resolve_napplet, verify_artifact,
};
use std::process::Command;

const HTML: &[u8] = include_bytes!("fixtures/named.html");
const CURRENT: &str = include_str!("fixtures/named.json");
const LEGACY: &str = include_str!("fixtures/legacy.json");

fn event(input: &str) -> NostrEvent {
    serde_json::from_str(input).unwrap()
}

#[derive(Default)]
struct Cache {
    data: Option<Vec<u8>>,
    history: Vec<&'static str>,
}

impl NappletArtifactCache for Cache {
    fn read_blob(&mut self, _: &str) -> Option<Vec<u8>> {
        self.history.push("read");
        self.data.clone()
    }
    fn delete_blob(&mut self, _: &str) {
        self.history.push("delete");
        self.data = None;
    }
    fn write_verified_resolution(&mut self, artifact: &VerifiedArtifact) {
        self.history.push("write");
        self.data = Some(artifact.bytes().to_owned());
    }
}

#[test]
fn existing_bytes_and_resolver_produce_the_same_immutable_identity() {
    for input in [
        CURRENT,
        include_str!("fixtures/root.json"),
        include_str!("fixtures/snapshot.json"),
    ] {
        let mut signed = event(input);
        let proof = verify_artifact(&signed, HTML).unwrap();
        let mut calls = Vec::new();
        let fetched = resolve_napplet(ResolveNappletOptions::new(&signed, |hash, servers| {
            calls.push(hash.to_string());
            assert_eq!(servers, ["https://blossom.example.com"]);
            Ok(HTML.to_owned())
        }))
        .unwrap();
        assert_eq!(calls, [proof.artifact_hash()]);
        assert_eq!(proof.bytes(), HTML);
        assert_eq!(proof.index_html().as_bytes(), HTML);
        assert_eq!(proof.pubkey(), signed.pubkey);
        assert_eq!(proof.catalog_id(), fetched.manifest().catalog_id);
        assert_eq!(proof.d_tag(), fetched.manifest().d_tag);
        assert_eq!(proof.manifest(), fetched.manifest());
        assert_eq!(proof.files()["/index.html"], HTML);
        assert_eq!(proof.manifest().requires, ["relay"]);
        assert_eq!(proof.manifest().optional, ["theme"]);
        signed.tags.clear();
        assert_ne!(proof.event().tags, signed.tags);
        let debug = format!("{proof:?}");
        assert!(debug.contains(&proof.event().id));
        assert!(!debug.contains("<html>"));
        assert_eq!(
            verify_artifact(proof.event(), b"lie").unwrap_err().code,
            Code::BlobHashMismatch
        );
    }
}

#[test]
fn check_signature_and_aggregate_before_cache_or_network() {
    let mut invalid = event(CURRENT);
    invalid.content.push('!');
    assert_eq!(
        verify_artifact(&invalid, HTML).unwrap_err().code,
        Code::InvalidSignature
    );
    for (input, code) in [
        (invalid, Code::InvalidSignature),
        (
            event(include_str!("fixtures/mismatch.json")),
            Code::AggregateMismatch,
        ),
        (
            event(include_str!("fixtures/invalid.json")),
            Code::InvalidManifest,
        ),
    ] {
        let mut cache = Cache {
            data: Some(HTML.to_owned()),
            ..Default::default()
        };
        let request = ResolveNappletOptions::new(&input, |_, _| panic!("premature fetch"))
            .with_cache(&mut cache);
        assert_eq!(resolve_napplet(request).unwrap_err().code, code);
        assert!(cache.history.is_empty());
    }
    assert_eq!(
        verify_artifact(&event(LEGACY), HTML).unwrap_err().code,
        Code::InvalidManifest
    );
    let bad_utf = event(include_str!("fixtures/badutf.json"));
    assert!(
        verify_artifact(&bad_utf, &[0xff])
            .unwrap_err()
            .message
            .contains("UTF-8")
    );
}

#[test]
fn corrupt_cache_is_removed_and_gateway_is_reverified() {
    let mut cache = Cache {
        data: Some(b"lie".to_vec()),
        ..Default::default()
    };
    let signed = event(CURRENT);
    let request =
        ResolveNappletOptions::new(&signed, |_, _| Ok(b"lie".to_vec())).with_cache(&mut cache);
    assert_eq!(
        resolve_napplet(request).unwrap_err().code,
        Code::BlobHashMismatch
    );
    assert_eq!(cache.history, ["read", "delete"]);
    let request =
        ResolveNappletOptions::new(&signed, |_, _| Ok(HTML.to_vec())).with_cache(&mut cache);
    resolve_napplet(request).unwrap();
    let request = ResolveNappletOptions::new(&signed, |_, _| panic!("warm cache fetched"))
        .with_cache(&mut cache);
    let proof = resolve_napplet(request).unwrap();
    assert_eq!(proof.bytes(), HTML);
    assert_eq!(
        cache.history,
        ["read", "delete", "read", "write", "read", "write"]
    );
}

#[test]
fn blossom_fallback_uses_only_matching_bytes() {
    let servers = vec![
        "https://offline.example".into(),
        "https://liar.example/".into(),
        "https://ok.example".into(),
    ];
    let hash = &event(CURRENT).tags[1][1];
    let mut requests = Vec::new();
    let bytes = fetch_blob(&servers, hash, |url| {
        requests.push(url.to_string());
        match requests.len() {
            1 => Err(()),
            2 => Ok(b"lie".to_vec()),
            _ => Ok(HTML.to_vec()),
        }
    })
    .unwrap();
    assert_eq!(bytes, HTML);
    assert_eq!(requests[1], format!("https://liar.example/{hash}"));
    let error = fetch_blob(&servers, hash, |_| Ok::<_, ()>(b"lie".to_vec())).unwrap_err();
    assert_eq!(error.code, Code::BlobUnavailable);
    assert!(error.message.contains("https://liar.example"));
    assert!(error.message.contains("do not match sha256"));
    let error = fetch_blob(&servers, hash, |_| Err(())).unwrap_err();
    assert_eq!(error.message, format!("no server served blob {hash}"));
    let error = resolve_napplet(ResolveNappletOptions::new(&event(CURRENT), |_, _| {
        Err(NappletResolutionError::new(
            Code::BlobUnavailable,
            "offline",
        ))
    }))
    .unwrap_err();
    assert_eq!(error.to_string(), "offline");
}

#[test]
fn aggregate_files_and_index_aliases_are_checked_individually() {
    let legacy = event(LEGACY);
    let alias = event(include_str!("fixtures/alias.json"));
    let missing = event(include_str!("fixtures/missing.json"));
    let resolve = |input: &NostrEvent| {
        resolve_napplet(ResolveNappletOptions::new(input, |hash, _| {
            if hash == legacy.tags[1][2] {
                Ok(HTML.to_vec())
            } else {
                Ok(b"About".to_vec())
            }
        }))
    };
    let result = resolve(&legacy).unwrap();
    assert_eq!(result.files()["/about.txt"], b"About");
    assert_eq!(result.bytes(), HTML);
    assert_eq!(result.manifest().format, ManifestFormat::Legacy);
    assert_ne!(result.artifact_hash(), legacy.tags[1][2]);
    assert_eq!(resolve(&alias).unwrap().bytes(), HTML);
    assert_eq!(resolve(&missing).unwrap_err().code, Code::MissingIndex);
    let mut cache = Cache::default();
    let poisoned =
        ResolveNappletOptions::new(&legacy, |_, _| Ok(HTML.to_vec())).with_cache(&mut cache);
    assert_eq!(
        resolve_napplet(poisoned).unwrap_err().code,
        Code::BlobHashMismatch
    );
    assert_eq!(cache.history, ["read", "read"]);
}

#[test]
fn legacy_warning_only_after_success_and_once_per_process() {
    const MODE: &str = "KEHTO_TEST_WARNING_MODE";
    if let Ok(mode) = std::env::var(MODE) {
        let current = event(CURRENT);
        let legacy = event(include_str!("fixtures/alias.json"));
        let artifact = resolve_napplet(ResolveNappletOptions::new(&current, |_, _| {
            Ok(HTML.to_vec())
        }))
        .unwrap();
        assert_eq!(artifact.artifact_hash(), artifact.manifest().aggregate_hash);
        if mode == "getter" {
            #[expect(
                deprecated,
                reason = "exercise the web output alias and its migration warning"
            )]
            for _ in 0..2 {
                assert_eq!(artifact.aggregate_hash(), artifact.artifact_hash());
            }
        }
        resolve_napplet(ResolveNappletOptions::new(&legacy, |_, _| {
            Ok(b"lie".to_vec())
        }))
        .unwrap_err();
        if mode == "legacy" {
            for _ in 0..2 {
                resolve_napplet(ResolveNappletOptions::new(
                    &legacy,
                    |_, _| Ok(HTML.to_vec()),
                ))
                .unwrap();
            }
        }
        return;
    }
    for (mode, count) in [("current", 0), ("legacy", 1), ("getter", 0)] {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "legacy_warning_only_after_success_and_once_per_process",
                "--nocapture",
            ])
            .env(MODE, mode)
            .output()
            .unwrap();
        assert!(output.status.success());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(
            stderr.matches("KEHTO_COMPAT_LEGACY_MANIFEST").count(),
            count
        );
        assert_eq!(
            stderr.matches("KEHTO_COMPAT_AGGREGATE_HASH").count(),
            usize::from(mode == "getter")
        );
        if mode == "getter" {
            assert!(stderr.contains("artifact_hash()"));
            assert!(stderr.contains("once per process"));
            assert!(!stderr.contains("<html>"));
        }
        if count == 1 {
            assert!(stderr.contains("@napplet/vite-plugin >=0.15"));
            assert!(stderr.contains("once per process"));
            assert!(!stderr.contains("<html>"));
        }
    }
}
