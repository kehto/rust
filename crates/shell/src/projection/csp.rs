//! Separate browser source policy from authority conveyed by NAP grants.
use super::ProjectionError;
use kehto_firewall::{PermissionCategory, PermissionRequirement, PermissionScope};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use url::Url;

/// Navigation policy for the **embedding page**, applied before frame creation.
pub const NAPPLET_FRAME_POLICY: &str = "frame-src 'none'";

/// Embedding page CSP installed by the browser module.
pub const HOST_CSP: &str = NAPPLET_FRAME_POLICY;

/// Referrer policy for both the embedding page and the napplet iframe.
pub const NAPPLET_REFERRER_POLICY: &str = "no-referrer";

/// NIP-5D baseline for the **napplet document**.
pub const NAPPLET_CSP: &str = concat!(
    "default-src 'none'; script-src 'unsafe-inline' 'wasm-unsafe-eval'; ",
    "style-src 'unsafe-inline'; img-src data: blob:; font-src data:; ",
    "connect-src 'none'; worker-src 'none'; child-src 'none'; frame-src 'none'; ",
    "media-src 'none'; object-src 'none'; manifest-src 'none'; ",
    "base-uri 'none'; form-action 'none'"
);

/// Required by the nested-context and resource-hint guards in the prelude.
pub const TRUSTED_TYPES_DIRECTIVES: &str =
    "require-trusted-types-for 'script'; trusted-types default";

const REMOTE: &[&str] = &[
    "connect-src",
    "script-src",
    "style-src",
    "img-src",
    "font-src",
    "worker-src",
    "media-src",
];

const OPTIONAL: &[&str] = &[
    "script-src-elem",
    "script-src-attr",
    "style-src-elem",
    "style-src-attr",
];

/// How this document may obtain resources.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BrowserLaunchMode {
    /// Block all direct remote sources.
    Isolated,
    /// Fetch through the host's NAP-RESOURCE service.
    MediatedResource,
    /// Permit only separately approved CSP origins.
    DirectNetwork,
}

/// One request for browser authority. An origin grant is directive-specific.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowserRemoteSource {
    /// One of connect-src, script-src, style-src, img-src, font-src, worker-src or media-src.
    pub directive: String,
    /// An exact HTTP(S) origin. Only connect-src may use WS(S).
    pub origin: String,
}

/// Host CSP overrides for the standalone policy renderer.
///
/// The admitted-document path only accepts classified browser sources.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct NappletCspOptions {
    /// Explicit direct connection grants, subject to narrowing by connect-src.
    pub connect_origins: Vec<String>,
    /// Complete replacement source lists for supported directives.
    pub directives: BTreeMap<String, Vec<String>>,
}

fn exact_origin(input: &str) -> Result<String, ProjectionError> {
    let bad = ProjectionError::InvalidOrigin;
    let url = Url::parse(input).map_err(|_| bad)?;
    let prefix = format!("{}://", url.scheme());
    let authority = input.strip_prefix(&prefix).ok_or(bad)?;
    let authority = authority.strip_suffix('/').unwrap_or(authority);
    if !matches!(url.scheme(), "https" | "http" | "ws" | "wss")
        || authority.is_empty()
        || authority.contains([
            '/', '@', '?', '#', '*', '%', '\\', ';', ',', '"', '<', '>', '\'', '`',
        ])
        || authority
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(bad);
    }
    Ok(url.origin().ascii_serialization())
}

fn classified(
    sources: &[BrowserRemoteSource],
) -> Result<BTreeSet<BrowserRemoteSource>, ProjectionError> {
    if sources.len() > 128 {
        return Err(ProjectionError::TooManySources);
    }
    let mut result = BTreeSet::new();
    for source in sources {
        if !REMOTE.contains(&source.directive.as_str()) {
            return Err(ProjectionError::UnsupportedDirective);
        }
        let origin = exact_origin(&source.origin)?;
        if source.directive != "connect-src" && origin.starts_with("ws") {
            return Err(ProjectionError::InvalidOrigin);
        }
        result.insert(BrowserRemoteSource {
            directive: source.directive.clone(),
            origin,
        });
    }
    Ok(result)
}

/// Translate each unique remote source to an exact network permission.
///
/// CSP scheme upgrades still apply in the browser. Show those semantics to
/// users before granting browser authority.
///
/// ```
/// use kehto_shell::{classify_browser_remote_sources, BrowserRemoteSource};
/// let sources = [BrowserRemoteSource {
///     directive: "img-src".into(), origin: "https://images.example".into()
/// }];
/// let requirements = classify_browser_remote_sources(&sources)?;
/// assert_eq!(requirements[0].operation, "network.img-src");
/// # Ok::<(), kehto_shell::ProjectionError>(())
/// ```
pub fn classify_browser_remote_sources(
    sources: &[BrowserRemoteSource],
) -> Result<Vec<PermissionRequirement>, ProjectionError> {
    Ok(classified(sources)?
        .into_iter()
        .map(|source| PermissionRequirement {
            category: PermissionCategory::Network,
            domain: "network".into(),
            operation: format!("network.{}", source.directive),
            scope: PermissionScope::origin(source.origin),
        })
        .collect())
}

fn policy(mut directives: BTreeMap<String, String>) -> Result<String, ProjectionError> {
    let mut parts = Vec::new();
    for part in NAPPLET_CSP.split("; ") {
        let name = part.split_ascii_whitespace().next().unwrap_or(part);
        parts.push(match directives.remove(name) {
            Some(sources) => format!("{name} {sources}"),
            None => part.to_string(),
        });
    }
    for name in OPTIONAL {
        if let Some(sources) = directives.remove(*name) {
            parts.push(format!("{name} {sources}"));
        }
    }
    if !directives.is_empty() {
        return Err(ProjectionError::UnsupportedDirective);
    }
    Ok(parts.join("; "))
}

/// Build a closed policy from the launch mode and approved remote sources.
///
/// Direct browser access needs at least one source. Isolated and mediated
/// documents reject all remote origins.
pub fn build_approved_napplet_csp(
    mode: BrowserLaunchMode,
    sources: &[BrowserRemoteSource],
) -> Result<String, ProjectionError> {
    build_approved_napplet_csp_with_base(mode, sources, None)
}

/// As [`build_approved_napplet_csp`], optionally permitting a development base.
///
/// A base must be an already-approved, canonical HTTP(S) origin.
pub fn build_approved_napplet_csp_with_base(
    mode: BrowserLaunchMode,
    sources: &[BrowserRemoteSource],
    base_origin: Option<&str>,
) -> Result<String, ProjectionError> {
    let sources = classified(sources)?;
    if (mode == BrowserLaunchMode::DirectNetwork) == sources.is_empty() {
        return Err(ProjectionError::LaunchModeMismatch);
    }
    let mut rules = BTreeMap::new();
    if let Some(base) = base_origin {
        if !base.starts_with("http")
            || exact_origin(base)? != base
            || !sources.iter().any(|s| s.origin == base)
        {
            return Err(ProjectionError::InvalidOrigin);
        }
        rules.insert("base-uri".into(), base.into());
    }
    let mut script = "'unsafe-inline' 'wasm-unsafe-eval'".to_string();
    let mut style = "'unsafe-inline'".to_string();
    for source in sources {
        let directive = source.directive.as_str();
        let list = match directive {
            "script-src" => &mut script,
            "style-src" => &mut style,
            "img-src" => rules
                .entry(source.directive)
                .or_insert_with(|| "data: blob:".into()),
            "font-src" => rules
                .entry(source.directive)
                .or_insert_with(|| "data:".into()),
            _ => rules.entry(source.directive).or_default(),
        };
        if !list.is_empty() {
            list.push(' ');
        }
        list.push_str(&source.origin);
    }
    rules.insert("script-src".into(), script.clone());
    rules.insert("script-src-elem".into(), script);
    rules.insert("script-src-attr".into(), "'none'".into());
    rules.insert("style-src".into(), style.clone());
    rules.insert("style-src-elem".into(), style);
    rules.insert("style-src-attr".into(), "'unsafe-inline'".into());
    policy(rules)
}

fn valid_keyword(source: &str) -> bool {
    if matches!(
        source,
        "'none'"
            | "'self'"
            | "'unsafe-inline'"
            | "'wasm-unsafe-eval'"
            | "'unsafe-hashes'"
            | "'strict-dynamic'"
            | "'report-sample'"
    ) {
        return true;
    }
    let Some(token) = source.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) else {
        return false;
    };
    let Some((kind, value)) = token.split_once('-') else {
        return false;
    };
    matches!(kind, "nonce" | "sha256" | "sha384" | "sha512")
        && !value.trim_end_matches('=').is_empty()
        && value
            .trim_end_matches('=')
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"+/_-".contains(&c))
}

fn checked_sources(name: &str, values: &[String]) -> Result<Vec<String>, ProjectionError> {
    let mut result = Vec::new();
    for value in values {
        if value.is_empty()
            || !value.bytes().all(|b| b.is_ascii_graphic())
            || value.contains([';', ',', '"', '<', '>', '\\'])
            || value.contains('\'') && !valid_keyword(value)
        {
            return Err(ProjectionError::InvalidSource);
        }
        if !result.contains(value) {
            result.push(value.clone());
        }
    }
    if result.is_empty() || result.len() > 1 && result.iter().any(|s| s == "'none'") {
        return Err(ProjectionError::InvalidSource);
    }
    if matches!(name, "script-src" | "script-src-elem")
        && (!result.iter().any(|s| s == "'unsafe-inline'")
            || result.iter().any(|s| {
                s.starts_with("'nonce-") || s.starts_with("'sha") || s == "'strict-dynamic'"
            }))
    {
        return Err(ProjectionError::BootstrapBlocked);
    }
    Ok(result)
}

fn origins(values: &[String]) -> Result<BTreeSet<String>, ProjectionError> {
    values.iter().map(|s| exact_origin(s)).collect()
}

/// Build the web-compatible standalone policy, rejecting ungranted
/// connections and directives which block the inline bootstrap.
///
/// ```
/// use kehto_shell::{build_napplet_csp, NappletCspOptions, NAPPLET_CSP};
/// assert_eq!(build_napplet_csp(&NappletCspOptions::default())?, NAPPLET_CSP);
/// # Ok::<(), kehto_shell::ProjectionError>(())
/// ```
pub fn build_napplet_csp(options: &NappletCspOptions) -> Result<String, ProjectionError> {
    let grants = origins(&options.connect_origins)?;
    let mut directives = BTreeMap::new();
    if !grants.is_empty() {
        directives.insert(
            "connect-src".into(),
            grants.iter().cloned().collect::<Vec<_>>().join(" "),
        );
    }
    for (name, values) in &options.directives {
        let mut sources = checked_sources(name, values)?;
        if name == "connect-src" && sources[0] != "'none'" {
            let connections = origins(&sources)?;
            if !connections.is_subset(&grants) {
                return Err(ProjectionError::UngrantedConnection);
            }
            sources = connections.into_iter().collect();
        }
        directives.insert(name.clone(), sources.join(" "));
    }
    policy(directives)
}

pub(super) fn meta(policy: &str) -> String {
    let escaped = policy.replace('&', "&amp;").replace('"', "&quot;");
    format!(r#"<meta http-equiv="Content-Security-Policy" content="{escaped}">"#)
}

/// Render the host page's first-party frame restriction as a meta element.
pub fn render_napplet_frame_policy_meta() -> String {
    meta(HOST_CSP)
}

/// Suppress the embedding URL in the napplet's `document.referrer`.
///
/// Emit this in the host page head or set the corresponding HTTP header.
/// Setting a referrer policy on the iframe alone is insufficient in WebKit.
pub fn render_napplet_referrer_policy_meta() -> String {
    format!(r#"<meta name="referrer" content="{NAPPLET_REFERRER_POLICY}">"#)
}

/// Omit the host filename, query and fragment from inherited `document.baseURI`.
///
/// Place this in the host head before relative URLs. It preserves the host
/// directory, so keep secrets out of the parent path. Fragment-only and
/// query-only links will also resolve against that directory.
pub fn render_napplet_host_base() -> &'static str {
    r#"<base href="./">"#
}

/// Render the standalone napplet policy as a safely escaped meta element.
pub fn render_napplet_csp_meta(options: &NappletCspOptions) -> Result<String, ProjectionError> {
    Ok(meta(&build_napplet_csp(options)?))
}
