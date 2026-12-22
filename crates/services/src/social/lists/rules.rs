use super::types::*;
use crate::parse_relay_url;

impl ListRef {
    /// Resolve a reference against host-supported lists, preserving ambiguous
    /// choices for an explicit retry. Validate the selected list's item policy
    /// before touching the signer or the relay.
    pub fn resolve<'a>(
        &self,
        supported: &'a [ListSupport],
        items: &[ListItem],
    ) -> Result<&'a ListSupport, Box<ListMutationResult>> {
        let matches = supported
            .iter()
            .filter(|item| match self {
                Self::Kind { kind, .. } => *kind == item.kind,
                Self::Type { name, .. } => *name == item.name,
            })
            .collect::<Vec<_>>();
        let target = match matches.as_slice() {
            [] => {
                return Err(Box::new(ListMutationResult {
                    supported: Some(supported.to_vec()),
                    ..ListMutationResult::failure("unsupported-list", "List not supported")
                }));
            }
            [only] => *only,
            _ => {
                return Err(Box::new(ListMutationResult {
                    supported: Some(matches.into_iter().cloned().collect()),
                    ..ListMutationResult::failure("ambiguous-list", "Retry with a list kind")
                }));
            }
        };
        let validate = || {
            self.check(items)?;
            if target.addressable && self.identifier().is_none_or(str::is_empty) {
                return Err("missing-identifier");
            }
            for item in items {
                if target
                    .supported_item_types
                    .as_ref()
                    .is_some_and(|types| !types.contains(&item.item_type))
                {
                    return Err("unsupported-item");
                }
                if item.visibility == Some(ListVisibility::Private)
                    && target.private_items != Some(true)
                {
                    return Err("private-items-unsupported");
                }
            }
            Ok(target)
        };
        validate().map_err(|code| Box::new(ListMutationResult::failure(code, code)))
    }

    /// The exact NIP-51 identifier supplied by the applet, if any.
    pub fn identifier(&self) -> Option<&str> {
        match self {
            Self::Kind { identifier, .. } | Self::Type { identifier, .. } => identifier.as_deref(),
        }
    }

    pub(super) fn check(&self, items: &[ListItem]) -> Result<(), &'static str> {
        let (addressable, relay_list) = match self {
            Self::Kind { kind, .. } => ((30000..40000).contains(kind), *kind == 10002),
            Self::Type { name, .. } => {
                if name.is_empty()
                    || name.split('-').any(|part| {
                        part.is_empty()
                            || !part
                                .bytes()
                                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                    })
                {
                    return Err("invalid-list-ref");
                }
                (
                    // Let a planner resolve ambiguities before requiring an identifier.
                    kehto_nip::SET_KINDS
                        .iter()
                        .filter(|(_, kind)| *kind == name)
                        .count()
                        == 1,
                    name == "relay-list-metadata",
                )
            }
        };
        if addressable && self.identifier().is_none_or(str::is_empty) {
            return Err("missing-identifier");
        }
        if items.iter().any(|item| item.value.is_empty()) {
            return Err("invalid-item");
        }
        if relay_list {
            validate_relays(items)?;
        }
        Ok(())
    }
}

fn validate_relays(items: &[ListItem]) -> Result<(), &'static str> {
    for item in items {
        if item.item_type != ListItemType::Relay {
            return Err("unsupported-item");
        }
        if parse_relay_url(&item.value).is_none() {
            return Err("invalid-item");
        }
        if item.visibility == Some(ListVisibility::Private) {
            return Err("private-items-unsupported");
        }
    }
    Ok(())
}

fn add_relay(tags: &mut Vec<Vec<String>>, item: &ListItem) -> bool {
    let mut tag = vec!["r".to_owned(), item.value.clone()];
    match item.marker {
        Some(ListMarker::Read) => tag.push("read".into()),
        Some(ListMarker::Write) => tag.push("write".into()),
        _ => {}
    }
    if tags.contains(&tag) {
        return false;
    }
    tags.push(tag);
    true
}

fn remove_relay(tags: &mut Vec<Vec<String>>, item: &ListItem) -> bool {
    let mut changed = false;
    tags.retain_mut(|tag| {
        if !matches!(tag.as_slice(), [name,url,..] if name=="r" && *url==item.value) {
            return true;
        }
        let (remove, keep) = match item.marker {
            Some(ListMarker::Read) => ("read", "write"),
            Some(ListMarker::Write) => ("write", "read"),
            _ => {
                changed = true;
                return false;
            }
        };
        match tag.get(2) {
            None => {
                tag.push(keep.into());
                changed = true;
                true
            }
            Some(marker) if marker == remove => {
                changed = true;
                false
            }
            _ => true,
        }
    });
    changed
}

/// Apply NAP-LISTS marker rules to a host-owned copy of a kind 10002's tags.
/// Validation happens before mutation. The result counts changed items, not tags.
/// Preserve the original content, sign and publish only after this succeeds.
///
/// ```
/// use kehto_services::{ListItem,mutate_nip65};
/// let item:ListItem=serde_json::from_str(r#"{"itemType":"relay","value":"wss://relay.example","marker":"read"}"#).unwrap();
/// let mut tags=vec![vec!["r".into(),"wss://relay.example".into()]];
/// assert_eq!(mutate_nip65(&mut tags,&[item],false),Ok(1));
/// assert_eq!(tags[0][2],"write");
/// ```
pub fn mutate_nip65(
    tags: &mut Vec<Vec<String>>,
    items: &[ListItem],
    add: bool,
) -> Result<usize, &'static str> {
    validate_relays(items)?;
    let mut changed = 0;
    for item in items {
        let applied = if add {
            add_relay(tags, item)
        } else {
            remove_relay(tags, item)
        };
        changed += usize::from(applied);
    }
    Ok(changed)
}
