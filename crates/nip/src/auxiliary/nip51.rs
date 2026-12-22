//! Parse NIP-51 lists and sets and read their private items through a host signer.
//!
//! ```
//! use kehto_nip::{NostrEvent, get_tag_values, parse_list};
//!
//! let event = NostrEvent {
//!     kind: 30000,
//!     pubkey: "author1".into(),
//!     tags: vec![
//!         vec!["d".into(), "close-friends".into()],
//!         vec!["p".into(), "friend1".into()],
//!     ],
//!     ..Default::default()
//! };
//! let list = parse_list(&event);
//! assert_eq!(list.address.as_deref(), Some("30000:author1:close-friends"));
//! assert_eq!(get_tag_values(&list.public_items, "p"), ["friend1"]);
//! ```

use crate::NostrEvent;
use serde::{Deserialize, Serialize};

/// Replaceable list kinds and their names in `@kehto/nip/51`.
pub const LIST_KINDS: &[(u16, &str)] = &[
    (10000, "mute"),
    (10001, "pinned-notes"),
    (10003, "bookmarks"),
    (10004, "communities"),
    (10005, "public-chats"),
    (10006, "blocked-relays"),
    (10007, "search-relays"),
    (10009, "simple-groups"),
    (10012, "relay-feeds"),
    (10015, "interests"),
    (10020, "media-follows"),
    (10030, "emojis"),
    (10050, "dm-relays"),
    (10101, "good-wiki-authors"),
    (10102, "good-wiki-relays"),
];

/// Addressable set kinds, distinguished by author and `d` tag.
pub const SET_KINDS: &[(u16, &str)] = &[
    (30000, "follow-sets"),
    (30002, "relay-sets"),
    (30003, "bookmark-sets"),
    (30004, "curation-sets"),
    (30005, "video-curation-sets"),
    (30007, "kind-mute-sets"),
    (30015, "interest-sets"),
    (30019, "release-sets"),
    (30020, "release-artifact-sets"),
    (30030, "emoji-sets"),
    (30063, "release-artifact-sets"),
    (30267, "app-curation-sets"),
];

/// Tags whose complete contents belong in a list's public items.
pub const ITEM_TAGS: &[&str] = &[
    "e", "p", "a", "t", "r", "word", "emoji", "relay", "g", "i", "k",
];

/// Returns whether a kind is in the standard list table.
pub fn is_list_kind(kind: u16) -> bool {
    LIST_KINDS.iter().any(|&(k, _)| k == kind)
}

/// Returns whether a kind is in the addressable set table.
pub fn is_set_kind(kind: u16) -> bool {
    SET_KINDS.iter().any(|&(k, _)| k == kind)
}

/// Find the web package's name for a known list or set kind.
pub fn list_kind_name(kind: u16) -> Option<&'static str> {
    LIST_KINDS
        .iter()
        .chain(SET_KINDS)
        .find(|&&(k, _)| k == kind)
        .map(|&(_, name)| name)
}

/// Classification based on the known kind tables.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ListFamily {
    /// One replaceable list per author and kind.
    List,
    /// An addressable set with its own identifier.
    Set,
    /// An unrecognized kind whose item tags can still be read.
    Unknown,
}

/// Structured list data. Decrypted private items must stay in the trusted host.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Nip51List {
    /// Event kind.
    pub kind: u16,
    /// List, set or unknown kind.
    pub family: ListFamily,
    /// Friendly name when the kind is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub r#type: Option<String>,
    /// Author of the list.
    pub pubkey: String,
    /// Last `d` tag value, empty when absent.
    pub identifier: String,
    /// Set coordinate in `kind:pubkey:identifier` form.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// Display title from the event's tags.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Image reference from the event's tags.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Description from the event's tags.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Item tags in their original order with all fields intact.
    pub public_items: Vec<Vec<String>>,
    /// Raw content for an injected NIP-44 decryptor.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encrypted_content: Option<String>,
    /// Absent until a private read succeeds. An empty array indicates no private items.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub private_items: Option<Vec<Vec<String>>>,
}

/// Extract metadata and public items from an event. The caller verifies the event.
pub fn parse_list(event: &NostrEvent) -> Nip51List {
    let family = if is_list_kind(event.kind) {
        ListFamily::List
    } else if is_set_kind(event.kind) {
        ListFamily::Set
    } else {
        ListFamily::Unknown
    };
    let mut list = Nip51List {
        kind: event.kind,
        family,
        r#type: list_kind_name(event.kind).map(str::to_owned),
        pubkey: event.pubkey.clone(),
        identifier: String::new(),
        address: None,
        title: None,
        image: None,
        description: None,
        public_items: Vec::new(),
        encrypted_content: (!event.content.is_empty()).then(|| event.content.clone()),
        private_items: None,
    };
    for tag in &event.tags {
        match tag.first().map(String::as_str) {
            Some("d") => list.identifier = tag.get(1).cloned().unwrap_or_default(),
            Some("title") => list.title = tag.get(1).cloned(),
            Some("image") => list.image = tag.get(1).cloned(),
            Some("description") => list.description = tag.get(1).cloned(),
            Some(name) if ITEM_TAGS.contains(&name) => list.public_items.push(tag.clone()),
            _ => {}
        }
    }
    if family == ListFamily::Set {
        list.address = Some(format!(
            "{}:{}:{}",
            event.kind, event.pubkey, list.identifier
        ));
    }
    list
}

/// Collect each matching tag's second field, skipping tags without a value.
pub fn get_tag_values(items: &[Vec<String>], tag_name: &str) -> Vec<String> {
    items
        .iter()
        .filter(|tag| tag.first().is_some_and(|name| name == tag_name))
        .filter_map(|tag| tag.get(1).cloned())
        .collect()
}

/// A host callback taking ciphertext and author public key, in that order.
pub type Nip44Decryptor<'a, E> = dyn Fn(&str, &str) -> Result<String, E> + 'a;

/// Error from the host signer or from interpreting its plaintext as a tag list.
#[derive(Debug, thiserror::Error)]
pub enum PrivateItemsError<E> {
    /// The host declined or failed to decrypt the content.
    #[error("NIP-51: private item decryption failed")]
    Decrypt(E),
    /// Private items must be a JSON array of arrays of strings.
    #[error("NIP-51: decrypted private items are not a string[][] tag array")]
    InvalidTags(#[source] serde_json::Error),
}

fn with_private_items<E>(
    list: &Nip51List,
    plaintext: Option<Result<String, E>>,
) -> Result<Nip51List, PrivateItemsError<E>> {
    let items = match plaintext.transpose().map_err(PrivateItemsError::Decrypt)? {
        Some(text) => serde_json::from_str(&text).map_err(PrivateItemsError::InvalidTags)?,
        None => Vec::new(),
    };
    Ok(Nip51List {
        private_items: Some(items),
        ..list.clone()
    })
}

/// Read private tags with a synchronous signer. An empty list skips the signer.
///
/// ```
/// use kehto_nip::{NostrEvent, decrypt_private_items, parse_list};
///
/// let list = parse_list(&NostrEvent { kind: 10000, ..Default::default() });
/// let signer = |_: &str, _: &str| Err("signer unavailable");
/// let copy = decrypt_private_items(&list, signer).unwrap();
/// assert_eq!(copy.private_items, Some(vec![]));
/// assert!(list.private_items.is_none());
/// ```
pub fn decrypt_private_items<E>(
    list: &Nip51List,
    decrypt: impl FnOnce(&str, &str) -> Result<String, E>,
) -> Result<Nip51List, PrivateItemsError<E>> {
    let cipher = list.encrypted_content.as_deref().filter(|s| !s.is_empty());
    with_private_items(list, cipher.map(|text| decrypt(text, &list.pubkey)))
}

/// Read private tags with an asynchronous signer, using the caller's executor.
pub async fn decrypt_private_items_async<E>(
    list: &Nip51List,
    decrypt: impl AsyncFnOnce(&str, &str) -> Result<String, E>,
) -> Result<Nip51List, PrivateItemsError<E>> {
    let plaintext = match list.encrypted_content.as_deref() {
        Some(text) if !text.is_empty() => Some(decrypt(text, &list.pubkey).await),
        _ => None,
    };
    with_private_items(list, plaintext)
}
