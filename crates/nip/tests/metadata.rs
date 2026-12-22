//! Manifest metadata from NIP-5D PR 2303 and the Kehto web media/source tests.

use kehto_nip::{
    PresentationMedia, PresentationMediaFormat as Format, PresentationMediaKind as Kind,
    is_source_location, parse_presentation_media, parse_source_metadata,
    sniff_presentation_media_format, verify_presentation_media_bytes,
};
use serde_json::json;
use sha2::{Digest, Sha256};

fn tag(fields: &[&str]) -> Vec<String> {
    fields.iter().copied().map(String::from).collect()
}

#[test]
fn repository_locations_use_git_and_nip34_syntax() {
    // Includes the npub and NIP-05 examples in NIP-34 §Nostr Clone URL format
    // and a kind-30617 coordinate encoded by nostr-tools.nip19.naddrEncode.
    for source in [
        "https://git.example.com/owner/napplet.git",
        "http://git.example.com/owner/napplet.git",
        "ssh://git@git.example.com/owner/napplet.git",
        "git@git.example.com:owner/napplet.git",
        "git.example.com:owner/napplet.git",
        "git://git.example.com/owner/napplet.git",
        "nostr://naddr1qvzqqqrhnypzqne4t0wt0nq27u5w70xwh9s4myrgfw6m9jjlskdtpu9hqsr4sud2qqz8yetsdu8h9j9u",
        "nostr://npub15qydau2hjma6ngxkl2cyar74wzyjshvl65za5k5rl69264ar2exs5cyejr/my%20%F0%9F%9A%80%20repo",
        "nostr://danconwaydev.com/ws%3A%2F%2Flocalhost%3A7334/my-local-only-repo",
        "nostr://danconwaydev.com/relay.ngit.dev/ngit",
    ] {
        assert!(is_source_location(source), "{source}");
    }
    for source in [
        "",
        " ",
        "file:///home/dev/applet",
        "file:/home/dev/applet",
        "nostr:npub1bad",
        "javascript:alert(0)",
        "data:text/html,test",
        "https://cdn.example.com/repo\0name",
        "C:\\applet",
        "c:/applet",
        "nostr://",
        "ftp://example.com/applet.git",
        "owner/napplet",
        "git@host",
        "@host:applet",
        "git@git.example.com:has space",
        "nostr://host/id#fragment",
        "nostr://danconwaydev.com/%GG",
        "nostr://danconwaydev.com//repo",
        "nostr://danconwaydev.com/a/b/c",
        "nostr://npub1bad/repo",
        // Web 0.8.1 accepts this kind-30023 article. The draft requires kind 30617.
        "nostr://naddr1qqxnzd3cxqmrzv3exgmr2wfeqgsxu35yyt0mwjjh8pcz4zprhxegz69t4wr9t74vk6zne58wzh0waycrqsqqqa28pjfdhz",
    ] {
        assert!(!is_source_location(source), "{source}");
    }
}

#[test]
fn source_repeat_or_malformation_only_hides_affected_fields() {
    let source = tag(&["source", "git@git.example.com:owner/napplet.git"]);
    let commit = tag(&["source-commit", &"ab".repeat(20)]);
    let archive = tag(&[
        "source-archive",
        "https://cdn.example.com/source.tar.gz",
        &"cd".repeat(32),
        "application/gzip",
    ]);
    let metadata = parse_source_metadata(&[source.clone(), commit.clone(), archive.clone()]);
    assert_eq!(metadata.source.as_ref(), Some(&source[1]));
    assert_eq!(metadata.source_commit.as_ref(), Some(&commit[1]));
    assert_eq!(metadata.source_archive.unwrap().sha256, archive[2]);
    assert!(
        parse_source_metadata(&[source.clone(), source.clone(), commit.clone()])
            .source_commit
            .is_none()
    );
    assert!(
        parse_source_metadata(&[source.clone(), commit.clone(), commit.clone()])
            .source_commit
            .is_none()
    );
    let sha256_pin = tag(&["source-commit", &"ed".repeat(32)]);
    assert_eq!(
        parse_source_metadata(&[source, sha256_pin.clone()])
            .source_commit
            .as_ref(),
        Some(&sha256_pin[1])
    );
    assert!(
        parse_source_metadata(&[archive.clone(), archive.clone()])
            .source_archive
            .is_none()
    );
    assert!(
        parse_source_metadata(&[tag(&["source-archive", "https://example.com/data"])])
            .source_archive
            .is_none()
    );
    for (field, bad) in [
        (1, "http://cdn.example.com/archive"),
        (1, "https:example.com/archive"),
        (1, "https:///example.com/archive"),
        (1, "https://@example.com/archive"),
        (1, "https://example.com/archive\n"),
        (1, "https://example.com/a b"),
        (1, "https://user:pw@example.com/archive"),
        (1, "https://example.com/archive#fragment"),
        (1, "not a URL"),
        (2, "wrong"),
        (3, "gzip"),
        (3, "text/foo/bar"),
    ] {
        let mut malformed = archive.clone();
        malformed[field] = bad.into();
        assert!(parse_source_metadata(&[malformed]).source_archive.is_none());
    }
}

#[test]
fn media_fields_preserve_order_and_drop_ambiguous_values() {
    let hash = "c".repeat(64);
    let other = "d".repeat(64);
    let x = format!("x {hash}");
    let second = format!("x {other}");
    let media = parse_presentation_media(&[
        tag(&[
            "screenshot",
            "alt The puzzle board",
            &x,
            "m image/png",
            "dim 1200x750",
            "size 184320",
        ]),
        tag(&["screenshot", &second]),
        tag(&[
            "preview",
            &x,
            "m video/webm",
            "dim 960x600",
            "duration 8.5",
            "alt Building a bridge",
        ]),
    ]);
    assert_eq!(
        serde_json::to_value(media).unwrap(),
        json!({
            "screenshots": [
                {"sha256":hash,"mimeType":"image/png","dim":{"width":1200,"height":750},"size":184320,"alt":"The puzzle board"},
                {"sha256":other}
            ],
            "preview": {"sha256":hash,"mimeType":"video/webm","dim":{"width":960,"height":600},"duration":8.5,"alt":"Building a bridge"}
        })
    );
    let result = parse_presentation_media(&[
        tag(&["screenshot"]),
        tag(&["screenshot", "x bad"]),
        tag(&["screenshot", &x, &x]),
        tag(&["screenshot", &x, "m image/svg+xml"]),
        tag(&["screenshot", &x, "m video/webm"]),
        tag(&[
            "screenshot",
            &second,
            "m image/png",
            "m image/png",
            "dim 0x10",
            "size -1",
            "alt  ",
            "size",
            "duration 3",
        ]),
        tag(&["preview", &x]),
        tag(&["preview", &second]),
    ]);
    assert_eq!(
        serde_json::to_value(result).unwrap(),
        json!({"screenshots":[{"sha256":other}]})
    );
    for field in ["dim bad", "dim baddatax10", "dim 10xbad"] {
        let media = parse_presentation_media(&[tag(&["screenshot", &x, field])]);
        assert_eq!(media.screenshots[0].dim, None);
    }
    for field in ["duration 05", "duration 1.", "duration 1.2.3", "duration x"] {
        let media = parse_presentation_media(&[tag(&["preview", &x, field])]);
        assert_eq!(media.preview.unwrap().duration, None);
    }
    assert!(
        parse_presentation_media(&[tag(&["preview", &x, "m image/png"])])
            .preview
            .is_none()
    );
}

#[test]
fn containers_require_hash_use_and_mime_agreement_before_decoding() {
    // Same JFIF, RIFF, EBML and ftyp container headers as the web tests.
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
    let jpeg = b"\xff\xd8\xff\xe0\0\x10JFIF\0\x01\x01\0\0\x01";
    let webp = b"RIFF\x1a\0\0\0WEBPVP8 \0\0\0\0";
    let webm =
        b"\x1a\x45\xdf\xa3\x9f\x42\x86\x81\x01\x42\xf7\x81\x01\x42\x82\x84webm\x42\x87\x81\x02";
    let mp4 = b"\0\0\0\x18ftypisom\0\0\0\x01isomavc1";
    for (bytes, format, kind) in [
        (png.as_slice(), Format::Png, Kind::Screenshot),
        (jpeg.as_slice(), Format::Jpeg, Kind::Screenshot),
        (webp.as_slice(), Format::Webp, Kind::Screenshot),
        (webm.as_slice(), Format::Webm, Kind::Preview),
        (mp4.as_slice(), Format::Mp4, Kind::Preview),
    ] {
        let mut declaration = PresentationMedia {
            sha256: hex::encode(Sha256::digest(bytes)),
            ..Default::default()
        };
        assert_eq!(sniff_presentation_media_format(bytes), Some(format));
        assert_eq!(
            verify_presentation_media_bytes(bytes, &declaration, kind),
            Some(format)
        );
        declaration.mime_type = Some(format.mime_type().to_ascii_uppercase());
        assert_eq!(
            verify_presentation_media_bytes(bytes, &declaration, kind),
            Some(format)
        );
        declaration.mime_type = Some("image/gif".into());
        assert_eq!(
            verify_presentation_media_bytes(bytes, &declaration, kind),
            None
        );
        assert_eq!(
            verify_presentation_media_bytes(&bytes[..8], &declaration, kind),
            None
        );
        let wrong = if kind == Kind::Preview {
            Kind::Screenshot
        } else {
            Kind::Preview
        };
        assert_eq!(
            verify_presentation_media_bytes(bytes, &declaration, wrong),
            None
        );
    }
    for bytes in [
        &png[..8],
        b"<svg></svg> ",
        b"RIFF....WAVEfmt ",
        b"GIF89a......",
    ] {
        assert_eq!(sniff_presentation_media_format(bytes), None);
        let media = PresentationMedia {
            sha256: hex::encode(Sha256::digest(bytes)),
            ..Default::default()
        };
        assert_eq!(
            verify_presentation_media_bytes(bytes, &media, Kind::Screenshot),
            None
        );
    }
}
