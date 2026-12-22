//! Trust and life cycle tests for the verified artifact boundary.

use kehto_nip::{
    CacheStorage, CacheStorageNappletArtifactCache, ManifestFormat, MemoryCacheStorage,
    NappletResolutionError, NappletResolutionErrorCode as Code, NostrEvent,
    OpenNappletArtifactCacheOptions, PublicationText, ResolveNappletOptions, fetch_blob,
    open_napplet_artifact_cache, resolve_napplet, resolve_napplet_with_text, verify_artifact,
};
use std::{
    io,
    process::Command,
    sync::{Arc, Mutex},
};

const HTML: &[u8] = include_bytes!("fixtures/named.html");
const CURRENT: &str = include_str!("fixtures/named.json");
const LEGACY: &str = include_str!("fixtures/legacy.json");

fn event(input: &str) -> NostrEvent {
    serde_json::from_str(input).unwrap()
}

// Host storage records only blob operations so the resolver's verification
// order is independent of index reads and cache maintenance.
#[derive(Default)]
struct ObservedStorage {
    data: MemoryCacheStorage,
    history: Arc<Mutex<Vec<&'static str>>>,
}

impl CacheStorage for ObservedStorage {
    fn read(&mut self, key: &str) -> io::Result<Option<Vec<u8>>> {
        if key.contains("/blob/") {
            self.history.lock().unwrap().push("read");
        }
        self.data.read(key)
    }
    fn delete(&mut self, key: &str) -> io::Result<()> {
        if key.contains("/blob/") {
            self.history.lock().unwrap().push("delete");
        }
        self.data.delete(key)
    }
    fn write(&mut self, key: &str, bytes: &[u8]) -> io::Result<()> {
        if key.contains("/blob/") {
            self.history.lock().unwrap().push("write");
        }
        self.data.write(key, bytes)
    }
}

fn observed_cache(
    initial: Option<&[u8]>,
) -> (
    CacheStorageNappletArtifactCache,
    Arc<Mutex<Vec<&'static str>>>,
) {
    let mut storage = ObservedStorage::default();
    let history = storage.history.clone();
    if let Some(bytes) = initial {
        let hash = verify_artifact(&event(CURRENT), HTML).unwrap();
        let key = format!(
            "{}/blob/{}",
            kehto_nip::NAPPLET_ARTIFACT_CACHE_NAME,
            hash.artifact_hash()
        );
        storage.data.write(&key, bytes).unwrap();
    }
    let cache = open_napplet_artifact_cache(OpenNappletArtifactCacheOptions::new(storage)).unwrap();
    (cache, history)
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
        let (mut cache, history) = observed_cache(Some(HTML));
        let request = ResolveNappletOptions::new(&input, |_, _| panic!("premature fetch"))
            .with_cache(&mut cache);
        assert_eq!(resolve_napplet(request).unwrap_err().code, code);
        assert!(history.lock().unwrap().is_empty());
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
    let (mut cache, history) = observed_cache(Some(b"lie"));
    let signed = event(CURRENT);
    let request =
        ResolveNappletOptions::new(&signed, |_, _| Ok(b"lie".to_vec())).with_cache(&mut cache);
    assert_eq!(
        resolve_napplet(request).unwrap_err().code,
        Code::BlobHashMismatch
    );
    assert_eq!(*history.lock().unwrap(), ["read", "delete"]);
    let request =
        ResolveNappletOptions::new(&signed, |_, _| Ok(HTML.to_vec())).with_cache(&mut cache);
    resolve_napplet(request).unwrap();
    let request = ResolveNappletOptions::new(&signed, |_, _| panic!("warm cache fetched"))
        .with_cache(&mut cache);
    let proof = resolve_napplet(request).unwrap();
    assert_eq!(proof.bytes(), HTML);
    assert_eq!(
        *history.lock().unwrap(),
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
    let fetch = |hash: &str, _: &[String]| {
        if hash == legacy.tags[1][2] {
            Ok(HTML.to_vec())
        } else {
            Ok(b"About".to_vec())
        }
    };
    let resolve = |input: &NostrEvent| resolve_napplet(ResolveNappletOptions::new(input, fetch));
    let result = resolve(&legacy).unwrap();
    assert_eq!(result.files()["/about.txt"], b"About");
    assert_eq!(result.bytes(), HTML);
    assert_eq!(result.manifest().format, ManifestFormat::Legacy);
    assert_ne!(result.artifact_hash(), legacy.tags[1][2]);
    assert_eq!(resolve(&alias).unwrap().bytes(), HTML);
    for input in [&legacy, &alias] {
        let options = ResolveNappletOptions::new(input, fetch);
        let proof = resolve_napplet_with_text(options, PublicationText::Web).unwrap();
        assert_eq!(proof.bytes(), HTML);
        assert_eq!(proof.manifest().format, ManifestFormat::Legacy);
    }
    assert_eq!(resolve(&missing).unwrap_err().code, Code::MissingIndex);
    let (mut cache, history) = observed_cache(None);
    let poisoned =
        ResolveNappletOptions::new(&legacy, |_, _| Ok(HTML.to_vec())).with_cache(&mut cache);
    assert_eq!(
        resolve_napplet(poisoned).unwrap_err().code,
        Code::BlobHashMismatch
    );
    assert_eq!(*history.lock().unwrap(), ["read", "read"]);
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

#[test]
fn web_decode_callback_sees_exact_signed_bytes_after_the_last_hash_check() {
    use serde_json::{Value, json};
    let web: Value = serde_json::from_str(include_str!("fixtures/web-options.json")).unwrap();
    let bom = [b"\xef\xbb\xbf".as_slice(), HTML].concat();
    let signed = event(include_str!("fixtures/bom.json"));
    let trace = Mutex::new(Vec::new());
    let resolved = resolve_napplet(
        ResolveNappletOptions::new(&signed, |hash, servers| {
            trace
                .lock()
                .unwrap()
                .push(json!({"hash":hash,"servers":servers}));
            Ok(bom.clone())
        })
        .with_text_decode(|bytes| {
            trace
                .lock()
                .unwrap()
                .push(json!({"bytes":hex::encode(bytes)}));
            let original = std::str::from_utf8(bytes).unwrap();
            Ok(original.strip_prefix('\u{feff}').unwrap().to_owned())
        }),
    )
    .unwrap();
    assert_eq!(json!(trace.into_inner().unwrap()), web["trace"]);
    assert_eq!(resolved.index_html(), web["indexHtml"]);
    assert_eq!(resolved.bytes(), bom);
    for proof in [
        verify_artifact(&signed, &bom).unwrap(),
        resolve_napplet(
            ResolveNappletOptions::new(&signed, |_, _| Ok(bom.clone()))
                .with_text_decode(|bytes| Ok(std::str::from_utf8(bytes).unwrap().to_owned())),
        )
        .unwrap(),
    ] {
        assert_eq!(proof.index_html(), web["indexHtml"]);
        assert_eq!(proof.bytes(), bom);
    }
}

#[test]
fn decoder_errors_and_substituted_documents_cannot_reach_the_cache_or_shell() {
    let signed = event(CURRENT);
    let (mut cache, history) = observed_cache(None);
    let changed = ResolveNappletOptions::new(&signed, |_, _| Ok(HTML.to_vec()))
        .with_text_decode(|_| Ok("<script>changed()</script>".into()))
        .with_cache(&mut cache);
    assert_eq!(
        resolve_napplet(changed).unwrap_err().code,
        Code::InvalidManifest
    );
    let rejected = ResolveNappletOptions::new(&signed, |_, _| Ok(HTML.to_vec()))
        .with_cache(&mut cache)
        .with_text_decode(|_| {
            Err(NappletResolutionError::new(
                Code::InvalidManifest,
                "host rejected the entry",
            ))
        });
    assert_eq!(
        resolve_napplet(rejected).unwrap_err().message,
        "host rejected the entry"
    );
    assert_eq!(*history.lock().unwrap(), ["read", "read"]);
    let bad = event(include_str!("fixtures/badutf.json"));
    for (event, code) in [
        (&signed, Code::BlobHashMismatch),
        (&bad, Code::InvalidManifest),
    ] {
        let options = ResolveNappletOptions::new(event, |_, _| Ok(vec![0xff]))
            .with_text_decode(|_| panic!("untrusted or malformed bytes reached the decoder"));
        assert_eq!(resolve_napplet(options).unwrap_err().code, code);
    }
}

#[test]
fn web_decoding_preserves_verified_bytes_and_strict_cache_reads() {
    let bad = event(include_str!("fixtures/badutf.json"));
    let (mut cache, history) = observed_cache(None);
    let options = ResolveNappletOptions::new(&bad, |_, _| Ok(vec![0xff])).with_cache(&mut cache);
    let proof = resolve_napplet_with_text(options, PublicationText::Utf8Replacement).unwrap();
    assert_eq!(proof.bytes(), &[0xff]);
    assert_eq!(proof.artifact_hash(), bad.tags[0][1]);
    assert_eq!(proof.index_html(), "\u{fffd}");
    assert_eq!(*history.lock().unwrap(), ["read", "write"]);

    let strict =
        ResolveNappletOptions::new(&bad, |_, _| panic!("cache hit")).with_cache(&mut cache);
    assert_eq!(
        resolve_napplet(strict).unwrap_err().code,
        Code::InvalidManifest
    );
    let warm = ResolveNappletOptions::new(&bad, |_, _| panic!("cache hit")).with_cache(&mut cache);
    let second = resolve_napplet_with_text(warm, PublicationText::Utf8Replacement).unwrap();
    assert_eq!(second.index_html(), proof.index_html());
    assert_eq!(second.bytes(), proof.bytes());
}

#[test]
fn web_decoding_keeps_signature_digest_and_custom_decoder_boundaries() {
    let web = PublicationText::Utf8Replacement;
    let mut bad = event(include_str!("fixtures/badutf.json"));
    let wrong = ResolveNappletOptions::new(&bad, |_, _| Ok(vec![0xfe]));
    assert_eq!(
        resolve_napplet_with_text(wrong, web).unwrap_err().code,
        Code::BlobHashMismatch
    );

    let custom = ResolveNappletOptions::new(&bad, |_, _| Ok(vec![0xff]))
        .with_text_decode(|_| panic!("custom decoder received malformed UTF-8"));
    let error = resolve_napplet_with_text(custom, web).unwrap_err();
    assert!(error.message.contains("custom decoder"));

    bad.content.push('!');
    let forged = ResolveNappletOptions::new(&bad, |_, _| panic!("invalid signature"));
    assert_eq!(
        resolve_napplet_with_text(forged, web).unwrap_err().code,
        Code::InvalidSignature
    );
}
