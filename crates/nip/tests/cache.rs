//! Shared files, quota pressure, persisted cache corruption and web-index parity.

use kehto_nip::{
    CacheStorage, CacheStorageNappletArtifactCache as Cache, CachedCoordinate, MemoryCacheStorage,
    NAPPLET_ARTIFACT_CACHE_NAME, NappletArtifactCache, NappletArtifactCacheIndex,
    NappletCacheDiagnostic as Diagnostic, NostrEvent, OpenNappletArtifactCacheOptions as Options,
    ResolveNappletOptions, StorageEstimate, VerifiedArtifact, coordinate_key, is_coordinate_fresh,
    open_napplet_artifact_cache as open, resolve_napplet, verify_artifact, verify_blob_hash,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io,
    sync::{Arc, Mutex, MutexGuard},
};

const HTML: &[u8] = include_bytes!("fixtures/named.html");
const NAMED: &str = include_str!("fixtures/named.json");
const LEGACY: &str = include_str!("fixtures/legacy.json");
const NOW: u64 = 1_000_000;

fn event(input: &str) -> NostrEvent {
    serde_json::from_str(input).unwrap()
}

fn named() -> VerifiedArtifact {
    verify_artifact(&event(NAMED), HTML).unwrap()
}

fn load(cache: &mut Cache, input: &str, requests: &mut usize) -> VerifiedArtifact {
    let candidate = event(input);
    let options = ResolveNappletOptions::new(&candidate, |hash, _| {
        *requests += 1;
        Ok(if verify_blob_hash(HTML, hash) {
            HTML.to_vec()
        } else {
            b"About".to_vec()
        })
    })
    .with_cache(cache);
    resolve_napplet(options).unwrap()
}

#[test]
fn web_index_and_reference_counts_match_for_shared_blobs_and_named_root_snapshot() {
    let mut options = Options::new(MemoryCacheStorage::default());
    options.now = Arc::new(|| NOW);
    let mut cache = open(options).unwrap();
    let mut requests = 0;
    for input in [
        LEGACY,
        NAMED,
        include_str!("fixtures/root.json"),
        include_str!("fixtures/snapshot.json"),
        include_str!("fixtures/alias.json"),
        include_str!("fixtures/title.json"),
    ] {
        let artifact = load(&mut cache, input, &mut requests);
        assert_eq!(artifact.bytes(), HTML);
    }
    assert_eq!(requests, 2);
    let expected: NappletArtifactCacheIndex =
        serde_json::from_str(include_str!("fixtures/web-cache.json")).unwrap();
    assert_eq!(cache.snapshot_index(), &expected);
    assert_eq!(
        serde_json::to_value(cache.snapshot_index()).unwrap(),
        serde_json::from_str::<Value>(include_str!("fixtures/web-cache.json")).unwrap()
    );
    let artifact = named();
    let hash = artifact.artifact_hash();
    cache
        .touch_aggregate(artifact.d_tag(), hash, Some(NOW + 1))
        .unwrap();
    assert_eq!(cache.snapshot_index().blobs[hash].last_accessed, NOW + 1);
    cache.touch_aggregate("unknown", hash, None).unwrap();
    assert_eq!(cache.snapshot_index().updated_at, NOW + 1);
    cache.delete_blob(hash);
    assert_eq!(cache.read_blob(hash), None);
    cache.touch_aggregate(artifact.d_tag(), hash, None).unwrap();
    assert_eq!(cache.snapshot_index().updated_at, NOW);
    assert_eq!(cache.snapshot_index().blobs.len(), 1);
    load(&mut cache, NAMED, &mut requests);
    assert_eq!(requests, 3);
    assert_eq!(cache.snapshot_index(), &expected);
}

#[test]
fn coordinate_freshness_uses_explicit_clock_and_web_ttl_boundaries() {
    assert_eq!(
        coordinate_key(35129, "pub", "a:€/*'"),
        "35129:pub:a%3A%E2%82%AC%2F*'"
    );
    let mut cache = open(Options::new(MemoryCacheStorage::default())).unwrap();
    let now = cache.snapshot_index().updated_at;
    let mut hint = CachedCoordinate::new(35129, "pub", "profile", "hash", now);
    assert!(
        cache
            .get_coordinate(35129, "pub", "profile", None, false)
            .is_none()
    );
    hint.key = "forged".into();
    cache.write_coordinate(hint).unwrap();
    let (entry, fresh) = cache
        .get_coordinate(35129, "pub", "profile", None, false)
        .unwrap();
    assert!(fresh);
    assert_eq!(entry.key, "35129:pub:profile");
    assert!(is_coordinate_fresh(entry, now - 1, false));
    assert!(is_coordinate_fresh(entry, now + 900_000, false));
    assert!(!is_coordinate_fresh(entry, now + 900_001, false));
    assert!(is_coordinate_fresh(entry, now + 3_600_000, true));
    assert!(!is_coordinate_fresh(entry, now + 3_600_001, true));
    let mut custom = entry.clone();
    custom.background_ttl_ms = u64::MAX;
    cache.write_coordinate(custom).unwrap();
    assert!(
        cache
            .get_coordinate(35129, "pub", "profile", Some(u64::MAX), true)
            .unwrap()
            .1
    );
}

#[derive(Default)]
struct State {
    data: BTreeMap<String, Vec<u8>>,
    estimate: Option<StorageEstimate>,
    diagnostics: Vec<Diagnostic>,
    fail_reads: bool,
    fail_writes: usize,
    fail_writes_matching: Option<String>,
    fail_deletes: bool,
    fail_blob_deletes: bool,
    fail_estimates: bool,
}

#[derive(Clone, Default)]
struct Backend(Arc<Mutex<State>>);

impl Backend {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }

    fn options(&self) -> Options {
        let mut options = Options::new(self.clone());
        let observer = self.clone();
        options.now = Arc::new(|| NOW);
        options.on_diagnostic = Some(Arc::new(move |d| observer.state().diagnostics.push(d)));
        options
    }

    fn estimate_quota(&self, quota: u64, usage: Option<u64>) {
        self.state().estimate = Some(StorageEstimate { quota, usage });
    }
}

impl CacheStorage for Backend {
    fn read(&mut self, key: &str) -> io::Result<Option<Vec<u8>>> {
        let state = self.state();
        if state.fail_reads {
            return Err(io::Error::other("read failed"));
        }
        Ok(state.data.get(key).cloned())
    }

    fn write(&mut self, key: &str, bytes: &[u8]) -> io::Result<()> {
        let mut state = self.state();
        if state.fail_writes > 0
            && state
                .fail_writes_matching
                .as_ref()
                .is_none_or(|part| key.contains(part))
        {
            state.fail_writes -= 1;
            return Err(io::Error::other("quota exceeded"));
        }
        state.data.insert(key.to_owned(), bytes.to_vec());
        Ok(())
    }

    fn delete(&mut self, key: &str) -> io::Result<()> {
        let mut state = self.state();
        if state.fail_deletes || (state.fail_blob_deletes && key.contains("/blob/")) {
            return Err(io::Error::other("delete failed"));
        }
        state.data.remove(key);
        Ok(())
    }

    fn estimate(&mut self) -> io::Result<Option<StorageEstimate>> {
        let state = self.state();
        if state.fail_estimates {
            return Err(io::Error::other("estimates offline"));
        }
        Ok(state.estimate)
    }
}

#[test]
fn reopened_storage_never_trusts_cached_bytes_or_html() {
    let backend = Backend::default();
    let mut requests = 0;
    let artifact = load(&mut open(backend.options()).unwrap(), NAMED, &mut requests);
    let mut warm = open(backend.options()).unwrap();
    let hash = artifact.artifact_hash();
    assert_eq!(warm.snapshot_index().blobs[hash].ref_count, 1);
    load(&mut warm, NAMED, &mut requests);
    assert_eq!(requests, 1);
    for (key, value) in &mut backend.state().data {
        if key.contains("/blob/") || key.contains("/aggregate/") {
            *value = b"wrong".to_vec();
        }
    }
    let recovered = load(&mut warm, NAMED, &mut requests);
    assert_eq!(requests, 2);
    assert_eq!(recovered.bytes(), HTML);
    assert_eq!(warm.read_blob(hash).unwrap(), HTML);
    let index = format!("{NAPPLET_ARTIFACT_CACHE_NAME}/index.json");
    let mut outdated = warm.snapshot_index().clone();
    outdated.schema_version += 1;
    for broken in [serde_json::to_vec(&outdated).unwrap(), b"{".to_vec()] {
        backend.state().data.insert(index.clone(), broken);
        let mut cold = open(backend.options()).unwrap();
        assert_eq!(cold.snapshot_index().cached_size(), 0);
        // Existing bytes remain useful as an untrusted hint even without an index.
        assert_eq!(load(&mut cold, NAMED, &mut requests).bytes(), HTML);
        assert_eq!(requests, 2);
    }
}

#[test]
fn unavailable_storage_and_diagnostics_do_not_block_verified_network_results() {
    assert!(open(Options::default()).is_none());
    let backend = Backend::default();
    let mut required = backend.options();
    required.require_storage_estimate = true;
    assert!(open(required).is_none());
    backend.state().fail_reads = true;
    assert!(open(backend.options()).is_none());
    backend.state().fail_reads = false;
    backend.estimate_quota(100_000, None);
    let mut required = backend.options();
    required.require_storage_estimate = true;
    let mut cache = open(required).unwrap();
    backend.state().fail_reads = true;
    backend.state().fail_writes = 2;
    let mut requests = 0;
    let artifact = load(&mut cache, NAMED, &mut requests);
    assert_eq!(requests, 1);
    assert_eq!(artifact.bytes(), HTML);
    assert!(cache.snapshot_index().blobs.is_empty());
    assert_eq!(backend.state().fail_writes, 0);
    backend.state().fail_reads = false;
    backend.state().fail_writes = 1;
    cache.write_verified_resolution(&artifact);
    assert_eq!(cache.snapshot_index().blobs.len(), 1);
    backend.state().fail_estimates = true;
    cache.prune(None);
    backend.state().fail_estimates = false;
    backend.state().fail_deletes = true;
    cache.delete_blob(artifact.artifact_hash());
    backend.estimate_quota(1, Some(1));
    cache.prune(None);
    assert_eq!(
        backend.state().diagnostics,
        [
            Diagnostic::StorageEstimateUnavailable,
            Diagnostic::CacheOpenFailed,
            Diagnostic::CacheReadFailed,
            Diagnostic::CacheWriteFailed,
            Diagnostic::StorageEstimateUnavailable,
            Diagnostic::CacheDeleteFailed,
            Diagnostic::CachePruneFailed,
        ]
    );
}

#[test]
fn stale_versions_leave_before_current_and_active_pins_respect_hard_limit() {
    let backend = Backend::default();
    let mut cache = open(backend.options()).unwrap();
    let mut requests = 0;
    let named = load(&mut cache, NAMED, &mut requests);
    let legacy = load(&mut cache, LEGACY, &mut requests);
    let hash = named.artifact_hash();
    cache
        .touch_aggregate(legacy.d_tag(), legacy.artifact_hash(), Some(NOW + 10))
        .unwrap();
    // A newer catalog coordinate makes the more recently touched record stale.
    let hint = CachedCoordinate::new(
        legacy.event().kind,
        legacy.pubkey(),
        legacy.d_tag(),
        "new",
        NOW + 20,
    );
    cache.write_coordinate(hint).unwrap();
    backend.estimate_quota(8000, Some(6500));
    cache.prune(None);
    assert_eq!(cache.snapshot_index().aggregates.len(), 1);
    assert_eq!(cache.snapshot_index().blobs[hash].ref_count, 1);
    assert_eq!(cache.snapshot_index().blobs.len(), 1);
    cache.mark_aggregate_active(named.d_tag(), hash);
    backend.estimate_quota(5000, None);
    cache.prune(None);
    assert_eq!(cache.snapshot_index().blobs.len(), 1);
    cache.release_aggregate_active(named.d_tag(), hash);
    cache.prune(None);
    assert_eq!(cache.snapshot_index().cached_size(), 0);
    cache.mark_aggregate_active(named.d_tag(), hash);
    cache.write_verified_resolution(&named);
    assert_eq!(cache.snapshot_index().blobs.len(), 1);
    backend.estimate_quota(1000, Some(0));
    cache.prune(None);
    assert_eq!(cache.snapshot_index().cached_size(), 0);
}

#[test]
fn pressure_reclaims_orphans_and_unknown_quota_honors_fallback_budget() {
    let backend = Backend::default();
    let mut options = backend.options();
    options.unknown_budget_bytes = 0;
    let mut cache = open(options).unwrap();
    cache.write_verified_resolution(&named());
    assert_eq!(cache.snapshot_index().cached_size(), 0);
    let mut index = serde_json::to_value(cache.snapshot_index()).unwrap();
    for hash in ["a", "b"] {
        index["blobs"][hash] = json!({"size":5,"lastAccessed":NOW,"refCount":1});
    }
    backend.state().data.insert(
        format!("{NAPPLET_ARTIFACT_CACHE_NAME}/index.json"),
        serde_json::to_vec(&index).unwrap(),
    );
    let mut restored = open(backend.options()).unwrap();
    backend.estimate_quota(100_000, Some(79_999));
    restored.prune(None);
    assert_eq!(restored.snapshot_index().cached_size(), 10);
    backend.estimate_quota(100_000, Some(80_000));
    restored.prune(None);
    assert_eq!(restored.snapshot_index().cached_size(), 0);
}

#[test]
fn retry_transient_record_writes_and_report_failed_access_timestamp_updates() {
    let backend = Backend::default();
    let mut cache = open(backend.options()).unwrap();
    let artifact = named();
    for key in ["/aggregate/", "/index.json"] {
        backend.state().fail_writes_matching = Some(key.into());
        backend.state().fail_writes = 1;
        cache.write_verified_resolution(&artifact);
        assert!(backend.state().diagnostics.is_empty());
        assert_eq!(backend.state().fail_writes, 0);
        let fresh = open(backend.options()).unwrap();
        assert_eq!(fresh.snapshot_index(), cache.snapshot_index());
    }
    backend.state().fail_writes = 1;
    assert!(cache.read_blob(artifact.artifact_hash()).is_none());
    assert_eq!(backend.state().diagnostics, [Diagnostic::CacheReadFailed]);
    assert_eq!(cache.read_blob(artifact.artifact_hash()).unwrap(), HTML);
}

#[test]
fn interrupted_eviction_remains_recoverable_across_both_orphan_passes() {
    let backend = Backend::default();
    let mut cache = open(backend.options()).unwrap();
    let artifact = named();
    cache.write_verified_resolution(&artifact);
    backend.estimate_quota(1, None);
    backend.state().fail_blob_deletes = true;
    cache.prune(None);
    assert!(cache.snapshot_index().aggregates.is_empty());
    assert!(!cache.snapshot_index().blobs.is_empty());
    cache.prune(None);
    assert_eq!(
        backend.state().diagnostics,
        [Diagnostic::CachePruneFailed; 2]
    );
    backend.state().fail_blob_deletes = false;
    cache.prune(None);
    assert_eq!(cache.snapshot_index().cached_size(), 0);
    backend.estimate_quota(100_000, None);
    cache.write_verified_resolution(&artifact);
    cache.delete_blob(artifact.artifact_hash());
    backend.estimate_quota(1, None);
    cache.prune(None);
    assert_eq!(cache.snapshot_index().cached_size(), 0);

    let mut options = backend.options();
    options.on_diagnostic = None;
    backend.state().fail_reads = true;
    assert!(open(options).is_none());
}

#[test]
fn portable_cache_contract_reaches_the_host_backend_and_respects_pins() {
    let storage = Backend::default();
    storage.estimate_quota(5000, None);
    let mut native = open(storage.options()).unwrap();
    let proof = named();
    let (hash, d_tag, kind, author) = (
        proof.artifact_hash(),
        proof.d_tag(),
        proof.event().kind,
        proof.pubkey(),
    );
    let cache: &mut dyn NappletArtifactCache = &mut native;
    cache.mark_aggregate_active(d_tag, hash);
    cache.write_verified_resolution(&proof);
    cache.touch_aggregate(d_tag, hash, Some(NOW + 1)).unwrap();
    let touched = native.snapshot_index().blobs[hash].last_accessed;
    let cache: &mut dyn NappletArtifactCache = &mut native;
    let mut hint = CachedCoordinate::new(kind, author, d_tag, hash, NOW);
    hint.foreground_ttl_ms = 0;
    cache.write_coordinate(hint).unwrap();
    let foreground = cache
        .get_coordinate(kind, author, d_tag, Some(NOW + 1), false)
        .unwrap()
        .1;
    let background = cache
        .get_coordinate(kind, author, d_tag, Some(NOW + 1), true)
        .unwrap()
        .1;
    cache.prune(None);
    let pinned = cache.read_blob(hash).unwrap();
    assert_eq!(pinned, HTML);
    cache.release_aggregate_active(d_tag, hash);
    cache.prune(None);
    let released = cache.read_blob(hash).is_some();
    assert_eq!(native.snapshot_index().cached_size(), 0);
    let reopened = open(storage.options()).unwrap();
    let (pointer, fresh) = reopened
        .get_coordinate(kind, author, d_tag, Some(NOW), false)
        .unwrap();
    let mut coordinate = json!(pointer);
    coordinate["fresh"] = json!(fresh);
    let web: Value = serde_json::from_str(include_str!("fixtures/web-options.json")).unwrap();
    assert_eq!(
        json!({
            "touched":touched,"foreground":foreground,"background":background,
            "pinned":pinned.len(),"released":released,"coordinate":coordinate,
        }),
        web["controls"]
    );
}
