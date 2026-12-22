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
        None,
        None,
    )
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
        let tamper = Tamper::new(Some(control.clone()));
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
