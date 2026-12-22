//! Host-side instrumentation for isolated conformance runs.

use std::sync::{Arc, Mutex};

use kehto_shell::{NappletMessageDecision, ShellBridge, ShellBridgeOptions};
use serde_json::Value;

use crate::{Advertisement, ProbeSpec, RevocationEvidence};

/// Optional negative controls for one disposable test target.
///
/// Implement only the interventions needed by a test. The target calls these
/// from the trusted host. An applet cannot select a hook or invoke it directly.
///
/// ```
/// use kehto_conformance::{Advertisement, KehtoTamper, create_kehto_target};
/// struct ExtraDomain;
/// impl KehtoTamper for ExtraDomain {
///     fn advertised(&self, live: &mut Advertisement) {
///         live.domains.push("test-only".into());
///     }
/// }
/// let target = create_kehto_target().with_tamper(ExtraDomain);
/// ```
pub trait KehtoTamper: Send + Sync {
    /// Change the capability summary reported to the engine.
    fn advertised(&self, _live: &mut Advertisement) {}

    /// Change only the prepared copy assigned to the test document.
    fn srcdoc(&self, _document: &mut String, _spec: &ProbeSpec) {}

    /// Rewrite, duplicate or suppress a reply to this test endpoint.
    fn outbound(&self, _endpoint: &str, message: Value) -> Vec<Value> {
        vec![message]
    }

    /// Observe the same filter boundary as a host. Release a deferred queue
    /// through the trusted `frame.releaseDeferred` trigger.
    fn filter_message(&self, _endpoint: &str, _message: &Value) -> NappletMessageDecision {
        NappletMessageDecision::Dispatch
    }

    /// Adjust the shell adapter before it is attached to the test runtime.
    fn hooks(&self, _options: &mut ShellBridgeOptions) {}

    /// Inspect the freshly attached bridge before the first probe.
    fn attached(&self, _bridge: &mut ShellBridge) {}

    /// Simulate an erroneous response to the isolated unknown-source probe.
    /// The test never registers an unverified frame with the runtime.
    fn adopt_rogue(&self) -> bool {
        false
    }

    /// Retain a test endpoint until scenario cleanup to test shutdown checks.
    fn keep_runtime_state_on_destroy(&self, _endpoint: &str) -> bool {
        false
    }
}

#[derive(Clone, Default)]
pub(super) struct Revocations(Arc<Mutex<Vec<RevocationEvidence>>>);

impl Revocations {
    pub fn record_removal(&self, endpoint: &str, removed: bool) -> Option<RevocationEvidence> {
        let mut history = self.0.lock().expect("revocation journal");
        let event = history
            .iter_mut()
            .rev()
            .find(|event| event.endpoint == endpoint)?;
        event.frame_removed = Some(removed);
        Some(event.clone())
    }

    pub fn observe(&self, options: &mut ShellBridgeOptions) {
        let events = self.0.clone();
        let mut previous = options.on_napplet_revoked.take();
        options.on_napplet_revoked = Some(Box::new(move |event| {
            let reason = serde_json::to_value(event.reason).expect("revocation reason");
            events
                .lock()
                .expect("revocation journal")
                .push(RevocationEvidence {
                    endpoint: event.window_id.clone(),
                    reason: reason.as_str().expect("text reason").into(),
                    frame_removed: None,
                });
            if let Some(callback) = &mut previous {
                callback(event);
            }
        }));
    }

    pub fn snapshot(&self) -> Vec<RevocationEvidence> {
        self.0.lock().expect("revocation journal").clone()
    }
}
