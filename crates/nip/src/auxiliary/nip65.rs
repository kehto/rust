//! NIP-65 relay lists and per-author outbox resolution.
//!
//! ```
//! use kehto_nip::{NostrEvent, create_nip65_registry};
//!
//! let event = NostrEvent {
//!     kind: 10002,
//!     pubkey: "alice".into(),
//!     tags: vec![vec!["r".into(), "wss://alice.example".into(), "write".into()]],
//!     ..Default::default()
//! };
//! let mut registry = create_nip65_registry();
//! registry.ingest(&event);
//! assert_eq!(registry.resolve_outbox_relays(&["alice"]), ["wss://alice.example"]);
//! assert!(registry.resolve_read_relays(&["alice"]).is_empty());
//! ```

use crate::NostrEvent;
use indexmap::IndexSet;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// One advertised relay with the author's read and write preferences.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RelayEntry {
    /// Verbatim relay URL. The host chooses how to validate and normalize it.
    pub url: String,
    /// The author reads from this relay.
    pub read: bool,
    /// The author publishes to this relay.
    pub write: bool,
}

/// Parse `r` tags in event order, preserving duplicate URLs.
///
/// The caller checks the kind and signature. Missing or unknown markers enable
/// both directions, as in `@kehto/nip/65`.
pub fn parse_nip65_relay_list(event: &NostrEvent) -> Vec<RelayEntry> {
    event
        .tags
        .iter()
        .filter_map(|tag| {
            let [name, url, rest @ ..] = tag.as_slice() else {
                return None;
            };
            if name != "r" || url.is_empty() {
                return None;
            }
            let marker = rest.first().map(String::as_str);
            Some(RelayEntry {
                url: url.clone(),
                read: marker != Some("write"),
                write: marker != Some("read"),
            })
        })
        .collect()
}

fn select<'a>(
    entries: impl Iterator<Item = &'a RelayEntry>,
    wanted: fn(&RelayEntry) -> bool,
) -> Vec<String> {
    entries
        .filter(|entry| wanted(entry))
        .map(|entry| &entry.url)
        .collect::<IndexSet<_>>()
        .into_iter()
        .cloned()
        .collect()
}

/// Select distinct outbox URLs in order of their first write-enabled entry.
pub fn select_write_relays(entries: &[RelayEntry]) -> Vec<String> {
    select(entries.iter(), |entry| entry.write)
}

/// Select distinct inbox URLs in order of their first read-enabled entry.
pub fn select_read_relays(entries: &[RelayEntry]) -> Vec<String> {
    select(entries.iter(), |entry| entry.read)
}

/// A private snapshot of relay lists keyed by author. Cloning copies the contents.
#[derive(Clone, Debug, Default)]
pub struct Nip65Registry {
    lists: HashMap<String, Vec<RelayEntry>>,
}

/// Create an empty, independent relay registry.
pub fn create_nip65_registry() -> Nip65Registry {
    Nip65Registry::default()
}

impl Nip65Registry {
    /// Replace the author's list unconditionally and return the parsed entries.
    /// The caller chooses the latest valid kind-10002 event.
    pub fn ingest(&mut self, event: &NostrEvent) -> Vec<RelayEntry> {
        let entries = parse_nip65_relay_list(event);
        self.set_relay_list(&event.pubkey, &entries);
        entries
    }

    /// Store a copy of an already parsed relay list.
    pub fn set_relay_list(&mut self, pubkey: impl Into<String>, entries: &[RelayEntry]) {
        self.lists.insert(pubkey.into(), entries.to_vec());
    }

    /// Return a snapshot for a known author, including a known empty list.
    pub fn get_relay_list(&self, pubkey: &str) -> Option<Vec<RelayEntry>> {
        self.lists.get(pubkey).cloned()
    }

    /// Check whether an author has a list in this registry.
    pub fn has(&self, pubkey: &str) -> bool {
        self.lists.contains_key(pubkey)
    }

    /// Combine distinct write URLs in author order, skipping unknown authors.
    pub fn resolve_outbox_relays(&self, pubkeys: &[impl AsRef<str>]) -> Vec<String> {
        self.resolve(pubkeys, |entry| entry.write)
    }

    /// Combine distinct read URLs in author order, skipping unknown authors.
    pub fn resolve_read_relays(&self, pubkeys: &[impl AsRef<str>]) -> Vec<String> {
        self.resolve(pubkeys, |entry| entry.read)
    }

    fn resolve(&self, pubkeys: &[impl AsRef<str>], wanted: fn(&RelayEntry) -> bool) -> Vec<String> {
        let entries = pubkeys
            .iter()
            .filter_map(|key| self.lists.get(key.as_ref()))
            .flatten();
        select(entries, wanted)
    }

    /// Forget one author and return whether the list existed.
    pub fn delete(&mut self, pubkey: &str) -> bool {
        self.lists.remove(pubkey).is_some()
    }

    /// Forget all authors.
    pub fn clear(&mut self) {
        self.lists.clear();
    }
}
