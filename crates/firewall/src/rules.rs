use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::scopes::{valid_domain, valid_text};
use crate::storage::read_document;
use crate::types::present;
use crate::{
    PermissionCategory, PermissionError, PermissionPrincipal, PermissionRequirement,
    PermissionRuleAction,
};

const MAX_RULES: usize = 512;
const MAX_NAPPLETS: usize = 256;
const MAX_RULE_DOCUMENT: usize = 512 * 1024;

/// Rules for a napplet or global scope, ordered for web-compatible storage.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PermissionRuleScope {
    /// Omit for a per-napplet scope to fall through to global rules.
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub default: Option<PermissionRuleAction>,
    /// Domain-wide rules, including interface access.
    pub domains: IndexMap<String, PermissionRuleAction>,
    /// Qualified operation names such as `link.open`.
    pub operations: IndexMap<String, PermissionRuleAction>,
}

/// Validated default policy for uncovered requirements.
///
/// Stored decisions have priority. The runtime checks a default allow on
/// each request without creating a grant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PermissionRules {
    version: u8,
    #[serde(flatten)]
    global: PermissionRuleScope,
    napplets: IndexMap<String, PermissionRuleScope>,
}

impl PermissionRules {
    /// Validate a global scope and per-napplet overrides together.
    ///
    /// ```
    /// use kehto_firewall::{PermissionRules, PermissionRuleAction::*, PermissionRuleScope};
    /// let rules = PermissionRules::from_scopes(PermissionRuleScope {
    ///     default: Some(Allow),
    ///     operations: [("link.open".into(), Ask)].into(),
    ///     ..Default::default()
    /// }, Default::default())?;
    /// assert_eq!(rules.global().default, Some(Allow));
    /// # Ok::<(), kehto_firewall::PermissionError>(())
    /// ```
    pub fn from_scopes(
        mut global: PermissionRuleScope,
        mut napplets: IndexMap<String, PermissionRuleScope>,
    ) -> Result<Self, PermissionError> {
        if napplets.len() > MAX_NAPPLETS {
            return Err(PermissionError::RuleLimitExceeded);
        }
        for (subject, scope) in &napplets {
            if !valid_text(subject, 4096) {
                return Err(PermissionError::InvalidSubject);
            }
            validate(scope)?;
        }
        napplets.retain(|_, scope| {
            scope.default.is_some() || !scope.domains.is_empty() || !scope.operations.is_empty()
        });
        validate(&global)?;
        global.default.get_or_insert(PermissionRuleAction::Ask);
        Ok(Self {
            version: 1,
            global,
            napplets,
        })
    }

    /// The global rule set, including its resolved default.
    pub fn global(&self) -> &PermissionRuleScope {
        &self.global
    }

    /// Overrides keyed by [`permission_rule_subject`].
    pub fn napplets(&self) -> &IndexMap<String, PermissionRuleScope> {
        &self.napplets
    }
}

impl Default for PermissionRules {
    fn default() -> Self {
        Self {
            version: 1,
            global: PermissionRuleScope {
                default: Some(PermissionRuleAction::Ask),
                ..Default::default()
            },
            napplets: IndexMap::new(),
        }
    }
}

/// The default, domain or operation to update, optionally scoped to a napplet.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct PermissionRuleTarget {
    /// Omit to affect the global rules.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub napplet: Option<String>,
    /// A whole domain. Mutually exclusive with `operation`.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub domain: Option<String>,
    /// Qualified operation name. Omit both selectors to update the default.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub operation: Option<String>,
}

/// Validated rules or an explicit `InvalidRules` / `UnsupportedVersion` load failure.
pub type PermissionRulesLoadResult = Result<PermissionRules, PermissionError>;

fn valid_operation(key: &str) -> bool {
    let Some((domain, action)) = key.split_once('.') else {
        return false;
    };
    valid_domain(domain)
        && action
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && action
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
}

fn validate(scope: &PermissionRuleScope) -> Result<(), PermissionError> {
    if scope.domains.len() > MAX_RULES || scope.operations.len() > MAX_RULES {
        return Err(PermissionError::RuleLimitExceeded);
    }
    if scope
        .domains
        .keys()
        .any(|key| key.len() > 256 || !valid_domain(key))
        || scope
            .operations
            .keys()
            .any(|key| key.len() > 256 || !valid_operation(key))
    {
        return Err(PermissionError::InvalidRule);
    }
    Ok(())
}

/// Create rules that ask for every requirement lacking a stored decision.
pub fn create_permission_rules() -> PermissionRules {
    PermissionRules::default()
}

/// Identify a napplet across artifact versions, keeping development targets separate.
pub fn permission_rule_subject(principal: &PermissionPrincipal) -> String {
    match principal {
        PermissionPrincipal::Verified { manifest_key, .. } => manifest_key.clone(),
        PermissionPrincipal::Development { target, .. } => format!("development:{target}"),
    }
}

/// Resolve operation, domain and default rules in that order.
///
/// Per-napplet rules have priority over every global rule. An interface
/// requirement skips operation rules.
pub fn resolve_permission_rule(
    rules: &PermissionRules,
    principal: &PermissionPrincipal,
    requirement: &PermissionRequirement,
) -> PermissionRuleAction {
    let pick = |scope: &PermissionRuleScope| {
        if requirement.category != PermissionCategory::Interface
            && let Some(action) = scope.operations.get(&requirement.operation)
        {
            return Some(*action);
        }
        scope
            .domains
            .get(&requirement.domain)
            .copied()
            .or(scope.default)
    };
    rules
        .napplets
        .get(&permission_rule_subject(principal))
        .and_then(pick)
        .or_else(|| pick(&rules.global))
        .unwrap_or_default()
}

/// Return new rules after setting or removing one action.
///
/// Removing the global default restores `Ask`. Removing a napplet's last
/// rule drops its entry.
pub fn set_permission_rule(
    rules: &PermissionRules,
    target: &PermissionRuleTarget,
    action: Option<PermissionRuleAction>,
) -> Result<PermissionRules, PermissionError> {
    let mut next = rules.clone();
    let scope = match &target.napplet {
        Some(subject) => next.napplets.entry(subject.clone()).or_default(),
        None => &mut next.global,
    };
    match (&target.domain, &target.operation) {
        (Some(_), Some(_)) => return Err(PermissionError::AmbiguousTarget),
        (Some(key), None) => set_entry(&mut scope.domains, key, action),
        (None, Some(key)) => set_entry(&mut scope.operations, key, action),
        (None, None) => scope.default = action,
    }
    PermissionRules::from_scopes(next.global, next.napplets)
}

fn set_entry(
    map: &mut IndexMap<String, PermissionRuleAction>,
    key: &str,
    action: Option<PermissionRuleAction>,
) {
    if let Some(action) = action {
        map.insert(key.into(), action);
    } else {
        map.shift_remove(key);
    }
}

/// Encode validated rules as a version 1 Kehto web document.
pub fn serialize_permission_rules(rules: &PermissionRules) -> String {
    serde_json::to_string(rules).expect("rule keys and actions are plain JSON strings")
}

/// Read a version 1 rule document. A damaged entry invalidates the whole set.
pub fn deserialize_permission_rules(raw: &str) -> PermissionRulesLoadResult {
    #[derive(Deserialize)]
    struct StoredRules {
        #[serde(flatten)]
        global: PermissionRuleScope,
        #[serde(default)]
        napplets: IndexMap<String, PermissionRuleScope>,
    }
    let invalid = PermissionError::InvalidRules;
    let document = read_document(raw, MAX_RULE_DOCUMENT, invalid)?;
    if !document["default"].is_string()
        || document.get("napplets").is_some_and(|map| {
            map.as_object()
                .is_none_or(|entries| !entries.values().all(Value::is_object))
        })
    {
        return Err(invalid);
    }
    // Parse the original input to preserve insertion order for round trips.
    let parsed: StoredRules = serde_json::from_str(raw).map_err(|_| invalid)?;
    PermissionRules::from_scopes(parsed.global, parsed.napplets).map_err(|_| invalid)
}
