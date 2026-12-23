use super::*;

const MANIFEST: &str = include_str!("../../../crates/shell/tests/fixtures/empty.json");
const HTML: &[u8] = include_bytes!("../../../crates/shell/tests/fixtures/artifact.html");

fn processor() -> Processor {
    let mut host = Processor::new(MANIFEST, HTML).expect("signed fixture");
    assert!(host.document().contains("makeFlow"));
    assert!(host.document().is_empty());
    assert!(host.hello());
    host
}

fn open(host: &mut Processor) -> String {
    host.open("pixels".into(), 25.0, 1.0).expect("authorized")
}

#[test]
fn the_bridge_verifies_identity_and_exact_integer_metadata() {
    assert!(projection().contains("mountNapplet"));
    assert!(service().contains("createFlowService"));
    assert!(Processor::new(MANIFEST, b"tamper").is_err());
    let mut host = Processor::new(MANIFEST, HTML).expect("manifest");
    assert!(host.open("pixels".into(), 1.0, 1.0).is_none());
    assert_eq!(
        host.receive("1", "flow.signal", String::new(), "ok", 4.0),
        "revoked"
    );
    assert!(host.hello());
    for value in [f64::NAN, f64::INFINITY, -1.0, 0.0, 1.5, 4294967297.0] {
        assert!(host.open("pixels".into(), 1.0, value).is_none());
    }
    let id = open(&mut host);
    assert!(!host.signal(&id, f64::NAN));
    assert!(!host.signal(&id, 4294967297.0));
    assert!(host.signal(&id, 1.0));
    assert!(host.pull(&id, -1.0, 1.0, 0.0).is_none());
    assert!(host.pull(&id, 0.0, 0.25, 0.0).is_none());
    for reason in ["expired", "cancelled"] {
        let key = host.pull(&id, 2.0, 1.0, 4.0).expect("reservation");
        assert!(host.pull(&id, 1.0, 1.0, 4.0).is_none());
        assert!(!host.cancel(&id, key.clone(), "other"));
        assert!(host.cancel(&id, key.clone(), reason));
        assert_eq!(
            host.receive(&id, "flow.pull.result", key, "invalid", 0.0),
            "ignored"
        );
    }
    let key = host.pull(&id, 1.0, 1.0, 0.0).expect("free credit");
    assert_eq!(
        host.receive(&id, "flow.pull.result", key, "ok", 4.0),
        "accepted"
    );
    assert_eq!(host.revoke(), [id]);
    assert!(host.revoke().is_empty());
}

#[test]
fn the_transport_maps_terminal_reasons_once() {
    let mut host = processor();
    for (operation, status, expected) in [
        ("flow.signal", "invalid", "invalid"),
        ("flow.signal", "overloaded", "overloaded"),
        ("flow.pull", "ok", "invalid"),
        ("flow.close", "ok", "closed"),
    ] {
        let id = open(&mut host);
        assert_eq!(
            host.receive(&id, operation, String::new(), status, 1.0),
            expected
        );
        assert!(!host.close(&id, "closed"));
    }
    for reason in ["revoked", "failed", "invalid", "overloaded", "closed"] {
        let id = open(&mut host);
        assert!(!host.close(&id, "other"));
        assert!(host.close(&id, reason));
    }
    assert!(host.revoke().is_empty());
}
