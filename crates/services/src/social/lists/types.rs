use crate::LegacyWarning;
use kehto_nip::NostrEvent;
use serde::{Deserialize, Serialize};

/// A list selector. The wire must specify one kind or one derived type.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum ListRef {
    /// Select a NIP-51 or NIP-65 kind.
    Kind {
        /// Nostr event kind.
        kind: u16,
        /// Exact `d` tag of an addressable set.
        #[serde(skip_serializing_if = "Option::is_none")]
        identifier: Option<String>,
    },
    /// Select a list by its NIP-51 table name in kebab-case.
    Type {
        /// Derived list name, or `relay-list-metadata` for NIP-65.
        #[serde(rename = "type")]
        name: String,
        /// Exact `d` tag of an addressable set.
        #[serde(skip_serializing_if = "Option::is_none")]
        identifier: Option<String>,
    },
}

/// Logical item types. The host chooses each list's NIP tag representation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ListItemType {
    /// Public key.
    Pubkey,
    /// Event ID.
    Event,
    /// Event coordinate.
    Address,
    /// Topic or hashtag.
    Hashtag,
    /// Muted word.
    Word,
    /// WebSocket relay URL.
    Relay,
    /// Emoji shortcode and image.
    Emoji,
    /// Server address.
    Server,
    /// External link.
    Url,
    /// Group identifier.
    Group,
}

/// NIP-65 relay selection.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ListMarker {
    /// Read only.
    Read,
    /// Write only.
    Write,
    /// Both directions. Serialized to a two-element NIP-65 tag.
    ReadWrite,
}

/// Private list items must be protected by the host using NIP-44.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ListVisibility {
    /// Public event tags.
    Public,
    /// Encrypted event content.
    Private,
}

/// Logical item supplied to add or remove. The applet cannot supply raw tags.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListItem {
    /// Type-specific meaning of value.
    pub item_type: ListItemType,
    /// Item content.
    pub value: String,
    /// Advisory relay location.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relay: Option<String>,
    /// NIP-65 marker.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marker: Option<ListMarker>,
    /// Additional label or tag field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Omission means public for addition, both for removal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visibility: Option<ListVisibility>,
}

/// Policy for a missing list. Metadata applies only at creation.
#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
pub struct ListOptions {
    /// Allow creation if no current list exists.
    #[serde(default)]
    pub create: bool,
    /// New title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// New description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// New image URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

/// Runtime list support for one concrete event kind.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListSupport {
    /// Nostr event kind.
    pub kind: u16,
    /// Derived NIP-51 name or `relay-list-metadata`.
    #[serde(rename = "type")]
    pub name: String,
    /// Whether a nonempty identifier is required.
    pub addressable: bool,
    /// Item types accepted for this kind.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supported_item_types: Option<Vec<ListItemType>>,
    /// The host can decrypt, preserve and encrypt private items for this list.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub private_items: Option<bool>,
}

/// NAP-LISTS mutation result. Errors and reasons are delivered to the applet.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListMutationResult {
    /// The host successfully applied the requested change.
    pub ok: bool,
    /// Published event ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String>,
    /// Optional signed replacement event.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<NostrEvent>,
    /// Number of additions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added: Option<usize>,
    /// Number of removals.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub removed: Option<usize>,
    /// Number of unchanged items.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<usize>,
    /// Public failure code.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Public explanation, without internal details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Supported list choices for unsupported or ambiguous requests.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supported: Option<Vec<ListSupport>>,
}

impl ListMutationResult {
    /// Construct a failure without disclosing any signed list data.
    pub fn failure(code: &str, reason: &str) -> Self {
        Self {
            error: Some(code.into()),
            reason: Some(reason.into()),
            ..Default::default()
        }
    }
}

/// Exact destinations and list identity disclosed without querying or signing.
pub struct ListsMutationPlan {
    /// Relay origins this operation uses.
    pub relays: Vec<String>,
    /// Stable host list key, including any addressable identifier.
    pub resource: String,
}

/// A validation failure or no-op may finish during planning.
pub type ListsPlanResult = Result<ListsMutationPlan, Box<ListMutationResult>>;
/// Context for a list hook.
pub type ListsServiceContext<'a> = super::super::SocialServiceContext<'a>;
/// Pure validation and planning. Return a boxed terminal result to skip mutation.
pub type ListPlanner =
    dyn Fn(&ListRef, &[ListItem], Option<&ListOptions>) -> ListsPlanResult + Send;
/// Host-owned list policies.
pub type SupportedLists =
    dyn FnMut(&ListsServiceContext<'_>) -> Result<Vec<ListSupport>, &'static str> + Send;
/// Atomic read, modify, sign and publish operation.
pub type ListMutation = dyn FnMut(
        &ListRef,
        &[ListItem],
        Option<&ListOptions>,
        &ListsServiceContext<'_>,
    ) -> ListMutationResult
    + Send;

/// Host hooks for NAP-LISTS. Refuse changes if the current list or its private
/// content cannot be safely preserved. Signer keys stay in the host.
#[derive(Default)]
pub struct ListsServiceOptions {
    /// Validate inputs and select actual destinations before approval.
    pub plan_mutation: Option<Box<ListPlanner>>,
    /// Report supported kinds and item types.
    pub supported: Option<Box<SupportedLists>>,
    /// Append unique items after existing items, preserving metadata.
    pub add: Option<Box<ListMutation>>,
    /// Remove matching public and private items, respecting visibility.
    pub remove: Option<Box<ListMutation>>,
    /// Reports host-only authorization once per service instance.
    pub warning: LegacyWarning,
}
