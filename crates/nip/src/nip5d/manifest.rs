use super::PublicationText;
use super::legacy::parse_legacy_manifest;
use super::{
    NappletResolutionError as Error, PresentationMedia, ResolutionResult, SCREENSHOT_FORMATS,
    SourceArchive, parse_presentation_media, parse_source_metadata, tags_named, unique_tag,
};
use crate::{NostrEvent, PathEntry, lowercase_hex};
use indexmap::IndexSet;
use serde::{Deserialize, Serialize};

/// Immutable snapshot of a napplet.
pub const NAPPLET_KIND_SNAPSHOT: u16 = 5129;
/// Author's replaceable unnamed napplet.
pub const NAPPLET_KIND_ROOT: u16 = 15129;
/// Addressable, named napplet.
pub const NAPPLET_KIND_NAMED: u16 = 35129;
/// All NIP-5D manifest kinds.
pub const NAPPLET_KINDS: [u16; 3] = [NAPPLET_KIND_SNAPSHOT, NAPPLET_KIND_ROOT, NAPPLET_KIND_NAMED];

/// Whether a Nostr kind can describe a napplet manifest.
pub fn is_napplet_manifest_kind(kind: u16) -> bool {
    NAPPLET_KINDS.contains(&kind)
}

/// Schema selected by the single signed `x` tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ManifestFormat {
    /// One self-contained artifact with its SHA-256 digest.
    Current,
    /// Compatibility format for signed NIP-5A aggregates.
    Legacy,
}

/// Projection of an advertised convention for a role in the catalog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Archetype {
    /// Role advertised by `z`.
    pub slug: String,
    /// Stable queryless convention identity.
    pub convention: String,
    /// Advertised parameter names in order.
    pub params: Vec<String>,
}

/// Queryless intent advertisement from an eligible `i` tag.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntentDeclaration {
    /// Convention URI.
    pub identity: String,
    /// Advertised parameter names in order.
    pub parameters: Vec<String>,
}

/// Supported icon declaration. Verify the digest and decode the image before display.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NappletIcon {
    /// SHA-256 of the entire icon.
    pub sha256: String,
    /// Supported declared image MIME type.
    pub mime_type: String,
}

/// A parsed description. A manifest can be inspected before authentication,
/// so never use one by itself as a verified identity or grant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NappletManifest {
    /// Single-blob or legacy multi-file format.
    pub format: ManifestFormat,
    /// Signed Nostr event kind.
    pub kind: u16,
    /// Declared signing public key.
    pub pubkey: String,
    /// Exact named identifier, empty for root and snapshot manifests.
    pub d_tag: String,
    /// Opaque identifier for the intent catalog.
    pub catalog_id: String,
    /// Single-blob hash or legacy aggregate.
    pub artifact_hash: String,
    /// Web-compatible name for the same content identity.
    pub aggregate_hash: String,
    /// Exact list of files to verify.
    pub paths: Vec<PathEntry>,
    /// Untrusted Blossom server hints.
    pub servers: Vec<String>,
    /// Required domains, distinct and in declaration order.
    pub requires: Vec<String>,
    /// Optional domains whose absence does not prevent loading.
    pub optional: Vec<String>,
    /// Current manifests' independent role advertisements.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archetype_slugs: Option<Vec<String>>,
    /// Current manifests' eligible queryless intent hints.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub intents: Option<Vec<IntentDeclaration>>,
    /// Eligible contracts for current manifests. Legacy pairs are metadata
    /// only and cannot serve as NAP-INTENT advertisements.
    pub archetypes: Vec<Archetype>,
    /// Untrusted display title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Plain text. Hosts must never interpret this as markup.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Informational repository location.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Full commit pin associated with an accepted source.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_commit: Option<String>,
    /// Independent archive with its own digest.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_archive: Option<SourceArchive>,
    /// Content-addressed icon hint.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<NappletIcon>,
    /// Usable screenshot declarations in manifest order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screenshots: Option<Vec<PresentationMedia>>,
    /// A single preview declaration, if usable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<PresentationMedia>,
    /// Immediate snapshot antecedent, never a resolution dependency.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Snapshot lineage origin, never a resolution dependency.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
}

/// Derive the host's opaque NAP-INTENT catalog key, preserving the literal `d`
/// value. Snapshot keys follow the event ID. Root and named keys follow the
/// publisher. Verify the event before using this to address another applet.
pub fn get_napplet_catalog_id(event: &NostrEvent) -> ResolutionResult<String> {
    if !lowercase_hex(&event.pubkey, 64) {
        return Err(Error::invalid("napplet manifest pubkey is invalid"));
    }
    let kind = event.kind;
    let key = match kind {
        NAPPLET_KIND_SNAPSHOT if lowercase_hex(&event.id, 64) => event.id.clone(),
        NAPPLET_KIND_SNAPSHOT => return Err(Error::invalid("napplet snapshot id is invalid")),
        NAPPLET_KIND_ROOT => event.pubkey.clone(),
        NAPPLET_KIND_NAMED => {
            let d = single(&event.tags, "d")?.ok_or_else(|| {
                Error::invalid("named napplet manifest must have one non-empty d tag")
            })?;
            format!("{}:{d}", event.pubkey)
        }
        _ => return Err(Error::invalid("unsupported napplet manifest kind")),
    };
    Ok(format!("nip5d:{kind}:{key}"))
}

fn single(tags: &[Vec<String>], name: &str) -> ResolutionResult<Option<String>> {
    let mut matches = tags_named(tags, name);
    match (matches.next(), matches.next()) {
        (None, _) => Ok(None),
        (Some([_, value]), None) if !value.is_empty() => Ok(Some(value.clone())),
        _ => Err(Error::invalid(format!(
            "manifest {name} tag must have one value and occur at most once"
        ))),
    }
}

pub(super) fn values(tags: &[Vec<String>], name: &str) -> Vec<String> {
    tags_named(tags, name)
        .filter_map(|tag| tag.get(1))
        .filter(|value| !value.is_empty())
        .cloned()
        .collect()
}

pub(super) fn valid_slug(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('-')
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn declarations(tags: &[Vec<String>], name: &str) -> ResolutionResult<Vec<String>> {
    let mut domains = IndexSet::new();
    for tag in tags_named(tags, name) {
        match tag {
            [_, domain] if valid_slug(domain) && domain.as_bytes()[0].is_ascii_lowercase() => {
                domains.insert(domain.clone());
            }
            _ => return Err(Error::invalid(format!("invalid {name} declaration"))),
        }
    }
    Ok(domains.into_iter().collect())
}

pub(super) fn convention_role(convention: &str) -> Option<&str> {
    let path = convention.strip_prefix("napplet:")?;
    let (role, action) = path.split_once('/')?;
    (!role.is_empty()
        && !action.is_empty()
        && !action.contains('/')
        && !path.contains(['?', '#'])
        && !path.contains(char::is_whitespace))
    .then_some(role)
}

fn contracts(tags: &[Vec<String>], roles: &IndexSet<String>) -> Vec<Archetype> {
    // NAP-INTENT requires a matching role anywhere in the manifest, regardless
    // of ordering. Broken advertisements do not invalidate the applet.
    tags_named(tags, "i")
        .filter_map(|tag| {
            let convention = tag.get(1)?;
            let slug = convention_role(convention)?;
            let params = &tag[2..];
            if !roles.contains(slug)
                || params
                    .iter()
                    .any(|s| s.is_empty() || s.contains(char::is_whitespace))
            {
                return None;
            }
            Some(Archetype {
                slug: slug.into(),
                convention: convention.clone(),
                params: params.to_vec(),
            })
        })
        .collect()
}

fn parse_icon(tags: &[Vec<String>]) -> Option<NappletIcon> {
    let [_, hash, mime] = unique_tag(tags, "icon")? else {
        return None;
    };
    (lowercase_hex(hash, 64) && SCREENSHOT_FORMATS.contains(&mime.as_str())).then(|| NappletIcon {
        sha256: hash.clone(),
        mime_type: mime.clone(),
    })
}

fn lineage(
    tags: &[Vec<String>],
    name: &str,
    kind: u16,
    text: PublicationText,
) -> ResolutionResult<Option<String>> {
    let Some(address) = single(tags, name)? else {
        return Ok(None);
    };
    let mut parts = address.splitn(3, ':');
    let shape = (parts.next(), parts.next(), parts.next());
    let usable = match shape {
        (Some("35129"), Some(pubkey), Some(d)) => {
            lowercase_hex(pubkey, 64) && text.valid_lineage_id(d)
        }
        (Some("15129"), Some(pubkey), Some("")) => lowercase_hex(pubkey, 64),
        _ => false,
    };
    if kind != NAPPLET_KIND_SNAPSHOT || !usable {
        return Err(Error::invalid(
            "lineage must be a napplet address on a snapshot",
        ));
    }
    Ok(Some(address))
}

/// Parse a manifest without trusting the signature, server hints or declarations.
///
/// Explicit legacy markers select the compatibility parser. A malformed current
/// event is never retried under a more permissive schema.
pub fn parse_napplet_manifest(event: &NostrEvent) -> ResolutionResult<NappletManifest> {
    parse_with_text(event, PublicationText::Strict)
}

pub(super) fn parse_with_text(
    event: &NostrEvent,
    text: PublicationText,
) -> ResolutionResult<NappletManifest> {
    if !is_napplet_manifest_kind(event.kind) {
        return Err(Error::invalid("not a NIP-5D napplet kind"));
    }
    let tags = &event.tags;
    let x = unique_tag(tags, "x")
        .ok_or_else(|| Error::invalid("manifest must carry exactly one x tag"))?;
    if x.get(2).is_some_and(|marker| marker == "aggregate") {
        return parse_legacy_manifest(event);
    }
    let [_, hash] = x else {
        return Err(Error::invalid("invalid artifact x tag"));
    };
    if !lowercase_hex(hash, 64) {
        return Err(Error::invalid("invalid artifact x hash"));
    }
    if text.blank_description(&event.content) {
        return Err(Error::invalid(
            "manifest content must be a non-empty plain-text description",
        ));
    }
    let d_tag = single(tags, "d")?;
    if (event.kind == NAPPLET_KIND_NAMED) != d_tag.is_some() {
        return Err(Error::invalid(
            "exactly one d tag is required only on named manifests",
        ));
    }

    let roles: IndexSet<String> = tags_named(tags, "z")
        .filter_map(|tag| match tag {
            [_, slug] if valid_slug(slug) => Some(slug.clone()),
            _ => None,
        })
        .collect();
    let archetypes = contracts(tags, &roles);
    let intents = archetypes
        .iter()
        .map(|contract| IntentDeclaration {
            identity: contract.convention.clone(),
            parameters: contract.params.clone(),
        })
        .collect();
    let source = parse_source_metadata(tags);
    let media = parse_presentation_media(tags);
    Ok(NappletManifest {
        format: ManifestFormat::Current,
        kind: event.kind,
        pubkey: event.pubkey.clone(),
        d_tag: d_tag.unwrap_or_default(),
        catalog_id: get_napplet_catalog_id(event)?,
        artifact_hash: hash.clone(),
        aggregate_hash: hash.clone(),
        paths: vec![PathEntry {
            path: "/index.html".into(),
            sha256: hash.clone(),
        }],
        servers: values(tags, "server"),
        requires: declarations(tags, "R")?,
        optional: declarations(tags, "O")?,
        archetype_slugs: Some(roles.into_iter().collect()),
        intents: Some(intents),
        archetypes,
        title: single(tags, "title")?,
        description: Some(event.content.clone()),
        source: source.source,
        source_commit: source.source_commit,
        source_archive: source.source_archive,
        icon: parse_icon(tags),
        screenshots: Some(media.screenshots),
        preview: media.preview,
        parent: lineage(tags, "a", event.kind, text)?,
        root: lineage(tags, "A", event.kind, text)?,
    })
}
