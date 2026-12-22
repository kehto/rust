use super::{
    CvmDiscoverQuery, CvmNostrFilter, CvmRelayPool, CvmResult, CvmServer, CvmServerRef,
    CvmTransportExecution, UnsupportedKind,
};
use ::nostr::prelude::Event;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const KINDS: [u64; 5] = [11316, 11317, 11318, 11319, 11320];

pub(super) async fn discover(
    pool: &impl CvmRelayPool,
    query: &CvmDiscoverQuery,
    execution: &CvmTransportExecution,
) -> CvmResult<Vec<CvmServer>> {
    let kinds = query.kinds.as_deref().unwrap_or(&KINDS);
    if kinds.iter().any(|kind| !KINDS.contains(kind)) {
        return Err(UnsupportedKind);
    }
    if query.relays.is_empty() {
        return Ok(vec![]);
    }
    let filter = CvmNostrFilter {
        kinds: kinds.iter().map(|k| *k as u16).collect(),
        recipient: None,
        limit: Some(query.limit.map_or(100, |n| n * 4)),
    };
    let mut by_server = BTreeMap::<String, BTreeMap<u16, Event>>::new();
    for event in pool.query(&query.relays, &filter, execution).await? {
        let kind = event.kind.as_u16();
        if !filter.kinds.contains(&kind) || event.verify().is_err() {
            continue;
        }
        let events = by_server.entry(event.pubkey.to_hex()).or_default();
        // Nostr events sort newest first with lower event ID breaking ties.
        if events.get(&kind).is_none_or(|old| event < *old) {
            events.insert(kind, event);
        }
    }
    let search = query.search.as_ref().map(|s| s.to_lowercase());
    Ok(by_server
        .into_iter()
        .map(|(key, announcements)| server(key, announcements))
        .filter(|s| {
            search.as_ref().is_none_or(|q| {
                format!(
                    "{} {}",
                    s.name.as_deref().unwrap_or(""),
                    s.description.as_deref().unwrap_or("")
                )
                .to_lowercase()
                .contains(q)
            })
        })
        .collect())
}

fn server(pubkey: String, events: BTreeMap<u16, Event>) -> CvmServer {
    let label = |name: &str| {
        events
            .get(&11316)?
            .tags
            .iter()
            .find(|tag| tag.kind() == name)?
            .content()
            .map(str::to_owned)
    };
    let mut capabilities = BTreeSet::<String>::new();
    let mut positive = false;
    let mut priced = BTreeSet::new();
    let mut known = BTreeSet::new();
    for (kind, event) in &events {
        let body = serde_json::from_str::<Value>(&event.content).unwrap_or_default();
        if let Some(fields) = body["capabilities"].as_object() {
            capabilities.extend(fields.keys().cloned());
        }
        let category = match *kind {
            11317 => Some(("tools", "tool", "name")),
            11318 => Some(("resources", "resource", "uri")),
            11319 => Some(("resources", "resource", "uriTemplate")),
            11320 => Some(("prompts", "prompt", "name")),
            _ => None,
        };
        if let Some((capability, prefix, field)) = category {
            capabilities.insert(capability.into());
            let items = if *kind == 11319 {
                "resourceTemplates"
            } else {
                capability
            };
            for item in body[items].as_array().into_iter().flatten() {
                if let Some(name) = item[field].as_str() {
                    known.insert(format!("{prefix}:{name}"));
                }
            }
        }
        for tag in event.tags.iter().filter(|t| t.kind() == "cap") {
            let [_, name, price, currency, ..] = tag.as_slice() else {
                continue;
            };
            if currency.is_empty() {
                continue;
            }
            let (low, high) = price.split_once('-').unwrap_or((price, price));
            if let (Ok(low), Ok(high)) = (low.parse::<u64>(), high.parse::<u64>())
                && low <= high
            {
                positive |= high > 0;
                priced.insert(name.clone());
            }
        }
    }
    // A PMI or missing price never establishes a free service. An announcement's
    // publishing relay also says nothing about operational routing.
    let payment_required = if positive {
        Some(true)
    } else if !known.is_empty() && known.is_subset(&priced) {
        Some(false)
    } else {
        None
    };
    CvmServer {
        server: CvmServerRef {
            pubkey,
            relays: vec![],
        },
        name: label("name"),
        description: label("about"),
        capabilities: (!capabilities.is_empty()).then(|| capabilities.into_iter().collect()),
        payment_required,
    }
}
