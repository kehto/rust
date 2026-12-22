//! Async fallback order, cache revalidation and cancellation.

use kehto_nip::{
    CacheStorageNappletArtifactCache as Cache, MemoryCacheStorage, NappletResolutionError,
    NappletResolutionErrorCode as Code, NostrEvent, OpenNappletArtifactCacheOptions,
    PublicationText, ResolutionResult, ResolveNappletOptions, VerifiedArtifact, fetch_blob_async,
    open_napplet_artifact_cache, resolve_napplet_async, resolve_napplet_async_with_text,
    resolve_napplet_with_text, verify_artifact,
};
use std::{
    collections::VecDeque,
    future::pending,
    pin::pin,
    task::{Context, Poll, Waker},
};

const HTML: &[u8] = include_bytes!("fixtures/named.html");

fn event() -> NostrEvent {
    serde_json::from_str(include_str!("fixtures/named.json")).unwrap()
}

fn poll_once<F: Future>(f: F) -> Poll<F::Output> {
    let mut context = Context::from_waker(Waker::noop());
    pin!(f).poll(&mut context)
}

fn ready<T>(poll: Poll<T>) -> T {
    let Poll::Ready(value) = poll else {
        panic!("expected an immediate response")
    };
    value
}

#[test]
fn asynchronous_server_attempts_match_web_order_and_verify_each_response() {
    let named = event();
    let proof = verify_artifact(&named, HTML).unwrap();
    let hash = proof.artifact_hash();
    let servers = [
        "https://offline".into(),
        "https://wrong/".into(),
        "https://good/".into(),
    ];
    for count in 0..=servers.len() {
        let mut urls = Vec::new();
        let response = ready(poll_once(fetch_blob_async(
            &servers[..count],
            hash,
            async |url| {
                urls.push(url.to_owned());
                match urls.len() {
                    1 => Err("offline"),
                    2 => Ok(b"wrong".to_vec()),
                    _ => Ok(HTML.to_vec()),
                }
            },
        )));
        let expected: Vec<_> = servers[..count]
            .iter()
            .map(|base| format!("{}/{hash}", base.trim_end_matches('/')))
            .collect();
        assert_eq!(urls, expected);
        if count == servers.len() {
            assert_eq!(response.unwrap(), HTML);
        } else {
            let error = response.unwrap_err();
            assert_eq!(error.code, Code::BlobUnavailable);
            assert_eq!(error.message.contains("https://wrong"), count == 2);
        }
    }
}

enum Reply {
    Bytes(&'static [u8]),
    Offline,
    Pending,
}

fn run(
    event: &NostrEvent,
    cache: &mut Cache,
    replies: &mut VecDeque<Reply>,
    decodes: &mut u32,
) -> Poll<ResolutionResult<VerifiedArtifact>> {
    let options = ResolveNappletOptions::new_async(event, async |hash, _| {
        assert_eq!(hash.len(), 64);
        match replies.pop_front().expect("unexpected network request") {
            Reply::Bytes(bytes) => Ok(bytes.to_vec()),
            Reply::Offline => Err(NappletResolutionError::new(
                Code::BlobUnavailable,
                "offline",
            )),
            Reply::Pending => pending().await,
        }
    })
    .with_cache(cache)
    .with_text_decode(|bytes| {
        *decodes += 1;
        assert_eq!(bytes, HTML);
        Ok(String::from_utf8(bytes.to_vec()).unwrap())
    });
    poll_once(resolve_napplet_async(options))
}

#[test]
fn cancellation_and_failed_legacy_downloads_never_commit_partial_results() {
    let mut cache = open_napplet_artifact_cache(OpenNappletArtifactCacheOptions::new(
        MemoryCacheStorage::default(),
    ))
    .unwrap();
    let mut decodes = 0;
    let mut altered = event();
    altered.tags.clear();
    let mut none = VecDeque::new();
    assert_eq!(
        ready(run(&altered, &mut cache, &mut none, &mut decodes))
            .unwrap_err()
            .code,
        Code::InvalidSignature
    );
    let signed: NostrEvent = serde_json::from_str(include_str!("fixtures/legacy.json")).unwrap();
    for (reply, expected) in [
        (Reply::Pending, None),
        (Reply::Offline, Some(Code::BlobUnavailable)),
        (Reply::Bytes(b"wrong"), Some(Code::BlobHashMismatch)),
    ] {
        let mut downloads = VecDeque::from([Reply::Bytes(HTML), reply]);
        let result = run(&signed, &mut cache, &mut downloads, &mut decodes);
        if let Some(code) = expected {
            assert_eq!(ready(result).unwrap_err().code, code);
        } else {
            assert!(result.is_pending());
        }
        assert!(downloads.is_empty());
        assert_eq!(cache.snapshot_index().cached_size(), 0);
    }
    assert_eq!(decodes, 0);
    let mut downloads = VecDeque::from([Reply::Bytes(HTML), Reply::Bytes(b"About")]);
    let first = ready(run(&signed, &mut cache, &mut downloads, &mut decodes)).unwrap();
    assert_eq!(first.files()["/about.txt"], b"About");
    assert!(downloads.is_empty());
    let warm = ready(run(&event(), &mut cache, &mut downloads, &mut decodes)).unwrap();
    assert_eq!(warm.bytes(), HTML);
    assert_eq!(decodes, 2);
    assert_eq!(
        cache.snapshot_index().blobs[warm.artifact_hash()].ref_count,
        2
    );
}

#[test]
fn asynchronous_web_decoding_matches_text_decoder_after_verification() {
    let web = PublicationText::Web;
    let bad: NostrEvent = serde_json::from_str(include_str!("fixtures/badutf.json")).unwrap();
    let options = ResolveNappletOptions::new_async(&bad, async |_, _| Ok(vec![0xff]));
    let proof = ready(poll_once(resolve_napplet_async_with_text(options, web))).unwrap();
    assert_eq!(proof.bytes(), &[0xff]);
    assert_eq!(proof.index_html(), "\u{fffd}");
    let strict = ResolveNappletOptions::new_async(&bad, async |_, _| Ok(vec![0xff]));
    assert_eq!(
        ready(poll_once(resolve_napplet_async(strict)))
            .unwrap_err()
            .code,
        Code::InvalidManifest
    );

    let bom: NostrEvent = serde_json::from_str(include_str!("fixtures/bom.json")).unwrap();
    let bytes = [b"\xef\xbb\xbf".as_slice(), HTML].concat();
    let options = ResolveNappletOptions::new_async(&bom, async |_, _| Ok(bytes.clone()));
    let proof = ready(poll_once(resolve_napplet_async_with_text(options, web))).unwrap();
    assert_eq!(proof.index_html().as_bytes(), HTML);
    assert_eq!(proof.bytes(), bytes);
}

#[test]
fn signed_manifest_text_policy_applies_before_transport_and_preserves_input() {
    #[derive(serde::Deserialize)]
    struct Case {
        name: String,
        strict: bool,
        web: bool,
        event: NostrEvent,
    }

    let cases: Vec<Case> = serde_json::from_str(include_str!("fixtures/web-text.json")).unwrap();
    for case in cases {
        let event = &case.event;
        assert_eq!(
            verify_artifact(event, HTML).is_ok(),
            case.strict,
            "{}",
            case.name
        );
        for (text, accepted) in [
            (PublicationText::Strict, case.strict),
            (PublicationText::Utf8Replacement, case.strict),
            (PublicationText::Web, case.web),
        ] {
            let mut reads = 0;
            let mut fetch = || {
                reads += 1;
                Ok(HTML.to_vec())
            };
            let sync = ResolveNappletOptions::new(event, |_, _| fetch());
            let first = resolve_napplet_with_text(sync, text);
            let asynchronous = ResolveNappletOptions::new_async(event, async |_, _| fetch());
            let second = ready(poll_once(resolve_napplet_async_with_text(
                asynchronous,
                text,
            )));
            assert_eq!(reads, if accepted { 2 } else { 0 }, "{}", case.name);
            for result in [first, second] {
                if accepted {
                    let proof = result.unwrap();
                    assert_eq!(proof.manifest().description.as_ref(), Some(&event.content));
                    assert_eq!(proof.event(), event);
                    assert_eq!(proof.bytes(), HTML);
                } else {
                    assert_eq!(result.unwrap_err().code, Code::InvalidManifest);
                }
            }
        }
    }
}
