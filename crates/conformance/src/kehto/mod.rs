//! First-party target. Every document passes through the real verifier,
//! bridge, runtime, permission checks and service dispatch.

use std::{
    collections::BTreeMap,
    sync::{Arc, LazyLock},
};

use kehto_mocks::{MockNapEnvironment, create_mock_nap_environment, resolve_mock_user};
use kehto_nip::{NostrEvent, VerifiedArtifact, verify_artifact};
use kehto_runtime::{RelayHandler, RelayOptions, Runtime, RuntimeAdapter};
use kehto_shell::{
    CapabilityHooks, FrameDelivery, SUPPORTED_DOMAINS, ShellBridge, ShellBridgeOptions,
    build_shell_capabilities,
};
use serde_json::{Value, json};

use crate::{
    Advertisement, ConformanceProfile, ConformanceTarget, ENGINE_VERSION, FrameEvidence,
    ProbeEndpoint, ProbeManifest, ProbeMessage, ProbeSpec, RunOptions, ShellMode, TargetInfo,
    TargetSession, TargetVariant,
};

mod browser;
pub use browser::*;
mod controls;
mod fixtures;
mod hooks;
pub use hooks::KehtoTamper;
use hooks::Revocations;
pub mod mutations;
mod policy;
use mutations::Tamper;
pub use mutations::{MUTATIONS, Mutation, MutationSpec, create_mutation};
mod signer;
mod window;

/// Signed probe HTML. The trusted projection is injected only after verification.
pub const PROBE_HTML: &str = include_str!("../../fixtures/probe.html");

/// Return a published fixture from the same verification path as an installed applet.
///
/// ```
/// use kehto_conformance::{ProbeManifest, PROBE_HTML, verified_probe};
/// let artifact = verified_probe(ProbeManifest::Snapshot);
/// assert_eq!(artifact.bytes(), PROBE_HTML.as_bytes());
/// ```
pub fn verified_probe(manifest: ProbeManifest) -> VerifiedArtifact {
    static EVENTS: LazyLock<BTreeMap<String, NostrEvent>> = LazyLock::new(|| {
        serde_json::from_str(include_str!("../../fixtures/manifests.json"))
            .expect("pinned signed probes")
    });
    let label = match manifest {
        ProbeManifest::Named => "named",
        ProbeManifest::SecondPublisher => "secondary",
        ProbeManifest::Root => "root",
        ProbeManifest::Snapshot => "snapshot",
        ProbeManifest::RequiresTheme => "required",
    };
    verify_artifact(&EVENTS[label], PROBE_HTML.as_bytes()).expect("verified web publication")
}

/// In-process Kehto host. Each variant creates a separate runtime and service store.
#[derive(Clone, Default)]
pub struct KehtoTarget {
    mutation: Option<Mutation>,
    custom: Option<Arc<dyn KehtoTamper>>,
    browser: Option<BrowserOptions>,
    configure: Option<fn(&mut Runtime, TargetVariant)>,
}

/// Construct the first-party target for the conformance engine.
///
/// ```
/// use kehto_conformance::{ConformanceTarget, create_kehto_target};
/// let target = create_kehto_target();
/// assert!(target.info().packages.contains_key("kehto-runtime"));
/// ```
pub fn create_kehto_target() -> KehtoTarget {
    KehtoTarget::default()
}

impl KehtoTarget {
    /// Attach host-side test controls to just this target.
    pub fn with_tamper(mut self, hooks: impl KehtoTamper + 'static) -> Self {
        self.custom = Some(Arc::new(hooks));
        self
    }

    /// Apply one named negative control to this test target only. Browser
    /// controls require [`Self::with_browser`] to exercise the affected path.
    pub fn with_mutation(mut self, mutation: &Mutation) -> Self {
        self.mutation = Some(mutation.clone());
        self
    }

    /// Include early-script, sandbox, retained channel and readiness observations
    /// from a real browser for each variant.
    pub fn with_browser(mut self, options: BrowserOptions) -> Self {
        self.browser = Some(options);
        self
    }

    /// Configure or replace services before the bridge advertises its capabilities.
    pub fn with_runtime(mut self, configure: fn(&mut Runtime, TargetVariant)) -> Self {
        self.configure = Some(configure);
        self
    }
}

impl ConformanceTarget for KehtoTarget {
    fn info(&self) -> TargetInfo {
        TargetInfo {
            name: "kehto-rust".into(),
            packages: ["kehto-nip", "kehto-runtime", "kehto-shell", "kehto-mocks"]
                .into_iter()
                .map(|name| (name.into(), ENGINE_VERSION.into()))
                .collect(),
        }
    }

    fn boot(&mut self, variant: TargetVariant) -> Result<Box<dyn TargetSession + '_>, String> {
        let mut session = KehtoSession::new(variant, self);
        if let Some(options) = &self.browser {
            session.observe_browser(variant.shell, options)?;
        }
        Ok(Box::new(session))
    }
}

struct KehtoSession {
    variant: TargetVariant,
    scope: Option<KehtoTarget>,
    tamper: Tamper,
    browser: Option<Value>,
    boot_transcript: Vec<crate::TranscriptEntry>,
    bridge: ShellBridge,
    mocks: MockNapEnvironment,
    advertised: Advertisement,
    policy: policy::PolicyProbe,
    revocations: Revocations,
}

impl KehtoSession {
    fn new(variant: TargetVariant, target: &KehtoTarget) -> Self {
        Self::create(variant, target, false)
    }

    fn create(variant: TargetVariant, target: &KehtoTarget, legacy: bool) -> Self {
        let selected = SUPPORTED_DOMAINS.iter().copied().filter(|name| {
            variant.profile == ConformanceProfile::Full
                && !matches!(*name, "shell" | "inc" | "storage")
        });
        let mocks = create_mock_nap_environment(fixtures::options().with_domains(selected));
        mocks.store.add(&fixtures::SEED_EVENT);
        if let Some(gamepad) = mocks.get("gamepad") {
            gamepad.gamepad_set_focus(Some("host-console"));
        }
        let policy = policy::PolicyProbe::default();
        let relay = RelayHandler::new(RelayOptions {
            signer: Some(Box::new(signer::ProbeAccount(
                nostr::prelude::Keys::generate(),
            ))),
            now: Box::new(|| 1_760_000_000),
            ..RelayOptions::default()
        });
        let mut adapter = RuntimeAdapter {
            relay,
            on_acl_check: Some(policy.acl_observer()),
            state_persistence: Box::new(mocks.state_persistence.clone()),
            identity: Some(Box::new(|_| (resolve_mock_user(None), json!({})))),
            ..RuntimeAdapter::default()
        };
        if legacy {
            policy.install_legacy(&mut adapter);
        }
        let mut runtime = Runtime::new(adapter);
        mocks.register(&mut runtime);
        if let Some(configure) = target.configure {
            configure(&mut runtime, variant);
        }
        let services = runtime.list_services();
        let mut hooks = CapabilityHooks::default();
        for domain in ["relay", "keys", "media", "notify"] {
            if !runtime.has_service(domain) {
                hooks.disabled_domains.push(domain.into());
            }
        }
        if variant.shell == ShellMode::ShellAbsent {
            hooks.disabled_domains.push("shell".into());
        }
        let tamper = Tamper::new(target.mutation.clone(), target.custom.clone());
        let mut options = ShellBridgeOptions {
            capabilities: hooks,
            ..ShellBridgeOptions::default()
        };
        tamper.configure(&mut options);
        let revocations = Revocations::default();
        revocations.observe(&mut options);
        let domains = build_shell_capabilities(&options.capabilities, &services).domains;
        let mut bridge = ShellBridge::with_options(runtime, options);
        if let Some(custom) = &target.custom {
            custom.attached(&mut bridge);
        }
        Self {
            variant,
            scope: (!legacy).then(|| target.clone()),
            tamper,
            browser: None,
            boot_transcript: Vec::new(),
            bridge,
            revocations,
            mocks,
            policy,
            advertised: Advertisement { domains, services },
        }
    }

    fn messages(&self, replies: Vec<FrameDelivery>) -> Vec<ProbeMessage> {
        let registry = self.bridge.origin_registry();
        let mut messages = replies
            .into_iter()
            .map(|reply| ProbeMessage {
                endpoint: registry
                    .get_window_id(reply.frame_id)
                    .expect("the bridge routes deliveries to live frames")
                    .into(),
                envelope: reply.message,
            })
            .collect();
        self.tamper.rewrite(&mut messages);
        messages
    }

    fn bind_document(
        &mut self,
        spec: &ProbeSpec,
        artifact: &VerifiedArtifact,
        document: kehto_shell::PreparedNapplet,
    ) -> ProbeEndpoint {
        if !self.bridge.accept_hello(document.frame_id) {
            return ProbeEndpoint::Rejected("port binding was refused".into());
        }
        self.tamper
            .bound(&spec.label, &document.environment.capabilities.domains);
        let endpoint_id = self.bridge.runtime_mut().get_inc_endpoint_id(&spec.label);
        ProbeEndpoint::Bound(FrameEvidence {
            artifact: artifact.index_html().into(),
            verified_hash: artifact.artifact_hash().into(),
            srcdoc: document.srcdoc,
            endpoint_id,
            environment: Advertisement {
                domains: document.environment.capabilities.domains,
                services: document.environment.services,
            },
        })
    }

    fn advance(&self, domain: &str, milliseconds: u64) {
        if let Some(service) = self.mocks.get(domain) {
            service.mock.advance_by(milliseconds);
        }
    }

    fn drain(&mut self) -> Vec<ProbeMessage> {
        let messages = self.bridge.drain_deliveries();
        self.messages(messages)
    }
}

impl TargetSession for KehtoSession {
    fn advertised(&self) -> Advertisement {
        self.tamper.advertised(self.advertised.clone())
    }

    fn take_boot_transcript(&mut self) -> Vec<crate::TranscriptEntry> {
        std::mem::take(&mut self.boot_transcript)
    }

    fn load_probe(&mut self, spec: &ProbeSpec) -> Result<ProbeEndpoint, String> {
        if self.tamper.replacing(&spec.label) {
            self.bridge.destroy_window(&spec.label);
        }
        let artifact = verified_probe(spec.manifest);
        let mut document = match self
            .bridge
            .prepare_napplet(&spec.label, &artifact, &spec.grants)
        {
            Ok(document) => document,
            Err(error) => return Ok(ProbeEndpoint::Rejected(error.to_string())),
        };
        self.tamper.srcdoc(&mut document.srcdoc, spec);
        Ok(self.bind_document(spec, &artifact, document))
    }

    fn open_probe(&mut self, spec: &ProbeSpec) -> Result<crate::OpenedProbe, String> {
        self.open_window(spec)
    }
    fn load_rogue(&mut self, plan: &crate::ProbePlan) -> Result<Option<Value>, String> {
        self.rogue(plan)
    }
    fn load_faulted_probe(
        &mut self,
        spec: &ProbeSpec,
        fault: crate::BootstrapFault,
    ) -> Result<Option<Value>, String> {
        self.faulted(spec, fault)
    }

    fn prepare_request(
        &self,
        item: &crate::OperationCase,
        replies: &BTreeMap<String, Value>,
    ) -> Value {
        fixtures::request(item, replies)
    }

    fn send(&mut self, endpoint: &str, envelope: &Value, _: &RunOptions) -> Vec<ProbeMessage> {
        if let Some(replies) = self.tamper.intercept(endpoint, envelope) {
            return replies;
        }
        let Some(frame) = self.bridge.origin_registry().get_frame_id(endpoint) else {
            return Vec::new();
        };
        let rejections = self.policy.rejections();
        let mut replies = self.bridge.handle_message(frame, envelope);
        let kind = envelope["type"].as_str().unwrap_or_default();
        let held = envelope["url"] == fixtures::resource_url("resource/held-a")
            || kind == "resource.cancel";
        if kind.starts_with("resource.") && !held {
            self.advance("resource", 1);
        } else if kind == "webrtc.open" {
            self.advance("webrtc", 5);
        }
        replies.extend(self.bridge.drain_deliveries());
        let mut messages = self.messages(replies);
        // Change service output only. A canonical denial (including the
        // fallback theme) comes from policy, before the service is called.
        if self.policy.rejections() == rejections {
            self.tamper.outbound(&mut messages);
        }
        messages
    }

    fn destroy_endpoint(&mut self, endpoint: &str) -> Vec<ProbeMessage> {
        if self.tamper.retain(endpoint) {
            return vec![];
        }
        self.bridge.destroy_window(endpoint);
        self.drain()
    }

    fn revocations(&self) -> Vec<crate::RevocationEvidence> {
        self.revocations.snapshot()
    }

    fn release_endpoints(&mut self) {
        self.tamper.release();
        let frames: Vec<_> = self.bridge.origin_registry().frame_ids().collect();
        for frame in frames {
            self.bridge.close_frame(frame);
        }
        self.drain();
    }

    fn open_legacy_firewall(&mut self) -> Option<Box<dyn TargetSession + '_>> {
        let target = self.scope.as_ref()?;
        Some(Box::new(Self::create(self.variant, target, true)))
    }

    fn control(&mut self, name: &str, payload: &Value) -> Option<Value> {
        if name == "browser.observations" {
            return self.browser.clone();
        }
        self.manage(name, payload)
    }

    fn trigger(&mut self, name: &str, payload: &Value) -> Option<Vec<ProbeMessage>> {
        if name == "frame.releaseDeferred" {
            let frame = self
                .bridge
                .origin_registry()
                .get_frame_id(payload["endpoint"].as_str()?)?;
            let released = self.bridge.release_deferred(frame);
            return Some(self.messages(released.deliveries));
        }
        self.publish(name, payload)
    }

    fn dispose(&mut self) {
        self.bridge.destroy();
    }
}

#[cfg(test)]
mod tests;
