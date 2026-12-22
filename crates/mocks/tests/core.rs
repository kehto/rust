//! Vectors captured by scripts/capture.mjs from @kehto/mocks.

use kehto_mocks::*;
use serde_json::{Value, json};

#[test]
fn web_reference_vectors() {
    let web: Value = serde_json::from_str(include_str!("web/core.json")).unwrap();
    let reference = &web["mediaTorrentSpec"];
    assert_eq!(json!(MEDIA_TORRENT_SPEC_REF.pr), reference["pr"]);
    assert_eq!(MEDIA_TORRENT_SPEC_REF.path, reference["path"]);
    assert!(
        MEDIA_TORRENT_SPEC_REF
            .sha
            .starts_with(reference["sha"].as_str().unwrap())
    );
    let mut rng = create_seeded_rng(7);
    assert_eq!(json!(rng.int(37)), web["int"]);
    assert_eq!(json!(rng.next_fraction()), web["fraction"]);
    assert_eq!(rng.hex(15), web["hex"]);
    assert_eq!(rng.uuid(), web["uuid"]);
    assert_eq!(rng.pick::<u32>(&[]), None);
    assert_eq!(web["pick"], *rng.pick(&["one", "two", "three"]).unwrap());
    assert_eq!(web["hash"], hash_label("😺猫"));
    assert_eq!(web["sha256"], sha256_hex("😺猫"));
    assert_eq!(web["byteLength"], utf8_byte_length("😺猫"));
    #[derive(serde::Deserialize)]
    struct Request<'a> {
        kind: u32,
        pubkey: &'a str,
    }
    let event: Request = as_request(&web["mock"]).unwrap();
    assert_eq!(event.kind, 1);
    assert_eq!(event.pubkey, mock_pubkey("alice"));
    assert!(as_request::<Request>(&json!({"kind":"wrong"})).is_err());
    assert_eq!(
        web["mock"],
        build_mock_event("example", &json!({"kind":1,"pubkey":mock_pubkey("alice")}))
    );
    let matches: Vec<_> = search_linux_distros("debian 12")
        .iter()
        .map(|d| &d["id"])
        .collect();
    assert_eq!(web["catalog"], json!(matches));
    let image = find_linux_distro("debian-12-netinst").unwrap();
    assert_eq!(
        Some(image),
        find_linux_distro(image["fileName"].as_str().unwrap())
    );
}

#[test]
fn web_accounts_and_events() {
    assert_eq!(resolve_mock_user(Some("")), "");
    let alice = find_mock_account("alice").unwrap();
    assert_eq!(Some(alice), find_mock_account(&resolve_mock_user(None)));
    assert_eq!(MOCK_STORE_EVENTS[0]["pubkey"], alice["pubkey"]);
    assert_eq!(
        resolve_mock_user(Some(&mock_pubkey("bob"))),
        mock_pubkey("bob")
    );
    assert!(!is_hex("00FF", 4));
    assert!(!is_hex("", 0));
}

#[test]
fn registry_records_exact_directions_and_revisions() {
    let rows = &*MOCK_NAP_REGISTRY;
    assert_eq!(rows.len(), 41);
    assert!(rows.windows(2).all(|pair| pair[0].domain < pair[1].domain));
    let domains = mock_shell_environment_domains(rows);
    assert_eq!(domains[..3], MOCK_SHELL_RUNTIME_DOMAINS);
    assert_eq!(domains.len(), rows.len());
    assert!(find_mock_domain("unknown").is_none());
    for row in rows {
        assert!(is_hex(&row.spec.sha, row.spec.sha.len()));
        assert!(
            row.routes
                .iter()
                .all(|route| route.starts_with(&format!("{}.", row.domain))
                    && !route.ends_with(".result"))
        );
    }
    assert!(
        find_mock_domain("worker")
            .unwrap()
            .routes
            .contains(&"worker.send".into())
    );
}
