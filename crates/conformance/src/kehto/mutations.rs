//! Negative controls for testing the conformance suite itself.
//!
//! Each control alters one property of a fresh first-party target. The test
//! compares the *set* of failures with the same mutation's web expectation.
//! No application code, persisted policy or shared browser installation changes.

use std::{
    collections::BTreeSet,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use kehto_shell::{NappletMessageDecision, ShellBridgeOptions};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Advertisement, KehtoTamper, ProbeMessage, ProbeSpec};

/// One named negative control from `@kehto/conformance/mutations`.
#[derive(Debug, Deserialize)]
pub struct MutationSpec {
    /// Stable identifier accepted by [`create_mutation`].
    pub name: String,
    /// What this control changes.
    pub description: String,
    /// Exact set of check identifiers expected to fail.
    pub expect: Vec<String>,
    /// Domain filter to reproduce the web self-test. Omission selects storage.
    pub domains: Option<Vec<String>>,
}

/// All named controls, in the order of the pinned web catalog.
pub static MUTATIONS: LazyLock<Vec<MutationSpec>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../fixtures/mutations.json"))
        .expect("pinned negative controls")
});

/// A freshly selected control. Clones share the application counter.
#[derive(Clone, Debug)]
pub struct Mutation {
    /// Web mutation metadata.
    pub spec: &'static MutationSpec,
    applied: Arc<AtomicUsize>,
}

impl Mutation {
    /// Number of individual changes this control made to its target.
    pub fn applied(&self) -> usize {
        self.applied.load(Ordering::Relaxed)
    }

    /// Whether this control changes the browser document or its projection.
    /// Include a [`crate::BrowserOptions`] driver to exercise these controls.
    pub fn requires_browser(&self) -> bool {
        matches!(
            self.spec.name.as_str(),
            "inject-window-nostr"
                | "expose-native-rtc"
                | "wait-after-hello-fault"
                | "omit-granted-shell"
                | "supports-depends-on-init"
                | "init-invents-domain"
        )
    }
}

/// Pick a named fault for a new [`crate::KehtoTarget`].
///
/// ```
/// use kehto_conformance::{create_kehto_target,create_mutation,run_conformance,RunOptions};
/// let mutation = create_mutation("duplicate-shell-init")?;
/// let mut target = create_kehto_target().with_mutation(&mutation);
/// let options = RunOptions { domains: vec!["storage".into()], ..RunOptions::default() };
/// let report = run_conformance(&mut target, options)?;
/// assert!(!report.ok);
/// assert!(mutation.applied() > 0);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn create_mutation(name: &str) -> Result<Mutation, String> {
    let spec = MUTATIONS
        .iter()
        .find(|spec| spec.name == name)
        .ok_or_else(|| format!("Unknown mutation \"{name}\""))?;
    Ok(Mutation {
        spec,
        applied: Arc::default(),
    })
}

pub(super) struct Tamper {
    mutation: Option<Mutation>,
    custom: Option<Arc<dyn KehtoTamper>>,
    waiting: BTreeSet<String>,
    retained: BTreeSet<String>,
}

impl Tamper {
    pub(super) fn new(mutation: Option<Mutation>, custom: Option<Arc<dyn KehtoTamper>>) -> Self {
        Self {
            mutation,
            custom,
            waiting: BTreeSet::new(),
            retained: BTreeSet::new(),
        }
    }

    fn name(&self) -> &str {
        self.mutation.as_ref().map_or("", |m| &m.spec.name)
    }

    fn changed(&self) {
        let control = self
            .mutation
            .as_ref()
            .expect("only named negative controls can change a target");
        control.applied.fetch_add(1, Ordering::Relaxed);
    }

    pub(super) fn configure(&self, options: &mut ShellBridgeOptions) {
        let hooks = &mut options.capabilities;
        if self.name() == "advertise-disabled-backend"
            && hooks.disabled_domains.iter().any(|d| d == "relay")
        {
            hooks.disabled_domains.retain(|d| d != "relay");
            self.changed();
        }
        if let Some(custom) = self.custom.clone() {
            custom.hooks(options);
            let mut filter = options.filter_napplet_message.take();
            options.filter_napplet_message = Some(Box::new(move |window, request| {
                if let Some(previous) = &mut filter {
                    let verdict = previous(window, request);
                    if verdict != NappletMessageDecision::Dispatch {
                        return verdict;
                    }
                }
                custom.filter_message(window, request)
            }));
        }
    }

    pub(super) fn advertised(&self, mut live: Advertisement) -> Advertisement {
        if self.name() == "advertise-uncovered-domain" {
            live.domains.push("conformance-fake".into());
            self.changed();
        }
        if let Some(custom) = &self.custom {
            custom.advertised(&mut live);
        }
        live
    }

    pub(super) fn srcdoc(&self, document: &mut String, spec: &ProbeSpec) {
        if let Some(custom) = &self.custom {
            custom.srcdoc(document, spec);
        }
    }

    pub(super) fn rewrite(&self, messages: &mut Vec<ProbeMessage>) {
        if let Some(custom) = &self.custom {
            *messages = messages
                .drain(..)
                .flat_map(|message| {
                    custom
                        .outbound(&message.endpoint, message.envelope)
                        .into_iter()
                        .map(move |envelope| ProbeMessage {
                            endpoint: message.endpoint.clone(),
                            envelope,
                        })
                })
                .collect();
        }
    }

    // Only change the transient copy passed to the test process. The signed
    // input, verified digest and shared browser binding stay unchanged.
    pub(super) fn project(&self, document: &mut String, projection: &str) -> String {
        let mut projection = projection.to_owned();
        let marker = "<script data-kehto-nip5d-injection>";
        let supports = "function supports(domain) {";
        let (target, from, to) = match self.name() {
            "inject-window-nostr" => (
                document,
                marker,
                format!("{marker}window.nostr = Object.freeze({{}});"),
            ),
            "expose-native-rtc" => (
                document,
                "</script>",
                "window.RTCUnpinned = undefined;</script>".into(),
            ),
            "omit-granted-shell" => (document, r#"})(["shell","#, "})([".into()),
            "supports-depends-on-init" => (
                document,
                supports,
                format!("{supports} if (!environment) return false;"),
            ),
            "init-invents-domain" => (
                document,
                supports,
                format!(
                    "{supports} if (environment?.capabilities.domains.includes(domain)) return true;"
                ),
            ),
            "wait-after-hello-fault" => (
                &mut projection,
                r#"else retire(port ? "second-hello" : "invalid-hello");"#,
                r#"else if (port) retire("second-hello");"#.into(),
            ),
            _ => return projection,
        };
        if target.contains(from) {
            *target = target.replacen(from, &to, 1);
            self.changed();
        }
        projection
    }

    pub(super) fn bound(&mut self, label: &str, domains: &[String]) {
        if self.name() == "gate-on-shell-ready" && domains.iter().any(|d| d == "shell") {
            self.waiting.insert(label.into());
        }
    }

    pub(super) fn intercept(
        &mut self,
        endpoint: &str,
        envelope: &Value,
    ) -> Option<Vec<ProbeMessage>> {
        let kind = envelope["type"].as_str()?;
        if kind == "shell.ready" {
            self.waiting.remove(endpoint);
        } else if self.waiting.contains(endpoint) {
            self.changed();
            return Some(vec![]);
        }
        let standard = self.name() == "accept-forged-source";
        if endpoint == "unregistered"
            && (standard || self.custom.as_ref().is_some_and(|c| c.adopt_rogue()))
        {
            // Model a reply to the isolated, unregistered test sender without
            // ever registering that sender or granting it a real capability.
            if standard {
                self.changed();
            }
            let reply = if kind == "shell.ready" {
                json!({"type":"shell.init"})
            } else {
                json!({"type":format!("{kind}.result"),"id":envelope["id"]})
            };
            return Some(vec![ProbeMessage {
                endpoint: endpoint.into(),
                envelope: reply,
            }]);
        }
        None
    }

    pub(super) fn outbound(&self, messages: &mut Vec<ProbeMessage>) {
        let mut duplicates = Vec::new();
        for message in messages.iter_mut() {
            let envelope = &mut message.envelope;
            let kind = envelope["type"].as_str().unwrap_or_default();
            match self.name() {
                "duplicate-shell-init" if kind == "shell.init" => {
                    duplicates.push(message.clone());
                    self.changed();
                }
                "drop-correlation-id"
                    if kind == "theme.get.result" && envelope.get("error").is_none() =>
                {
                    envelope["id"] = json!(format!("{}-rewritten", envelope["id"]));
                    self.changed();
                }
                "inc-dtag-identity" if kind.starts_with("inc.") => {
                    for field in ["sender", "peer"] {
                        if envelope[field].is_string() {
                            envelope[field] = json!("kehto-conformance");
                            self.changed();
                        }
                    }
                }
                _ => {}
            }
        }
        messages.extend(duplicates);
    }

    pub(super) fn retain(&mut self, name: &str) -> bool {
        self.waiting.remove(name);
        let standard = self.name() == "retain-state-after-destroy";
        if standard
            || self
                .custom
                .as_ref()
                .is_some_and(|c| c.keep_runtime_state_on_destroy(name))
        {
            self.retained.insert(name.into());
            if standard {
                self.changed();
            }
            true
        } else {
            false
        }
    }

    pub(super) fn replacing(&mut self, name: &str) -> bool {
        self.retained.remove(name)
    }

    pub(super) fn release(&mut self) {
        self.waiting.clear();
        self.retained.clear();
    }
}
