use crate::LegacyWarning;
use kehto_nip::NostrEvent;
use kehto_runtime::RelayEventResult;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Execution context for a host-supplied common operation.
pub type CommonServiceContext<'a> = super::super::SocialServiceContext<'a>;

/// Operations for which a host must disclose relay destinations before approval.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommonRelayOperation {
    /// Query the latest kind 0 event.
    Profile,
    /// Read the user's current kind 3 event.
    Follows,
    /// Merge new public keys into kind 3.
    Follow,
    /// Remove public keys from kind 3.
    Unfollow,
    /// Publish a kind 7 reaction.
    React,
    /// Publish a kind 1984 report.
    Report,
}

impl CommonRelayOperation {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Profile => "common.profile",
            Self::Follows => "common.follows",
            Self::Follow => "common.follow",
            Self::Unfollow => "common.unfollow",
            Self::React => "common.react",
            Self::Report => "common.report",
        }
    }
}

/// A normalized identity for profile lookup.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommonProfileTarget {
    /// Lowercase hex even when the incoming request used NIP-19.
    pub pubkey: String,
    /// Untrusted nprofile hints. Do not query these without host approval.
    pub relays: Vec<String>,
}

/// Profile lookup result. An absent profile serializes as null.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct CommonProfileResult {
    /// Normalized metadata from the latest kind 0.
    pub profile: Option<Map<String, Value>>,
    /// Raw profile event. Respect NAP-RELAY sidecar privacy before attaching hints.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<RelayEventResult>,
}

/// Result of a successful host action. Return an error if publication failed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommonActionResult {
    /// Published event ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String>,
    /// Optional signed event. No relay metadata is attached to action results.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<NostrEvent>,
}

/// NIP-56 reasons accepted by NAP-COMMON.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CommonReportReason {
    /// Explicit imagery.
    Nudity,
    /// Malicious software.
    Malware,
    /// Profanity.
    Profanity,
    /// Illegal material.
    Illegal,
    /// Unwanted bulk content.
    Spam,
    /// Impersonation.
    Impersonation,
    /// Other reason supplied in the report text.
    Other,
}

/// Structured report targets. The wire protocol does not accept a shorthand string.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum CommonReportTarget {
    /// Report a particular event.
    Event {
        /// Event ID in lowercase hex.
        id: String,
        /// Author if known. The host must resolve a missing author or refuse.
        #[serde(skip_serializing_if = "Option::is_none")]
        pubkey: Option<String>,
        /// Untrusted hint.
        #[serde(skip_serializing_if = "Option::is_none")]
        relay: Option<String>,
    },
    /// Report a public key.
    Pubkey {
        /// An npub or a lowercase hex key.
        pubkey: String,
        /// Untrusted hint.
        #[serde(skip_serializing_if = "Option::is_none")]
        relay: Option<String>,
    },
}

/// Return public error codes only. Do not include internal failures or key material.
pub type CommonResult<T> = Result<T, &'static str>;

/// Side-effect-free planning hook, receiving the operation's wire target.
pub type CommonRelayPlanner =
    dyn Fn(CommonRelayOperation, Option<&Value>) -> Option<Vec<String>> + Send;
/// Query a normalized public key.
pub type CommonProfileLookup = dyn FnMut(&CommonProfileTarget, &CommonServiceContext<'_>) -> CommonResult<CommonProfileResult>
    + Send;
/// Read the shell user's current NIP-02 follow list.
pub type CommonFollowsLookup =
    dyn FnMut(&CommonServiceContext<'_>) -> CommonResult<Vec<String>> + Send;
/// Merge the supplied npubs into or out of the signed user's list, preserving other tags.
pub type CommonFollowAction =
    dyn FnMut(&[String], &CommonServiceContext<'_>) -> CommonResult<CommonActionResult> + Send;
/// Publish a reaction with a matching NIP-30 emoji tag when a URL is supplied.
pub type CommonReactAction = dyn FnMut(&str, &str, Option<&str>, &CommonServiceContext<'_>) -> CommonResult<CommonActionResult>
    + Send;
/// Resolve the author and publish a NIP-56 report, or reject.
pub type CommonReportAction = dyn FnMut(
        &CommonReportTarget,
        CommonReportReason,
        &str,
        &CommonServiceContext<'_>,
    ) -> CommonResult<CommonActionResult>
    + Send;

/// Host policies and signed operations. The service works offline for NIP-19
/// even if all hooks are absent. Mutating hooks must enforce signer availability
/// and must return success only after successful publication or a no-op.
#[derive(Default)]
pub struct CommonServiceOptions {
    /// Disclose immutable relay destinations before network access or signing.
    pub plan_relays: Option<Box<CommonRelayPlanner>>,
    /// Return the latest kind 0 profile and its raw relay result.
    pub get_profile: Option<Box<CommonProfileLookup>>,
    /// Return lowercase hex public keys, or an empty list if no event exists.
    pub follows: Option<Box<CommonFollowsLookup>>,
    /// Add new npubs to the current kind 3.
    pub follow: Option<Box<CommonFollowAction>>,
    /// Remove matching npubs from the current kind 3.
    pub unfollow: Option<Box<CommonFollowAction>>,
    /// Publish a native kind 7 reaction.
    pub react: Option<Box<CommonReactAction>>,
    /// Publish a kind 1984 report.
    pub report: Option<Box<CommonReportAction>>,
    /// Reports host-only authorization once per service instance.
    pub warning: LegacyWarning,
}
