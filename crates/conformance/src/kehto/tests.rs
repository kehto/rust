//! Exercise the first-party test target independently from the engine.

use super::*;
use kehto_runtime::{RelayEncryption, RelaySigner};
use kehto_shell::WEB_PROJECTION_JS;
use nostr::prelude::Keys;

fn session() -> KehtoSession {
    KehtoSession::new(
        TargetVariant {
            profile: ConformanceProfile::Full,
            shell: ShellMode::ShellPresent,
        },
        &KehtoTarget::default(),
    )
}

#[test]
fn missing_interactive_executable_releases_the_prepared_slot() {
    let mut host = session();
    host.scope.as_mut().unwrap().browser = Some(BrowserOptions {
        driver: || std::process::Command::new("missing-kehto-controller"),
        ..BrowserOptions::from(&RunOptions::default())
    });
    let spec = ProbeSpec::new("not-launched", ["theme"]);
    assert!(host.open_probe(&spec).is_err());
    assert_eq!(host.revocations().last().unwrap().endpoint, spec.label);
    assert!(matches!(
        host.load_probe(&spec),
        Ok(ProbeEndpoint::Bound(_))
    ));
}

#[test]
fn lost_hello_acknowledgment_stops_before_collecting_browser_evidence() {
    use std::io::{self, Write};

    // Accept exactly one complete record (the startup config). Refuse the
    // next write synchronously, regardless of process scheduling.
    #[derive(Default)]
    struct Driver {
        config: Vec<u8>,
        attempted: Vec<u8>,
    }
    impl Write for Driver {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.config.ends_with(b"\n") {
                self.attempted.extend_from_slice(bytes);
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "driver left"));
            }
            self.config.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let mut session = session();
    let artifact = verified_probe(ProbeManifest::Named);
    let document = session
        .bridge
        .prepare_napplet("browser", &artifact, ["storage"])
        .unwrap();
    let options = BrowserOptions::from(&RunOptions::default());
    let mut input = Driver::default();
    let pending = b"{\"op\":\"complete\",\"evidence\":{}}\n";
    let mut output = b"{\"op\":\"hello\"}\n{\"op\":\"complete\",\"evidence\":{}}\n".as_slice();
    let error = session
        .exchange(document, &options, &mut output, &mut input)
        .unwrap_err();
    assert_eq!(error, "Cannot acknowledge browser hello: driver left");
    assert!(serde_json::from_slice::<bool>(&input.attempted).unwrap());
    assert_eq!(output, pending);
    assert!(session.browser.is_none());
}

#[test]
fn revoked_documents_cannot_finish_the_handshake() {
    let mut session = session();
    let spec = ProbeSpec::new("early", ["storage"]);
    let artifact = verified_probe(spec.manifest);
    let doc = session
        .bridge
        .prepare_napplet(&spec.label, &artifact, &spec.grants)
        .unwrap();
    assert!(session.bridge.close_frame(doc.frame_id));
    let outcome = session.bind_document(&spec, &artifact, doc);
    assert!(matches!(outcome, ProbeEndpoint::Rejected(_)));
    assert!(
        session
            .send(
                "early",
                &json!({"type":"storage.get","id":"inactive","key":"demo"}),
                &RunOptions::default()
            )
            .is_empty()
    );

    assert!(matches!(
        session.load_probe(&ProbeSpec::new("browser", ["storage"])),
        Ok(ProbeEndpoint::Bound(_))
    ));
    let options = BrowserOptions::from(&RunOptions::default());
    let reason = session
        .observe_browser(ShellMode::ShellPresent, &options)
        .unwrap_err();
    assert!(reason.contains("occupied"), "{reason}");
    assert!(
        session
            .trigger("theme.unknown", &json!({"endpoint":"browser"}))
            .is_none()
    );
    session.dispose();
}

#[test]
fn browser_controls_change_only_the_temporary_projection() {
    let original =
        kehto_shell::render_napplet_namespace_prelude(&["shell".into(), "theme".into()]).unwrap();
    for spec in MUTATIONS.iter() {
        let control = create_mutation(&spec.name).unwrap();
        let tamper = Tamper::new(Some(control.clone()), None);
        let mut document = original.clone();
        let projection = tamper.project(&mut document, WEB_PROJECTION_JS);
        let changes =
            usize::from(document != original) + usize::from(projection != WEB_PROJECTION_JS);
        assert_eq!(
            changes,
            usize::from(control.requires_browser()),
            "{}",
            spec.name
        );
        assert_eq!(control.applied(), changes);
    }
    assert!(original.contains("data-kehto-nip5d-injection"));
}

#[test]
fn probe_account_rejects_malformed_requests_and_non_nip44_encryption() {
    let mut signer = signer::ProbeAccount(Keys::generate());
    assert!(signer.sign_event("probe", &json!({"kind":1})).is_err());
    let recipient = Keys::generate().public_key().to_hex();
    assert!(
        signer
            .encrypt("probe", &recipient, RelayEncryption::Nip04, "message")
            .is_err()
    );
    assert!(
        signer
            .encrypt("probe", "invalid", RelayEncryption::Nip44, "message")
            .is_err()
    );
    assert!(
        signer
            .encrypt("probe", &recipient, RelayEncryption::Nip44, "")
            .is_err()
    );
}

#[test]
fn semantic_assertions_cover_each_stage_of_the_native_catalog() {
    let run = crate::run_conformance_with(
        &mut create_kehto_target(),
        RunOptions::default(),
        &[crate::domains_scenario()],
        |_| {},
    )
    .unwrap();
    assert!(run.ok);
    let list_requests = run
        .transcript
        .iter()
        .filter(|entry| entry.endpoint == "domain-lists")
        .collect::<Vec<_>>();
    assert_eq!(list_requests.len(), 12);
    for one in list_requests.as_chunks::<6>().0 {
        let added = &one[3].envelope["event"]["tags"];
        let removed = &one[5].envelope["event"]["tags"];
        let before = added.as_array().unwrap();
        let after = removed.as_array().unwrap();
        assert_ne!(before.len(), 1);
        assert_eq!(after, &before[..before.len() - 1]);
        assert_eq!(
            before.last().unwrap(),
            &json!(["p", one[2].envelope["items"][0]["value"]])
        );
    }
    for variant in run.variants {
        let lists = variant
            .coverage
            .iter()
            .find(|domain| domain.domain == "lists")
            .unwrap();
        assert!(
            lists
                .operations
                .iter()
                .all(|op| op.coverage == crate::OperationCoverage::NapSpec)
        );
    }
}
