use thiserror::Error;

/// Policy failures carry no resource strings, endpoint credentials or user data.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum PermissionError {
    /// An artifact digest must be 64 lowercase hexadecimal digits.
    #[error("Invalid permission artifact identity")]
    InvalidArtifact,
    /// Neither a verified manifest key nor an explicit development target.
    #[error("Permission identity must be verified or explicitly developmental")]
    InvalidPrincipal,
    /// A scope must contain bounded, nonempty text.
    #[error("Invalid permission scope")]
    InvalidScope,
    /// An origin must identify exactly one supported, credential-free host.
    #[error("Network scopes must identify a single origin")]
    InvalidOrigin,
    /// Malformed or unsupported STUN or TURN address.
    #[error("Invalid ICE endpoint")]
    InvalidIceEndpoint,
    /// The path must be absolute in the host's virtual filesystem.
    #[error("Permission paths must be canonical absolute virtual paths")]
    InvalidPath,
    /// The virtual path contains traversal or an empty segment.
    #[error("Permission paths must not contain empty or traversal segments")]
    InvalidSegment,
    /// Malformed domain or operation.
    #[error("Invalid permission operation")]
    InvalidOperation,
    /// Interface access must use the exact domain as its scope.
    #[error("Interface permission must name its domain")]
    InvalidInterface,
    /// The operation belongs to a different domain or lacks an action.
    #[error("Permission operation must belong to its domain")]
    OperationMismatch,
    /// Network requirements must name an origin or ICE endpoint.
    #[error("Network permission requires an origin or ICE endpoint")]
    InvalidNetwork,
    /// Resource requirements must name an exact resource or a virtual subtree.
    #[error("Resource permission requires a resource scope")]
    InvalidResource,
    /// The host has not registered this category and scope.
    #[error("Unknown permission category")]
    UnknownCategory,
    /// The host supplied a limit outside its supported range.
    #[error("{name} must be an integer from 1 to {ceiling}")]
    InvalidLimit {
        /// Web policy option name.
        name: &'static str,
        /// Largest supported value.
        ceiling: usize,
    },
    /// A grant identifier is invalid.
    #[error("Invalid permission grant")]
    InvalidGrant,
    /// A persistent grant must bind verified bytes with no ephemeral tokens.
    #[error("Persistent grants require verified identity and no ephemeral scope")]
    InvalidPersistentGrant,
    /// An ephemeral grant has no valid session generation.
    #[error("Ephemeral grants require a session generation")]
    InvalidSession,
    /// A session grant cannot be scoped to an individual request.
    #[error("Session grants cannot carry a request token")]
    UnexpectedRequest,
    /// A single-use grant must include the host's request token.
    #[error("Once grants require a request token")]
    MissingRequest,
    /// The session, request token or number of requirements is invalid.
    #[error("Invalid permission request")]
    InvalidRequest,
    /// One approval batch may concern only one rule subject.
    #[error("One decision grants one principal")]
    MixedPrincipals,
    /// There is insufficient space for this decision.
    #[error("Permission grant limit exceeded")]
    GrantLimitExceeded,
    /// Serialized persistent grants exceed the document budget.
    #[error("Persistent permission document exceeds its size limit")]
    DocumentTooLarge,
    /// A stored grant document failed validation.
    #[error("invalid-state")]
    InvalidState,
    /// A stored default rule document failed validation.
    #[error("invalid-rules")]
    InvalidRules,
    /// An unknown policy format cannot supply authority.
    #[error("unsupported-version")]
    UnsupportedVersion,
    /// A rule cannot target both an operation and an entire domain.
    #[error("A rule targets a domain or an operation, not both")]
    AmbiguousTarget,
    /// The rule table is full.
    #[error("Permission rule limit exceeded")]
    RuleLimitExceeded,
    /// A rule key is malformed.
    #[error("Invalid permission rule")]
    InvalidRule,
    /// Empty, unbounded or unsafe napplet key.
    #[error("Invalid permission rule subject")]
    InvalidSubject,
}
