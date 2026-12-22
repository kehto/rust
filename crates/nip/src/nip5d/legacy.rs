//! The only compatibility path for pre-0.15 multi-file applets.

use super::manifest::{convention_role, valid_slug, values};
use super::{
    Archetype, ManifestFormat, NAPPLET_KIND_NAMED, NappletManifest,
    NappletResolutionError as Error, ResolutionResult, get_napplet_catalog_id, tags_named,
};
use crate::{NostrEvent, aggregate_tag_value, lowercase_hex, path_entries_from_tags};
use std::collections::BTreeSet;
use std::sync::Once;

pub(super) fn index_path(path: &str) -> bool {
    matches!(path, "/" | "index.html" | "/index.html")
}

fn legacy_roles(tags: &[Vec<String>]) -> ResolutionResult<Vec<Archetype>> {
    tags_named(tags, "archetype")
        .map(|tag| {
            let [_, slug, convention] = tag else {
                return Err(Error::invalid(
                    "archetype requires exactly a slug and a convention",
                ));
            };
            if !valid_slug(slug) || convention_role(convention).is_none() {
                return Err(Error::invalid("invalid legacy archetype or convention"));
            }
            // Kept only for migration. NAP-INTENT dispatch requires current z/i tags.
            Ok(Archetype {
                slug: slug.clone(),
                convention: convention.clone(),
                params: Vec::new(),
            })
        })
        .collect()
}

pub(super) fn parse_legacy_manifest(event: &NostrEvent) -> ResolutionResult<NappletManifest> {
    let tags = &event.tags;
    let paths = path_entries_from_tags(tags);
    if paths.is_empty() {
        return Err(Error::invalid("manifest has no path tags"));
    }
    let mut seen = BTreeSet::new();
    for file in &paths {
        // NIP-5A leaves collisions unspecified. A duplicate or aliased index
        // could make the bytes selected for execution differ from the map.
        let key = if index_path(&file.path) {
            "/index.html"
        } else {
            &file.path
        };
        if !seen.insert(key) {
            return Err(Error::invalid("duplicate path in aggregate"));
        }
        if file.path.contains(['\n', '\r']) || !lowercase_hex(&file.sha256, 64) {
            return Err(Error::invalid("invalid path or blob hash in aggregate"));
        }
    }
    let aggregate =
        aggregate_tag_value(tags).ok_or_else(|| Error::invalid("missing aggregate x hash"))?;
    let first = |name| values(tags, name).into_iter().next();
    let d_tag = first("d");
    if event.kind != NAPPLET_KIND_NAMED && d_tag.is_some() {
        return Err(Error::invalid("only named manifests may carry a d tag"));
    }
    Ok(NappletManifest {
        format: ManifestFormat::Legacy,
        kind: event.kind,
        pubkey: event.pubkey.clone(),
        d_tag: d_tag.unwrap_or_default(),
        catalog_id: get_napplet_catalog_id(event)?,
        paths,
        artifact_hash: aggregate.into(),
        aggregate_hash: aggregate.into(),
        servers: values(tags, "server"),
        requires: values(tags, "requires"),
        optional: Vec::new(),
        archetype_slugs: None,
        intents: None,
        archetypes: legacy_roles(tags)?,
        title: first("title"),
        description: first("description"),
        source: first("source"),
        source_commit: None,
        source_archive: None,
        icon: None,
        screenshots: None,
        preview: None,
        parent: None,
        root: None,
    })
}

pub(super) fn warn_legacy_manifest() {
    static WARNING: Once = Once::new();
    WARNING.call_once(|| {
        eprintln!("[KEHTO_COMPAT_LEGACY_MANIFEST] Legacy aggregate manifest resolved. Republish with @napplet/vite-plugin >=0.15 using the current single-artifact schema. This warning appears once per process.");
    });
}
