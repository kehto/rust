use indexmap::IndexMap;
use kehto_runtime::ApprovalSignal;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use thiserror::Error;

use super::super::lower_hex;

/// Hints for the host's target lifecycle policy.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct IntentBehavior {
    /// Ask the host to focus the target.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub focus: Option<bool>,
    /// Permit reuse of an already running surface.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub reuse: Option<bool>,
}

/// A recommended named applet. The address identifies a coordinate, never a grant.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct IntentHandlerHint {
    /// Coordinate with kind 35129, a lowercase public key and a non-empty name.
    pub address: String,
    /// Untrusted discovery hints. Subject to ordinary host network policy.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub relays: Option<Vec<String>>,
}

impl IntentHandlerHint {
    fn valid(&self) -> bool {
        self.address
            .strip_prefix("35129:")
            .and_then(|s| s.split_once(':'))
            .is_some_and(|(key, name)| {
                lower_hex(key) && !name.is_empty() && !name.contains(['\n', '\r'])
            })
    }
}

// For typed fields, null must fail instead of becoming an omitted field.
// For a payload of any JSON type, this preserves explicit null as Some(Null).
fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// Normalized NAP-INTENT wire request. The web binding has already parsed the URI.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IntentRequest {
    /// Target role.
    pub archetype: String,
    /// Target action.
    pub action: String,
    /// Stable queryless, fragment-free identity.
    pub convention: String,
    /// Opaque data for the target.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub payload: Option<Value>,
    /// Selection preference or an explicit catalog identifier.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub handler: Option<String>,
    /// Optional recommendation subject to the user's preferences.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub handler_hint: Option<IntentHandlerHint>,
    /// Workspace and focus hints.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub behavior: Option<IntentBehavior>,
}

pub(super) fn segments(convention: &str) -> Option<(&str, &str)> {
    let (role, action) = convention.strip_prefix("napplet:")?.split_once('/')?;
    let slug = |s: &str| {
        !s.is_empty()
            && !s.starts_with('-')
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    (slug(role) && slug(action)).then_some((role, action))
}

impl IntentRequest {
    pub(super) fn validate(&self) -> Result<(), IntentError> {
        if segments(&self.convention) != Some((&self.archetype, &self.action))
            || self.handler.as_ref().is_some_and(String::is_empty)
            || self.handler_hint.as_ref().is_some_and(|hint| !hint.valid())
        {
            return Err(IntentError::InvalidConvention);
        }
        Ok(())
    }

    pub(super) fn explicit(&self) -> Option<&str> {
        self.handler
            .as_deref()
            .filter(|h| !matches!(*h, "choose" | "default"))
    }
}

/// One accepted convention with its ordered parameter names.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct IntentContract {
    /// Stable URI, matched by exact equality.
    pub convention: String,
    /// Names advertised on the signed `i` tag.
    pub params: Vec<String>,
}

/// Contracts for one manifest role.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct IntentArchetypeSupport {
    /// Ordered accepted contracts.
    pub contracts: Vec<IntentContract>,
}

/// Trusted catalog view of an installed applet. The host supplies verified entries only.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct IntentCatalogEntry {
    /// Publisher- and kind-safe catalog identity.
    pub id: String,
    /// Display title from the manifest.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Allowed contracts grouped by role.
    pub archetypes: IndexMap<String, IntentArchetypeSupport>,
}

/// An installed applet's eligible contracts for one requested role.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntentCandidate {
    /// Opaque catalog identity.
    pub id: String,
    /// Untrusted display text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Distinct action names.
    pub actions: Vec<String>,
    /// Distinct convention URIs.
    pub conventions: Vec<String>,
    /// Manifest contracts.
    pub contracts: Vec<IntentContract>,
    /// Present when the user selected this handler as default.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub is_default: bool,
}

/// Catalog snapshot for a role, including handlers that are currently closed.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct IntentAvailability {
    /// Requested role.
    pub archetype: String,
    /// At least one installed candidate exists.
    pub available: bool,
    /// Compatible candidates in catalog order.
    pub candidates: Vec<IntentCandidate>,
    /// A candidate is the user's preferred handler.
    pub has_default: bool,
}

/// Host-authenticated source of an invocation.
#[derive(Clone, Debug, Default)]
pub struct IntentResolverContext {
    /// Opaque catalog identity resolved from the verified endpoint.
    pub sender: String,
    /// Host window used to correlate approvals.
    pub source_window_id: Option<String>,
    /// Cancellation signal before target acceptance.
    pub signal: ApprovalSignal,
}

/// Public fields a target may receive once it is ready.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct IntentDelivery {
    /// Authenticated sender's catalog identity.
    pub sender: String,
    /// Resolved role.
    pub archetype: String,
    /// Resolved action.
    pub action: String,
    /// Exact convention.
    pub convention: String,
    /// Explicit payload or normalized URI parameters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
}

/// Work transferred by value to the target controller. Keep this independent of
/// the source's lifetime and pass only its `delivery` to the resolved target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntentDispatchParams {
    /// Target catalog identity.
    pub handler: String,
    /// Caller context restricted to host policy.
    pub source_window_id: Option<String>,
    /// Target lifecycle hints.
    pub behavior: Option<IntentBehavior>,
    /// Public target delivery.
    pub delivery: IntentDelivery,
}

/// A pre-acceptance rejection. Internal host errors never enter an applet reply.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum IntentError {
    /// The applet sent inconsistent or malformed convention fields.
    #[error("invalid convention")]
    InvalidConvention,
    /// No installed candidate serves this role.
    #[error("no handler")]
    NoHandler,
    /// No candidate accepts the requested action.
    #[error("unsupported action")]
    UnsupportedAction,
    /// The user declined to choose.
    #[error("user cancelled")]
    Cancelled,
    /// Policy or the target refused the operation.
    #[error("invoke rejected")]
    Rejected,
    /// Catalog discovery failed.
    #[error("catalog unavailable")]
    CatalogUnavailable,
}

/// Successfully accepted invocation. The host now owns eventual delivery.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct IntentAcceptance {
    /// Resolved role.
    pub archetype: String,
    /// Resolved action.
    pub action: String,
    /// Stable URI of the accepted contract.
    pub convention: String,
    /// The selected catalog identity.
    pub handler: String,
}

/// A single response at the point where target work is retained.
pub type IntentResult = Result<IntentAcceptance, IntentError>;
