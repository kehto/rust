use crate::PermissionError;
use serde::{Deserialize, Deserializer, Serialize};

/// Host-authenticated principal. The shape check cannot verify a signature.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum PermissionPrincipal {
    /// A signed NIP-5D catalog entry and its verified artifact.
    Verified {
        /// Catalog key including manifest kind, publisher or event ID, and any name.
        manifest_key: String,
        /// SHA-256 digest of the bytes verified by the resolver.
        artifact_hash: String,
    },
    /// An isolated development session. Only ephemeral decisions may apply.
    Development {
        /// Host-selected development target.
        target: String,
        /// SHA-256 digest of the development artifact.
        artifact_hash: String,
    },
}

/// Independent families of authority. Extensions use exact resource keys.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum PermissionCategory {
    /// Access to an injected domain.
    Interface,
    /// An exact resource or virtual directory.
    Resource,
    /// An HTTP, WebSocket or ICE endpoint.
    Network,
    /// A registered host category, with the `extension:` prefix omitted.
    Extension(String),
}

impl From<PermissionCategory> for String {
    fn from(value: PermissionCategory) -> Self {
        match value {
            PermissionCategory::Interface => "interface".into(),
            PermissionCategory::Network => "network".into(),
            PermissionCategory::Resource => "resource".into(),
            PermissionCategory::Extension(name) => format!("extension:{name}"),
        }
    }
}

impl TryFrom<String> for PermissionCategory {
    type Error = PermissionError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "interface" => Ok(Self::Interface),
            "resource" => Ok(Self::Resource),
            "network" => Ok(Self::Network),
            category => category
                .strip_prefix("extension:")
                .map(|name| Self::Extension(name.into()))
                .ok_or(PermissionError::UnknownCategory),
        }
    }
}

/// A host-selected comparison method for resource or network authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PermissionScopeKind {
    /// Match the exact resource key.
    Exact,
    /// Match a normalized HTTP or WebSocket origin.
    Origin,
    /// Match a STUN or TURN endpoint, including its transport.
    Ice,
    /// Match a virtual directory and its descendants.
    Directory,
}

/// A candidate scope. Grant insertion and request evaluation normalize it.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub struct PermissionScope {
    /// Comparison method selected by the host.
    pub kind: PermissionScopeKind,
    /// Requested resource, directory, origin or ICE endpoint.
    pub value: String,
}

impl PermissionScope {
    /// Request a byte-for-byte match on a resource key.
    pub fn exact(value: impl Into<String>) -> Self {
        Self {
            kind: PermissionScopeKind::Exact,
            value: value.into(),
        }
    }

    /// Request access to a single web origin.
    pub fn origin(value: impl Into<String>) -> Self {
        Self {
            kind: PermissionScopeKind::Origin,
            value: value.into(),
        }
    }

    /// Request access to one STUN or TURN endpoint.
    pub fn ice(value: impl Into<String>) -> Self {
        Self {
            kind: PermissionScopeKind::Ice,
            value: value.into(),
        }
    }

    /// Request access to a virtual directory subtree.
    pub fn directory(value: impl Into<String>) -> Self {
        Self {
            kind: PermissionScopeKind::Directory,
            value: value.into(),
        }
    }
}

/// One independent permission required to execute an operation.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub struct PermissionRequirement {
    /// Which family of authority the host requires.
    pub category: PermissionCategory,
    /// Bare domain name.
    pub domain: String,
    /// Qualified operation, or `access` for interface access.
    pub operation: String,
    /// Boundaries of this operation.
    pub scope: PermissionScope,
}

impl PermissionRequirement {
    /// Construct the interface access required for every operation in a domain.
    pub fn interface(domain: impl Into<String>) -> Self {
        let domain = domain.into();
        Self {
            category: PermissionCategory::Interface,
            scope: PermissionScope::exact(&domain),
            domain,
            operation: "access".into(),
        }
    }
}

/// An operation reconstructed by the host from an authenticated endpoint.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionRequest {
    /// Identity bound by the host.
    pub principal: PermissionPrincipal,
    /// Fresh endpoint generation.
    pub session_id: String,
    /// Host-generated token for this operation.
    pub request_id: String,
    /// Every permission needed to execute the operation.
    pub requirements: Vec<PermissionRequirement>,
}

/// Effect of an explicit decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PermissionEffect {
    /// Approve the matching scope.
    Allow,
    /// Refuse the matching scope, even when another grant allows it.
    Deny,
}

/// Priority for matching grants, in descending order of durability.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PermissionLifetime {
    /// Survives restart, tied to a verified artifact version.
    Persistent,
    /// Bound to one endpoint generation.
    Session,
    /// Bound to one endpoint generation and one host request token.
    Once,
}

// A JSON null token is malformed, not an absent optional field.
pub(crate) fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

/// An explicit approval or refusal. Insert through the policy API to validate it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionGrant {
    /// Stable host-generated key. Inserting a grant with this ID replaces it.
    pub id: String,
    /// Exact artifact and manifest or development target.
    pub principal: PermissionPrincipal,
    /// Authorized or denied operation and scope.
    pub permission: PermissionRequirement,
    /// Allow or deny.
    pub effect: PermissionEffect,
    /// Bounds on reuse and persistence.
    pub lifetime: PermissionLifetime,
    /// Required for session and once grants, forbidden for persistent ones.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub session_id: Option<String>,
    /// Required only for a once grant.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub request_id: Option<String>,
}

/// Host-configured categories and bounds. Omitted values use the documented defaults.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PermissionPolicyOptions {
    /// Registered exact categories, e.g. `extension:payment`.
    pub extensions: Vec<String>,
    /// Maximum number of requirements submitted in one request.
    pub max_requirements: Option<usize>,
    /// Global grant table capacity.
    pub max_grants: Option<usize>,
    /// Share of the table available to a single napplet across versions.
    pub max_grants_per_principal: Option<usize>,
}

/// Action returned from policy evaluation or a standing rule.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PermissionRuleAction {
    /// The policy allows the operation.
    Allow,
    /// The host needs to prompt for approval.
    #[default]
    Ask,
    /// The policy refuses the operation.
    Deny,
}

/// Why the policy returned its decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PermissionReason {
    /// Every requirement was satisfied.
    Granted,
    /// An explicit denial matched a requirement.
    ExplicitDenial,
    /// One or more requirements are missing.
    ApprovalRequired,
}

/// Pure policy result. An allow still requires atomic consumption before execution.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionDecision {
    /// Whether to proceed, ask or refuse.
    pub decision: PermissionRuleAction,
    /// Human-independent result code.
    pub reason: PermissionReason,
    /// Grants used, deduplicated in requirement order, or the first denial.
    pub grant_ids: Vec<String>,
    /// Uncovered permissions a host can present for approval.
    pub missing: Vec<PermissionRequirement>,
}
