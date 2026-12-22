//! Optional compatibility adapter for the older behavioral policy.
//! New hosts should configure scoped approvals and independent temporal limits.

use crate::{DeliveryWaker, Runtime, SessionEntry, WarningSink, results::field};
use kehto_rate_limit::RateLimitError;
use kehto_rate_limit::legacy::{
    Action, Decision, EvaluateResult, FirewallStateContainer, NappletPolicy, Observation,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError, Weak};

/// Warning emitted when the behavioral gate actually runs.
pub const FW_RUNTIME_LEGACY_GATE: &str = "FW-RUNTIME-LEGACY-GATE-001";
/// Warning emitted if scoped approvals suppress a configured legacy input.
pub const FW_RUNTIME_LEGACY_IGNORED: &str = "FW-RUNTIME-LEGACY-IGNORED-001";

/// Host view of application focus. An applet cannot set these fields through NAP.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FocusContext {
    /// Whether this window has the foreground.
    pub focused: bool,
    /// Host milliseconds since focus was acquired, when known.
    pub ms_since_focus_gain: Option<f64>,
}

/// Host query made for an authenticated source window.
pub type FocusContextProvider = Box<dyn Fn(&str) -> FocusContext + Send>;
/// Trusted diagnostic callback. May contain sensitive payloads.
pub type FirewallObserver = Box<dyn FnMut(&FirewallEvent<'_>) + Send>;
/// Return a policy for future requests, or retain [`FirewallEvent::consent_request`]
/// and return `None` to let the UI answer later.
pub type ConsentHandler = Box<dyn FnMut(&FirewallEvent<'_>) -> Option<bool> + Send>;

/// One outstanding behavioral-policy dialog. Clones share a single answer.
/// No request body or signing authority crosses into this handle.
#[derive(Clone)]
pub struct ConsentRequest {
    /// Host window that initiated the prompt.
    pub window_id: String,
    /// Name used by the legacy firewall to remember this decision.
    pub napplet: String,
    /// Empty for a firewall-policy prompt, as in the web runtime.
    pub pubkey: String,
    answer: Arc<Mutex<Option<Sender<bool>>>>,
    wake: Option<Weak<dyn Fn() + Send + Sync>>,
}

impl ConsentRequest {
    /// Answer from any thread and wake the runtime. Returns false for a
    /// duplicate or retired request. [`Runtime::poll`] or the next operation
    /// persists the policy. The triggering request remains denied.
    pub fn resolve(&self, allowed: bool) -> bool {
        let sent = self.send(allowed);
        if sent && let Some(wake) = self.wake.as_ref().and_then(Weak::upgrade) {
            let _ = catch_unwind(AssertUnwindSafe(|| wake()));
        }
        sent
    }

    fn send(&self, allowed: bool) -> bool {
        self.answer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .is_some_and(|sender| sender.send(allowed).is_ok())
    }
}

struct PendingConsent {
    window_id: String,
    answer: Receiver<bool>,
}

/// An audited behavioral decision. The applet never controls the source or focus.
pub struct FirewallEvent<'a> {
    /// Registered transport address.
    pub window_id: &'a str,
    /// Operation, startup budget, focus and time supplied to the evaluator.
    pub observation: &'a Observation,
    /// Full host policy decision, including matched rule and reason.
    pub verdict: &'a EvaluateResult,
    /// Request for the local consent UI. Do not copy this into logs.
    pub message: &'a Value,
    consent: Option<&'a ConsentRequest>,
}

impl FirewallEvent<'_> {
    /// Capture a one-shot decision handle inside the registered consent
    /// handler. A diagnostic observer never receives permission to answer.
    pub fn consent_request(&self) -> Option<ConsentRequest> {
        self.consent.cloned()
    }
}

/// Migration hook corresponding to the web legacy Firewall adapter.
/// The built-in [FirewallStateContainer] implements this contract directly.
pub trait LegacyFirewallAdapter: Send {
    /// Evaluate and debit the operation once.
    fn evaluate(&mut self, observation: &Observation) -> Result<EvaluateResult, RateLimitError>;
    /// Forget the prior registration's startup counters.
    fn reset_init_budget(&mut self, window_id: &str);
    /// Change the future policy following user consent.
    fn set_policy(&mut self, napplet: &str, policy: NappletPolicy);
    /// Save durable settings.
    fn persist(&mut self);
    /// Read settings before the first registration.
    fn load(&mut self);
}

impl LegacyFirewallAdapter for FirewallStateContainer {
    fn evaluate(&mut self, observation: &Observation) -> Result<EvaluateResult, RateLimitError> {
        self.evaluate(observation)
    }
    fn reset_init_budget(&mut self, window_id: &str) {
        self.reset_init_budget(window_id);
    }
    fn set_policy(&mut self, napplet: &str, policy: NappletPolicy) {
        self.set_policy(napplet, policy);
    }
    fn persist(&mut self) {
        self.persist();
    }
    fn load(&mut self) {
        self.load();
    }
}

pub(crate) struct LegacyGate {
    pub(crate) adapter: Box<dyn LegacyFirewallAdapter>,
    audit: Option<FirewallObserver>,
    consent: Option<ConsentHandler>,
    pending: BTreeMap<String, PendingConsent>,
    wake: Option<Weak<dyn Fn() + Send + Sync>>,
    warned: bool,
}

impl LegacyGate {
    pub(crate) fn new(
        scoped: bool,
        adapter: Option<Box<dyn LegacyFirewallAdapter>>,
        audit: Option<FirewallObserver>,
        wake: Option<&DeliveryWaker>,
        warn: &mut WarningSink,
    ) -> Option<Self> {
        if scoped && (adapter.is_some() || audit.is_some()) {
            warn(&format!(
                "[{FW_RUNTIME_LEGACY_IGNORED}] legacy_firewall and on_firewall_event are inactive with RuntimeAdapter.permissions. Use PermissionAdapter.rate_limiter, persistence and on_rate_limit. Warned once per runtime instance."
            ));
            return None;
        }
        let mut adapter = adapter?;
        adapter.load();
        Some(Self {
            adapter,
            audit,
            consent: None,
            pending: BTreeMap::new(),
            wake: wake.map(Arc::downgrade),
            warned: false,
        })
    }

    pub(crate) fn retire(&mut self, window_id: &str) {
        self.pending
            .retain(|_, dialog| dialog.window_id != window_id);
    }

    pub(crate) fn flush(&mut self) {
        self.pending
            .retain(|napplet, dialog| match dialog.answer.try_recv() {
                Ok(allowed) => {
                    self.adapter.set_policy(
                        napplet,
                        if allowed {
                            NappletPolicy::Allow
                        } else {
                            NappletPolicy::Deny
                        },
                    );
                    self.adapter.persist();
                    false
                }
                Err(TryRecvError::Empty) => true,
                Err(TryRecvError::Disconnected) => false,
            });
    }

    fn prompt(&mut self, event: FirewallEvent<'_>) {
        let Some(consent) = &mut self.consent else {
            return;
        };
        // The legacy policy is keyed by verified name. Keep at most one
        // unanswered dialog for it, even across repeated denied requests.
        if self.pending.contains_key(&event.observation.napplet) {
            return;
        }
        let (sender, answer) = mpsc::channel();
        let request = ConsentRequest {
            window_id: event.window_id.into(),
            napplet: event.observation.napplet.clone(),
            pubkey: String::new(),
            answer: Arc::new(Mutex::new(Some(sender))),
            wake: self.wake.clone(),
        };
        if let Some(allowed) = consent(&FirewallEvent {
            consent: Some(&request),
            ..event
        }) {
            request.send(allowed);
        }
        self.pending.insert(
            request.napplet,
            PendingConsent {
                window_id: request.window_id,
                answer,
            },
        );
    }

    fn evaluate(
        &mut self,
        entry: &SessionEntry,
        msg: &Value,
        cap: Option<&str>,
        focus: FocusContext,
        warn: &mut WarningSink,
    ) -> Option<String> {
        self.flush();
        if !self.warned {
            self.warned = true;
            warn(&format!(
                "[{FW_RUNTIME_LEGACY_GATE}] Legacy temporal Firewall active. Configure RuntimeAdapter.permissions for scoped approvals and independent rate limits. Warned once per runtime instance. Retained through the next minor release."
            ));
        }
        let now = std::time::UNIX_EPOCH
            .elapsed()
            .unwrap_or_default()
            .as_millis() as u64;
        let event = msg.get("event").filter(|event| event.is_object());
        let observation = Observation {
            napplet: entry.d_tag.clone(),
            op_class: cap.unwrap_or_else(|| field(msg, "type")).into(),
            kind: event
                .and_then(|e| e["kind"].as_u64())
                .and_then(|kind| kind.try_into().ok()),
            size: event.map(|e| e.to_string().len()),
            init_key: Some(entry.window_id.clone()),
            init_elapsed_ms: Some(now.saturating_sub(entry.registered_at) as f64),
            focused: focus.focused,
            ms_since_focus_gain: focus.ms_since_focus_gain,
            now: now as f64,
        };
        let Ok(verdict) = self.adapter.evaluate(&observation) else {
            return Some("firewall: policy unavailable".into());
        };
        let event = FirewallEvent {
            window_id: &entry.window_id,
            observation: &observation,
            verdict: &verdict,
            message: msg,
            consent: None,
        };
        if (verdict.decision != Decision::Pass || verdict.action == Action::Flag)
            && let Some(audit) = &mut self.audit
        {
            audit(&event);
        }
        if verdict.decision == Decision::Prompt {
            self.prompt(event);
            self.flush();
        }
        (verdict.decision != Decision::Pass).then(|| format!("firewall: {}", verdict.reason))
    }
}

impl Runtime {
    /// Obtain the active compatibility adapter. Manual policy changes
    /// supersede pending dialogs. Scoped permissions always take precedence.
    pub fn legacy_firewall(&mut self) -> Option<&mut (dyn LegacyFirewallAdapter + 'static)> {
        let gate = self.legacy.as_mut()?;
        gate.flush();
        gate.pending.clear();
        Some(gate.adapter.as_mut())
    }

    /// The triggering request stays denied. Consent can change only future requests.
    pub fn register_consent_handler(&mut self, handler: ConsentHandler) {
        if let Some(gate) = &mut self.legacy {
            gate.flush();
            gate.pending.clear();
            gate.consent = Some(handler);
        }
    }

    pub(crate) fn legacy_denial(
        &mut self,
        id: &str,
        msg: &Value,
        cap: Option<&str>,
    ) -> Option<String> {
        let gate = self.legacy.as_mut()?;
        let entry = self.sessions.get_entry_by_window_id(id)?;
        let focus = self.focus.as_ref().map_or(
            FocusContext {
                focused: true,
                ms_since_focus_gain: None,
            },
            |ctx| ctx(id),
        );
        gate.evaluate(entry, msg, cap, focus, &mut self.warn)
    }
}
