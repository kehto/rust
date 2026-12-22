//! User-defined negative controls are local to a single test target.

#![cfg(feature = "kehto")]

use std::sync::{Arc, Mutex};

use kehto_conformance::*;
use kehto_shell::{NappletMessageDecision, ShellBridge, ShellBridgeOptions};
use serde_json::{Value, json};

const VARIANT: TargetVariant = TargetVariant {
    profile: ConformanceProfile::Minimal,
    shell: ShellMode::ShellPresent,
};

struct Faults(Arc<Mutex<Vec<String>>>);

impl KehtoTamper for Faults {
    fn advertised(&self, live: &mut Advertisement) {
        live.domains.retain(|domain| domain != "theme");
    }

    fn hooks(&self, options: &mut ShellBridgeOptions) {
        // Only this test's filter should run, including on a fresh adapter.
        options.filter_napplet_message = None;
        let events = self.0.clone();
        options.on_napplet_revoked = Some(Box::new(move |event| {
            events.lock().unwrap().push(event.window_id);
        }));
    }

    fn attached(&self, bridge: &mut ShellBridge) {
        assert_eq!(bridge.origin_registry().frame_ids().count(), 0);
        self.0.lock().unwrap().push("attached".into());
    }

    fn srcdoc(&self, document: &mut String, spec: &ProbeSpec) {
        document.push_str(&format!("<!-- {} -->", spec.label));
    }

    fn outbound(&self, endpoint: &str, mut message: Value) -> Vec<Value> {
        message["probe"] = json!(endpoint);
        vec![message.clone(), message]
    }

    fn filter_message(&self, _: &str, message: &Value) -> NappletMessageDecision {
        match message["id"].as_str() {
            Some("drop") => NappletMessageDecision::Drop,
            Some("hold") => NappletMessageDecision::Defer,
            _ => NappletMessageDecision::Dispatch,
        }
    }

    fn adopt_rogue(&self) -> bool {
        true
    }

    fn keep_runtime_state_on_destroy(&self, endpoint: &str) -> bool {
        endpoint == "late"
    }
}

fn request(id: &str) -> Value {
    json!({"type":"storage.get","id":id,"key":"conformance-anchor"})
}

#[test]
fn custom_controls_rewrite_prepared_documents_and_observe_revocations_in_order() {
    let log = Arc::default();
    let mut target = create_kehto_target().with_tamper(Faults(Arc::clone(&log)));
    let mut session = target.boot(VARIANT).unwrap();
    assert!(!session.advertised().domains.contains(&"theme".into()));
    let options = RunOptions::default();
    for endpoint in ["first", "late"] {
        let spec = ProbeSpec::new(endpoint, ["storage"]);
        let ProbeEndpoint::Bound(frame) = session.load_probe(&spec).unwrap() else {
            panic!()
        };
        assert_eq!(frame.artifact, render_probe_artifact());
        assert!(frame.srcdoc.ends_with(&format!("<!-- {endpoint} -->")));
    }
    for id in ["drop", "hold", "after"] {
        assert!(session.send("first", &request(id), &options).is_empty());
    }
    let deliveries = session
        .trigger("frame.releaseDeferred", &json!({"endpoint":"first"}))
        .unwrap();
    assert_eq!(deliveries.len(), 4);
    for (reply, id) in deliveries.iter().zip(["hold", "hold", "after", "after"]) {
        assert_eq!(reply.envelope["probe"], "first");
        assert_eq!(reply.envelope["id"], id);
    }
    assert_eq!(
        session
            .send("unregistered", &request("test"), &options)
            .len(),
        1
    );
    session.destroy_endpoint("first");
    session.destroy_endpoint("late");
    assert_eq!(
        session.revocations(),
        [RevocationEvidence {
            endpoint: "first".into(),
            reason: "host".into(),
            frame_removed: None
        }]
    );
    assert_eq!(session.send("late", &request("kept"), &options).len(), 2);
    session.release_endpoints();
    assert_eq!(session.revocations()[1].endpoint, "late");
    assert_eq!(*log.lock().unwrap(), ["attached", "first", "late"]);
    assert!(
        session
            .send("late", &request("expired"), &options)
            .is_empty()
    );
}

#[test]
fn untouched_hooks_preserve_the_reference_target() {
    struct Observer;
    impl KehtoTamper for Observer {}
    let mut target = create_kehto_target().with_tamper(Observer);
    let report = run_conformance(
        &mut target,
        RunOptions {
            profile: ConformanceProfile::Minimal,
            ..RunOptions::default()
        },
    )
    .unwrap();
    assert!(report.ok);
    assert!(
        report
            .variants
            .iter()
            .all(|variant| variant.advertised_domains.contains(&"theme".into()))
    );
}
