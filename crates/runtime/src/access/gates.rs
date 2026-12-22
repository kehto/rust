//! Host-composed policy checks. Only the host supplies a lookup key.

use super::{EnforceResult, Identity};
use serde_json::Value;

/// Resolve a host's registration key or window ID to a verified artifact.
/// Called on every check, so revocation and replacement take effect immediately.
pub type IdentityResolver<'a> = Box<dyn FnMut(&str) -> Option<Identity> + 'a>;

/// Decide access using the public key, applet identifier, artifact hash and
/// capability, in that order. NAP checks use an empty public key.
///
/// As in Web, an unresolved source supplies an empty identifier and hash.
/// Reject that pair when your policy requires a registered principal.
pub type AclChecker<'a> = Box<dyn FnMut(&str, &str, &str, &str) -> bool + 'a>;

/// Identity fields passed to a standalone [`AclChecker`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AclCheckIdentity<'a> {
    /// Host registration key, empty for a NAP check.
    pub pubkey: &'a str,
    /// Verified applet identifier, empty for an unresolved source.
    pub d_tag: &'a str,
    /// Verified artifact digest, empty for an unresolved source.
    pub hash: &'a str,
}

/// One standalone policy decision. The trusted host can inspect the triggering
/// message during the callback. Avoid copying raw payloads into audit logs.
pub struct AclCheckEvent<'a> {
    /// Identity used by the checker.
    pub identity: AclCheckIdentity<'a>,
    /// Requested capability.
    pub capability: &'a str,
    /// Web audit label, either `allow` or `deny`.
    pub decision: &'static str,
    /// Optional host-supplied request. Its contents never select the principal.
    pub message: Option<&'a Value>,
    /// The same `allowed` or `capability-missing` reason returned to the caller.
    pub reason: &'static str,
}

/// Observe each decision of a standalone gate, including failed lookups.
pub type AclCheckHook<'a> = Box<dyn FnMut(&AclCheckEvent<'_>) + 'a>;

/// Host callbacks for [`create_enforce_gate_with`].
pub struct EnforceConfig<'a> {
    /// Decide whether the resolved principal has the capability.
    pub check_acl: AclChecker<'a>,
    /// Look up the host's public key.
    pub resolve_identity: IdentityResolver<'a>,
    /// Observe both allowed and denied requests.
    pub on_acl_check: Option<AclCheckHook<'a>>,
}

/// Host callbacks for [`create_nap_enforce_gate_with`].
pub struct NapEnforceConfig<'a> {
    /// Decide whether the verified applet has the capability.
    pub check_acl: AclChecker<'a>,
    /// Look up the window bound to the verified transport.
    pub resolve_identity_by_window_id: IdentityResolver<'a>,
    /// Observe both allowed and denied requests.
    pub on_acl_check: Option<AclCheckHook<'a>>,
}

enum Source {
    PublicKey,
    Window,
}

fn configured_gate<'a>(
    source: Source,
    mut resolve: IdentityResolver<'a>,
    mut check: AclChecker<'a>,
    mut audit: Option<AclCheckHook<'a>>,
) -> impl FnMut(&str, &str, Option<&Value>) -> EnforceResult + 'a {
    move |key, capability, message| {
        let pubkey = match source {
            Source::PublicKey => key,
            Source::Window => "",
        };
        let resolved = resolve(key);
        let (d_tag, hash) = resolved
            .as_ref()
            .map_or(("", ""), |id| (id.d_tag.as_str(), id.hash.as_str()));
        let allowed = check(pubkey, d_tag, hash, capability);
        let result = EnforceResult::new(allowed, capability);
        if let Some(observe) = &mut audit {
            observe(&AclCheckEvent {
                identity: AclCheckIdentity {
                    pubkey,
                    d_tag,
                    hash,
                },
                capability,
                decision: if allowed { "allow" } else { "deny" },
                message,
                reason: result.reason,
            });
        }
        result
    }
}

/// Compose a standalone gate for a public key, capability and optional message.
/// The checker decides even when identity lookup fails. Use
/// [`crate::create_enforce_gate`] to require a registered session automatically.
///
/// ```
/// use kehto_runtime::{EnforceConfig, Identity, create_enforce_gate_with};
///
/// let mut check = create_enforce_gate_with(EnforceConfig {
///     resolve_identity: Box::new(|key| (key == "reader").then(|| Identity::new("feed", "ab12"))),
///     check_acl: Box::new(|_, tag, hash, cap| (tag, hash, cap) == ("feed", "ab12", "relay:read")),
///     on_acl_check: None,
/// });
/// assert!(check("reader", "relay:read", None).allowed);
/// assert!(!check("unknown", "relay:read", None).allowed);
/// ```
pub fn create_enforce_gate_with(
    config: EnforceConfig<'_>,
) -> impl FnMut(&str, &str, Option<&Value>) -> EnforceResult + '_ {
    configured_gate(
        Source::PublicKey,
        config.resolve_identity,
        config.check_acl,
        config.on_acl_check,
    )
}

/// Compose a standalone gate for a trusted window ID, capability and optional
/// NAP envelope. The checker receives an empty public key and makes the final
/// decision even if the lookup fails. See [`AclChecker`] for missing identities.
///
/// Authenticate the source before calling this helper. For runtime dispatch
/// use [`crate::Runtime::handle_bound_message`] with the current registration.
///
/// ```
/// use kehto_runtime::{Identity, NapEnforceConfig, create_nap_enforce_gate_with};
/// use serde_json::json;
///
/// let mut decisions = Vec::new();
/// let mut check = create_nap_enforce_gate_with(NapEnforceConfig {
///     resolve_identity_by_window_id: Box::new(|id| (id == "tab").then(|| Identity::new("feed", "ab12"))),
///     check_acl: Box::new(|_, tag, hash, cap| (tag, hash, cap) == ("feed", "ab12", "theme:read")),
///     on_acl_check: Some(Box::new(|event| decisions.push(event.decision))),
/// });
/// let request = json!({"type":"theme.get","id":"t1"});
/// assert!(check("tab", "theme:read", Some(&request)).allowed);
/// assert!(!check("closed", "theme:read", None).allowed);
/// drop(check);
/// assert_eq!(decisions, ["allow", "deny"]);
/// ```
pub fn create_nap_enforce_gate_with(
    config: NapEnforceConfig<'_>,
) -> impl FnMut(&str, &str, Option<&Value>) -> EnforceResult + '_ {
    configured_gate(
        Source::Window,
        config.resolve_identity_by_window_id,
        config.check_acl,
        config.on_acl_check,
    )
}
