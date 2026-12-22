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
        options.filter_napplet_message = Some(Box::new(|_, request| {
            if request["id"] == "host-denied" {
                NappletMessageDecision::Drop
            } else {
                NappletMessageDecision::Dispatch
            }
        }));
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
    for id in ["drop", "host-denied", "hold", "after"] {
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
fn firewall_block_is_local_to_one_endpoint_and_fresh_runtime() {
    let mut target = create_kehto_target();
    let mut parent = target
        .boot(TargetVariant {
            profile: ConformanceProfile::Full,
            ..VARIANT
        })
        .unwrap();
    let blocked = json!({"endpoint":"blocked"});
    let allowed = json!({"endpoint":"allowed"});
    let query = json!({"type":"theme.get","id":"color"});
    let options = RunOptions::default();
    let bind = |session: &mut dyn TargetSession, label| {
        let spec = ProbeSpec::new(label, ["theme"]);
        assert!(matches!(
            session.load_probe(&spec),
            Ok(ProbeEndpoint::Bound(_))
        ));
    };
    bind(&mut *parent, "blocked");
    assert_eq!(parent.control("firewall.block", &blocked), None);
    let mut child = parent.open_legacy_firewall().unwrap();
    assert!(child.open_legacy_firewall().is_none());
    for label in ["allowed", "blocked"] {
        bind(&mut *child, label);
    }
    assert_eq!(child.control("firewall.block", &blocked), Some(json!(true)));
    let denied = child.send("blocked", &query, &options);
    assert_eq!(denied.len(), 1);
    assert_eq!(denied[0].envelope["type"], "theme.get.result");
    assert_eq!(
        child.control("firewall.rejections", &blocked),
        Some(json!(1))
    );
    assert_eq!(
        child.control("backend.calls", &json!("theme")),
        Some(json!(0))
    );
    assert_eq!(child.send("allowed", &query, &options).len(), 1);
    assert_eq!(
        child.control("backend.calls", &json!("theme")),
        Some(json!(1))
    );
    assert_eq!(
        child.control("firewall.rejections", &allowed),
        Some(json!(0))
    );
    child.dispose();
    drop(child);
    assert_eq!(parent.control("firewall.rejections", &blocked), None);
    assert_eq!(
        parent.control("backend.calls", &json!("theme")),
        Some(json!(0))
    );
    assert_eq!(parent.send("blocked", &query, &options).len(), 1);
    assert_eq!(
        parent.control("backend.calls", &json!("theme")),
        Some(json!(1))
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
