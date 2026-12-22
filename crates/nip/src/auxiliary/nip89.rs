//! Discover applications from NIP-89 handler information and recommendations.
//!
//! ```
//! use kehto_nip::{
//!     HANDLER_INFORMATION_KIND, HandlerEntityValues, HandlerPlatform, NostrEvent,
//!     build_handler_url, handles_kind, parse_handler_information,
//! };
//!
//! let event = NostrEvent {
//!     kind: HANDLER_INFORMATION_KIND,
//!     tags: vec![
//!         vec!["k".into(), "1".into()],
//!         vec!["web".into(), "https://app.example/e/<bech32>".into(), "nevent".into()],
//!     ],
//!     ..Default::default()
//! };
//! let info = parse_handler_information(&event);
//! assert!(handles_kind(&info, 1));
//! let target = &info.platforms[&HandlerPlatform::Web][0];
//! let entity = HandlerEntityValues { bech32: Some("nevent1abc".into()), raw: None };
//! assert_eq!(build_handler_url(target, &entity).unwrap(), "https://app.example/e/nevent1abc");
//! ```

use crate::NostrEvent;
use indexmap::{IndexMap, IndexSet};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// An application describing the kinds it handles.
pub const HANDLER_INFORMATION_KIND: u16 = 31990;
/// A user's recommendations for opening a particular kind.
pub const HANDLER_RECOMMENDATION_KIND: u16 = 31989;

/// Platform tags recognized in a handler announcement.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HandlerPlatform {
    /// Browser URL.
    Web,
    /// iOS application link.
    Ios,
    /// Android application link.
    Android,
    /// macOS application link.
    Macos,
    /// Windows application link.
    Windows,
    /// Linux application link.
    Linux,
}

impl HandlerPlatform {
    /// Exact tag name used in a handler event.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Ios => "ios",
            Self::Android => "android",
            Self::Macos => "macos",
            Self::Windows => "windows",
            Self::Linux => "linux",
        }
    }
}

/// Supported platform tags in the order used by `@kehto/nip/89`.
pub const HANDLER_PLATFORMS: [HandlerPlatform; 6] = [
    HandlerPlatform::Web,
    HandlerPlatform::Ios,
    HandlerPlatform::Android,
    HandlerPlatform::Macos,
    HandlerPlatform::Windows,
    HandlerPlatform::Linux,
];

/// One URL template advertised by an application.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HandlerTarget {
    /// Application URL, possibly containing `<bech32>` or `<raw>`.
    pub url: String,
    /// Optional entity name, such as `naddr` or `nevent`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entity: Option<String>,
}

impl AsRef<str> for HandlerTarget {
    fn as_ref(&self) -> &str {
        &self.url
    }
}

/// Parsed kind-31990 information. The host decides which applications it trusts.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HandlerInformation {
    /// Handler author's public key.
    pub pubkey: String,
    /// Last `d` tag value, empty when absent.
    pub identifier: String,
    /// Address in `31990:pubkey:identifier` form.
    pub address: String,
    /// Distinct integer `k` values in announcement order.
    pub kinds: Vec<i64>,
    /// Metadata object, empty if the content is malformed or has another shape.
    pub metadata: Map<String, Value>,
    /// URL templates grouped by platform, in tag order.
    pub platforms: IndexMap<HandlerPlatform, Vec<HandlerTarget>>,
}

// Match the web parser's Number(value) and Number.isInteger checks for the
// representable range. Presence of an empty tag value differs from omission.
fn kind_number(value: Option<&String>) -> Option<i64> {
    let value = value?.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if value.is_empty() {
        return Some(0);
    }
    for (prefix, radix) in [("0x", 16), ("0b", 2), ("0o", 8)] {
        if value
            .get(..2)
            .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
        {
            let digits = &value[2..];
            if digits.starts_with(['+', '-']) {
                return None;
            }
            return i64::from_str_radix(digits, radix).ok();
        }
    }
    let number: f64 = value.parse().ok()?;
    let min = i64::MIN as f64;
    (number.fract() == 0.0 && (min..-min).contains(&number)).then_some(number as i64)
}

/// Extract supported kinds, metadata and platform templates from a handler event.
///
/// The caller checks the kind and signature. For a NIP-5D shell handler,
/// inspect the original `N` tags separately for advertised domains. Those
/// advertisements never grant capabilities to a loaded applet.
pub fn parse_handler_information(event: &NostrEvent) -> HandlerInformation {
    let mut identifier = String::new();
    let mut kinds = IndexSet::new();
    let mut platforms: IndexMap<_, Vec<_>> = IndexMap::new();
    for tag in &event.tags {
        let Some(name) = tag.first() else { continue };
        match name.as_str() {
            "d" => identifier = tag.get(1).cloned().unwrap_or_default(),
            "k" => kinds.extend(kind_number(tag.get(1))),
            _ => {
                if let Some(url) = tag.get(1).filter(|url| !url.is_empty())
                    && let Some(platform) =
                        HANDLER_PLATFORMS.into_iter().find(|p| p.as_str() == name)
                {
                    platforms.entry(platform).or_default().push(HandlerTarget {
                        url: url.clone(),
                        entity: tag.get(2).cloned(),
                    });
                }
            }
        }
    }
    HandlerInformation {
        pubkey: event.pubkey.clone(),
        address: format!("{HANDLER_INFORMATION_KIND}:{}:{identifier}", event.pubkey),
        identifier,
        kinds: kinds.into_iter().collect(),
        metadata: serde_json::from_str(&event.content).unwrap_or_default(),
        platforms,
    }
}

/// Check whether a handler explicitly advertises an event kind.
pub fn handles_kind(info: &HandlerInformation, kind: impl Into<i64>) -> bool {
    info.kinds.contains(&kind.into())
}

/// Values available for URL template expansion.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandlerEntityValues {
    /// Encoded NIP-19 entity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bech32: Option<String>,
    /// Raw hex ID or address.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw: Option<String>,
}

/// Expand a [`HandlerTarget`] or a template string, returning `None` if a value is missing.
///
/// The web helper also supports a `<raw>` coordinate. Its replacement string
/// follows JavaScript's dollar substitution rules, including `$$` and `$&`.
/// The result is untrusted text. Apply the host's URL policy before opening it.
pub fn build_handler_url(target: impl AsRef<str>, values: &HandlerEntityValues) -> Option<String> {
    let template = target.as_ref();
    if (template.contains("<bech32>") && values.bech32.is_none())
        || (template.contains("<raw>") && values.raw.is_none())
    {
        return None;
    }
    let encoded = substitute(
        template,
        "<bech32>",
        values.bech32.as_deref().unwrap_or_default(),
    );
    Some(substitute(
        &encoded,
        "<raw>",
        values.raw.as_deref().unwrap_or_default(),
    ))
}

// The web implementation uses String.replace with a global, capture-free
// pattern. Raw address identifiers can include dollars and non-ASCII text.
fn substitute(source: &str, marker: &str, replacement: &str) -> String {
    if !replacement.contains('$') {
        return source.replace(marker, replacement);
    }
    let mut expanded = String::new();
    let mut previous = 0;
    for (at, _) in source.match_indices(marker) {
        expanded.push_str(&source[previous..at]);
        previous = at + marker.len();
        let mut chars = replacement.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '$' {
                match chars.peek() {
                    Some('$') => expanded.push('$'),
                    Some('&') => expanded.push_str(marker),
                    Some('`') => expanded.push_str(&source[..at]),
                    Some('\'') => expanded.push_str(&source[previous..]),
                    _ => {
                        expanded.push(c);
                        continue;
                    }
                }
                chars.next();
            } else {
                expanded.push(c);
            }
        }
    }
    expanded.push_str(&source[previous..]);
    expanded
}

/// One recommended handler coordinate and the optional hints that came with it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandlerRecommendationEntry {
    /// Verbatim `31990:` coordinate.
    pub address: String,
    /// Handler author's public key, when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handler_pubkey: Option<String>,
    /// Handler identifier extracted from the coordinate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
    /// Suggested relay hosting the handler event.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relay: Option<String>,
    /// Optional platform marker.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
}

/// Recommendations supplied by one user in kind 31989.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandlerRecommendation {
    /// Public key of the recommending user.
    pub pubkey: String,
    /// Event kind from the last `d` tag, if it holds an integer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recommended_kind: Option<i64>,
    /// Endorsed handlers in event order.
    pub recommendations: Vec<HandlerRecommendationEntry>,
}

/// Read recommendations for kind-31990 handlers, ignoring other coordinates.
pub fn parse_handler_recommendation(event: &NostrEvent) -> HandlerRecommendation {
    let mut recommended_kind = None;
    let mut recommendations = Vec::new();
    for tag in &event.tags {
        match tag.as_slice() {
            [name, ..] if name == "d" => recommended_kind = kind_number(tag.get(1)),
            [name, address, ..] if name == "a" && address.starts_with("31990:") => {
                let mut fields = address.split(':').skip(1);
                recommendations.push(HandlerRecommendationEntry {
                    address: address.clone(),
                    handler_pubkey: fields.next().filter(|s| !s.is_empty()).map(str::to_owned),
                    identifier: fields.next().map(str::to_owned),
                    relay: tag.get(2).filter(|s| !s.is_empty()).cloned(),
                    platform: tag.get(3).filter(|s| !s.is_empty()).cloned(),
                });
            }
            _ => {}
        }
    }
    HandlerRecommendation {
        pubkey: event.pubkey.clone(),
        recommended_kind,
        recommendations,
    }
}
