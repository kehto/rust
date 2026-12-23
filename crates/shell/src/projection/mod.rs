//! NIP-5D browser projection for hosts that supply their own webview.
//!
//! Use [`prepare_napplet_srcdoc`] with a [`VerifiedArtifact`]. Pass the
//! result as data to the trusted parent document. Never interpolate applet
//! HTML into host source, accept a child-supplied identity or expose native
//! APIs in subframes.
//!
//! [`WEB_PROJECTION_JS`] creates the sandbox, checks the source of the
//! initial `napplet.hello` and owns the channel. The prelude and CSP are
//! injected only in the rendered copy. The signed artifact stays unchanged.
//!
//! The transport follows [NIP-5D at c56ab13d](https://github.com/dskvr/nips/blob/c56ab13d448b9995db58885813e9901569a96218/5D.md).
//! [NAP-SHELL](https://github.com/napplet/naps/blob/005a70fd3e3f80f8221219c298c3a74170735b82/naps/NAP-SHELL.md)
//! is optional. Its readiness exchange has no effect on other domain grants.
//!
//! The browser binding always restricts nested contexts and resource hints.
//! Kehto Web's experimental lock opt-outs are unavailable in this projection.

mod csp;
mod markup;

pub use csp::*;
pub use markup::{napplet_markup_has_frame, napplet_markup_has_resource_hint};

use kehto_nip::{ManifestFormat, VerifiedArtifact};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// The only sandbox token applied to napplet frames.
pub const SANDBOX: &str = "allow-scripts";

/// Self-contained ES module for the trusted embedding document.
///
/// Serve this as JavaScript. Bind callbacks to one Rust frame identifier.
/// The host chooses how callbacks cross its trusted native IPC boundary.
/// Never expose that boundary to the sandbox. Configure the host's CSP
/// to permit the frame's inline bootstrap and set Referrer-Policy to
/// `no-referrer` or emit [`render_napplet_referrer_policy_meta`]. Consider
/// [`render_napplet_host_base`] to avoid sharing host query parameters.
/// The module enforces [`HOST_CSP`] on the embedding page.
///
/// The optional `onUnroutedMessage` observer sees only the envelope type,
/// origin and reason for messages outside all mounted applets. Reasons are
/// `no-source-window` and `unregistered-window`. A shared observer receives
/// one callback per event until its final mount closes.
///
/// The module also exports `installNappletFramePolicy`,
/// `assertNappletFramePolicy`, `hasNappletFramePolicy`,
/// `denyNappletControllerAccess`, `denyNappletReferrer`,
/// `hasNappletReferrerPolicy` and `hasNappletReferrerPolicyMeta` for hosts
/// that prepare their page before the first mount.
/// `mountNapplet` repeats the static markup checks in a detached fragment
/// using the destination engine. The same checks are available separately
/// as `nappletMarkupHasFrame`, `nappletMarkupHasResourceHint`,
/// `assertNappletHasNoFrame` and `assertNappletHasNoResourceHint`.
///
/// ```js
/// import { mountNapplet } from "./projection.js";
/// const frame = mountNapplet(container, prepared.srcdoc, {
///   onHello: () => bridge.bind(prepared.frameId),
///   onMessage: message => bridge.dispatch(prepared.frameId, message),
///   onClose: reason => bridge.retire(prepared.frameId, reason),
/// });
/// bridge.onReply(prepared.frameId, message => frame.send(message));
/// // Call frame.destroy() when the host closes the window.
/// ```
pub const WEB_PROJECTION_JS: &str = include_str!("browser.js");

/// Optional trusted parent module. It exports `createFlowService`. Bind
/// its endpoint to the exact [`crate::ShellBridge::flow_command`] on this mount.
/// The prelude and this module share the pinned projection's value inspector.
pub const WEB_FLOW_JS: &str = concat!(
    "const inspectFlowPayload = ",
    include_str!("vendor/flow-payload.js"),
    ";\n",
    include_str!("flow.js"),
);

/// Domains for which the bundled prelude supplies actual browser operations.
///
/// Membership here describes bindings only. The host still controls
/// service availability, manifest compatibility and per-document grants.
pub const SUPPORTED_DOMAINS: &[&str] = &[
    "ble", "common", "config", "count", "cvm", "dm", "flow", "fs", "gamepad", "identity", "inc",
    "intent", "keys", "link", "lists", "media", "notify", "outbox", "relay", "resource", "serial",
    "shell", "storage", "theme", "upload", "webrtc",
];

/// Per-document compatibility settings for the injected namespace.
///
/// These never add a domain or grant authority. Configure each frame before
/// launch. See `docs/compatibility.md` for the migration and warning policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NappletCompatOptions {
    /// With both intent and INC granted, an exact-topic legacy listener can
    /// consume delivery when no `intent.onDelivery` handler exists. The first
    /// such use warns once per frame. Set to false to reserve all deliveries
    /// for the canonical handler. Defaults to true for Kehto Web parity.
    pub intent_over_inc: bool,
}

impl Default for NappletCompatOptions {
    fn default() -> Self {
        Self {
            intent_over_inc: true,
        }
    }
}

/// A failure while preparing browser policy or a verified document.
///
/// Errors omit applet data, credentials and host-supplied origins.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum ProjectionError {
    /// Only manifests carrying a single signed artifact hash can execute.
    #[error("NIP-5D requires a current single-artifact manifest")]
    LegacyManifest,
    /// The prelude has no binding for a requested domain.
    #[error("unsupported domain in browser projection")]
    UnsupportedDomain,
    /// A frame-like element could create a second browsing context.
    #[error("napplet markup declares a nested browsing context")]
    NestedContext,
    /// A link relation could bypass the document's network policy.
    #[error("napplet markup declares a dns-prefetch, preconnect or prerender link")]
    ResourceHint,
    /// An origin contains a path, wildcard, credential or invalid scheme.
    #[error("browser permissions require an exact HTTP(S) or WebSocket origin")]
    InvalidOrigin,
    /// The host exceeded the per-launch source budget.
    #[error("at most 128 remote sources can be requested per launch")]
    TooManySources,
    /// The supplied directive cannot be granted by this host policy.
    #[error("unsupported CSP directive")]
    UnsupportedDirective,
    /// A policy source expression is malformed or permits JavaScript evaluation.
    #[error("invalid CSP source list")]
    InvalidSource,
    /// The CSP would suppress the mandatory prelude.
    #[error("CSP must permit the inline namespace bootstrap")]
    BootstrapBlocked,
    /// The connect-src override is wider than the explicit grants.
    #[error("connection origin was not granted")]
    UngrantedConnection,
    /// A direct document lacks grants or a mediated document requests direct access.
    #[error("remote sources require direct-network mode and vice versa")]
    LaunchModeMismatch,
}

/// Render a self-contained, locked browser binding for exact host grants.
///
/// The script opens one private MessageChannel, then installs only the named
/// operations. A duplicate grant has no effect and missing bindings fail closed.
/// Use [`prepare_napplet_srcdoc`] for a loadable document.
///
/// ```
/// use kehto_shell::render_napplet_namespace_prelude;
/// let prelude = render_napplet_namespace_prelude(&["theme".into()])?;
/// assert!(prelude.starts_with("<script data-kehto-nip5d-injection>"));
/// # Ok::<(), kehto_shell::ProjectionError>(())
/// ```
pub fn render_napplet_namespace_prelude(domains: &[String]) -> Result<String, ProjectionError> {
    render_napplet_namespace_prelude_with_options(domains, &NappletCompatOptions::default())
}

/// Render the locked browser binding with an explicit compatibility policy.
pub fn render_napplet_namespace_prelude_with_options(
    domains: &[String],
    options: &NappletCompatOptions,
) -> Result<String, ProjectionError> {
    let mut selected = Vec::new();
    for domain in domains {
        if !SUPPORTED_DOMAINS.contains(&domain.as_str()) {
            return Err(ProjectionError::UnsupportedDomain);
        }
        if !selected.contains(&domain) {
            selected.push(domain);
        }
    }
    // Only the ASCII literals above reach this JSON array.
    let encoded = serde_json::to_string(&selected).expect("domain names serialize as strings");
    let template =
        include_str!("vendor/prelude.html").replace(r#"["__KEHTO_DOMAINS__"]"#, &encoded);
    let template = if domains.iter().any(|name| name == "flow") {
        template.replace("/*__KEHTO_FLOW__*/null", include_str!("vendor/flow.js"))
    } else {
        template
    };
    if options.intent_over_inc {
        Ok(template)
    } else {
        Ok(template.replace(r#"{"intentOverInc":true}"#, r#"{"intentOverInc":false}"#))
    }
}

/// Reject non-executable manifests and prohibited markup before asking for
/// browser permissions. Document preparation always repeats these checks.
pub fn validate_napplet_markup(artifact: &VerifiedArtifact) -> Result<(), ProjectionError> {
    if artifact.manifest().format != ManifestFormat::Current {
        return Err(ProjectionError::LegacyManifest);
    }
    let scan = markup::inspect(artifact.index_html());
    scan.reject_frame()?;
    scan.reject_hint()
}

/// Reject markup containing an authored nested browsing context.
pub fn assert_napplet_has_no_frame(html: &str) -> Result<(), ProjectionError> {
    markup::inspect(html).reject_frame()
}

/// Reject markup containing a prohibited connection hint.
pub fn assert_napplet_has_no_resource_hint(html: &str) -> Result<(), ProjectionError> {
    markup::inspect(html).reject_hint()
}

/// A checked CSP paired with the original immutable verified document.
///
/// The intermediate preserves provenance through both injection stages.
/// Use [`inject_napplet_namespace_prelude`] before mounting.
pub struct NappletCspDocument<'a> {
    verified_html: &'a str,
    policy: String,
}

impl<'a> NappletCspDocument<'a> {
    fn new(artifact: &'a VerifiedArtifact, policy: String) -> Result<Self, ProjectionError> {
        validate_napplet_markup(artifact)?;
        Ok(Self {
            verified_html: artifact.index_html(),
            policy,
        })
    }

    /// Render the intermediate document for inspection. It has no bootstrap.
    pub fn to_html(&self) -> String {
        markup::insert_head(self.verified_html, &csp::meta(&self.policy))
    }

    fn with_namespace(
        &self,
        domains: &[String],
        options: &NappletCompatOptions,
    ) -> Result<String, ProjectionError> {
        let mut head = csp::meta(&format!("{}; {TRUSTED_TYPES_DIRECTIVES}", self.policy));
        head.push_str(&render_napplet_namespace_prelude_with_options(
            domains, options,
        )?);
        Ok(markup::insert_head(self.verified_html, &head))
    }
}

/// Pair a verified artifact with an explicit host policy for staged injection.
///
/// Host overrides can expand the network policy. Only pass trusted options
/// after approving their permissions. For automatic source classification
/// and admission use [`crate::ShellBridge`].
///
/// ```
/// use kehto_nip::VerifiedArtifact;
/// use kehto_shell::{inject_napplet_csp, inject_napplet_namespace_prelude, ProjectionError};
/// fn render(app: &VerifiedArtifact) -> Result<String, ProjectionError> {
///     let protected = inject_napplet_csp(app, &Default::default())?;
///     inject_napplet_namespace_prelude(&protected, &["theme".into()])
/// }
/// ```
pub fn inject_napplet_csp<'a>(
    artifact: &'a VerifiedArtifact,
    options: &NappletCspOptions,
) -> Result<NappletCspDocument<'a>, ProjectionError> {
    NappletCspDocument::new(artifact, build_napplet_csp(options)?)
}

/// Render a checked document with its CSP, realm locks and namespace
/// together before authored code. A second parse of a host-generated CSP
/// string is unnecessary, so authored meta tags cannot move the bootstrap.
pub fn inject_napplet_namespace_prelude(
    document: &NappletCspDocument<'_>,
    domains: &[String],
) -> Result<String, ProjectionError> {
    document.with_namespace(domains, &NappletCompatOptions::default())
}

/// Assemble the baseline CSP and prelude ahead of every authored script.
///
/// Pass the returned string directly to `mountNapplet` from [`WEB_PROJECTION_JS`].
/// Grant decisions belong to the host. A manifest's R and O tags do not grant
/// access to domains.
pub fn prepare_napplet_srcdoc(
    artifact: &VerifiedArtifact,
    domains: &[String],
) -> Result<String, ProjectionError> {
    let document = NappletCspDocument::new(artifact, NAPPLET_CSP.into())?;
    inject_napplet_namespace_prelude(&document, domains)
}

/// Prepare an admitted document after the host has approved the exact
/// requirements from [`classify_browser_remote_sources`]. Empty sources
/// use the closed isolated policy.
pub fn prepare_napplet_srcdoc_with_sources(
    artifact: &VerifiedArtifact,
    domains: &[String],
    sources: &[BrowserRemoteSource],
) -> Result<String, ProjectionError> {
    prepare_napplet_srcdoc_with_options(
        artifact,
        domains,
        sources,
        &NappletCompatOptions::default(),
    )
}

/// Prepare an admitted document with explicit grants and per-frame
/// compatibility settings. Pass an empty source slice for isolated mode.
pub fn prepare_napplet_srcdoc_with_options(
    artifact: &VerifiedArtifact,
    domains: &[String],
    sources: &[BrowserRemoteSource],
    options: &NappletCompatOptions,
) -> Result<String, ProjectionError> {
    let mode = if sources.is_empty() {
        BrowserLaunchMode::Isolated
    } else {
        BrowserLaunchMode::DirectNetwork
    };
    let policy = build_approved_napplet_csp(mode, sources)?;
    NappletCspDocument::new(artifact, policy)?.with_namespace(domains, options)
}
