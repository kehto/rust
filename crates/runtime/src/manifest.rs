//! Metadata about previously verified artifacts. Cache entries cannot authorize a launch.

use crate::ManifestPersistence;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;

/// Previously verified manifest metadata, using the web snapshot format.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestCacheEntry {
    /// Manifest publisher.
    pub pubkey: String,
    /// Applet identifier from the host.
    pub d_tag: String,
    /// Verified artifact hash.
    pub aggregate_hash: String,
    /// Host verification time in milliseconds.
    pub verified_at: u64,
    /// Declared domain names. They do not constitute permission grants.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
}

/// Process-local record of a completed verification.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerificationCacheEntry {
    /// Computed artifact hash.
    pub aggregate_hash: String,
    /// Whether the computed digest matched the signed manifest.
    pub valid: bool,
    /// Timestamp of the check in milliseconds.
    pub verified_at: u64,
}

/// Durable manifest metadata plus a separate memory-only verification index.
#[derive(Default)]
pub struct ManifestCache {
    entries: IndexMap<String, ManifestCacheEntry>,
    verifications: BTreeMap<String, VerificationCacheEntry>,
    persistence: Option<Box<dyn ManifestPersistence>>,
}

/// Create a cache with an optional snapshot store. Load it explicitly with [`ManifestCache::load`].
pub fn create_manifest_cache(persistence: Option<Box<dyn ManifestPersistence>>) -> ManifestCache {
    ManifestCache::new(persistence)
}

impl ManifestCache {
    /// Create an empty cache backed by the given host record.
    pub fn new(persistence: Option<Box<dyn ManifestPersistence>>) -> Self {
        Self {
            persistence,
            ..Self::default()
        }
    }

    /// Look up verified metadata by publisher and identifier.
    pub fn get(&self, pubkey: &str, d_tag: &str) -> Option<&ManifestCacheEntry> {
        self.entries.get(&format!("{pubkey}:{d_tag}"))
    }

    /// Store the latest metadata. Live state survives a failed write.
    pub fn set(&mut self, entry: ManifestCacheEntry) -> io::Result<()> {
        self.entries
            .insert(format!("{}:{}", entry.pubkey, entry.d_tag), entry);
        self.persist()
    }

    /// Test whether a particular build is in the cache.
    pub fn has(&self, pubkey: &str, d_tag: &str, hash: &str) -> bool {
        self.get(pubkey, d_tag)
            .is_some_and(|entry| entry.aggregate_hash == hash)
    }

    /// Read declared requirements, falling back to an empty list.
    pub fn get_requires(&self, pubkey: &str, d_tag: &str) -> &[String] {
        self.get(pubkey, d_tag).map_or(&[], |entry| &entry.requires)
    }

    /// Remove one entry and persist the updated table.
    pub fn remove(&mut self, pubkey: &str, d_tag: &str) -> io::Result<()> {
        self.entries.shift_remove(&format!("{pubkey}:{d_tag}"));
        self.persist()
    }

    /// Read the web array-of-pairs snapshot and reject inconsistent keys.
    pub fn load(&mut self) -> io::Result<()> {
        let Some(store) = &mut self.persistence else {
            return Ok(());
        };
        let Some(raw) = store.load()?.filter(|data| !data.is_empty()) else {
            return Ok(());
        };
        self.entries.clear();
        let data: Vec<(String, ManifestCacheEntry)> = serde_json::from_str(&raw)?;
        if data
            .iter()
            .any(|(key, entry)| *key != format!("{}:{}", entry.pubkey, entry.d_tag))
        {
            return Err(io::Error::other("manifest key mismatch"));
        }
        self.entries.extend(data);
        Ok(())
    }

    /// Persist only the catalog, never the transient verification index.
    pub fn persist(&mut self) -> io::Result<()> {
        if let Some(store) = &mut self.persistence {
            store.persist(&serde_json::to_string(
                &self.entries.iter().collect::<Vec<_>>(),
            )?)?;
        }
        Ok(())
    }

    /// Clear both indices and remove the saved record.
    pub fn clear(&mut self) -> io::Result<()> {
        self.entries.clear();
        self.clear_verifications();
        if let Some(store) = &mut self.persistence {
            store.persist("")?;
        }
        Ok(())
    }

    /// Read a verification memo by immutable event ID.
    pub fn get_verification(&self, event_id: &str) -> Option<&VerificationCacheEntry> {
        self.verifications.get(event_id)
    }

    /// Record a verification result in memory.
    pub fn set_verification(
        &mut self,
        event_id: impl Into<String>,
        result: VerificationCacheEntry,
    ) {
        self.verifications.insert(event_id.into(), result);
    }

    /// Return whether an event has a verification memo, including failed checks.
    pub fn has_verification(&self, event_id: &str) -> bool {
        self.verifications.contains_key(event_id)
    }

    /// Forget all transient verification results.
    pub fn clear_verifications(&mut self) {
        self.verifications.clear();
    }
}
