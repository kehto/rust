//! Bound an outbox plan by distinct origins within one Firewall approval.

use std::{cmp::Reverse, collections::HashMap};

use indexmap::{IndexMap, IndexSet};
use kehto_firewall::MAX_PERMISSION_REQUIREMENTS;

use super::relay_origin;

/// Leave one permission requirement for access to the outbox interface.
pub const OUTBOX_RELAY_ORIGIN_BUDGET: usize = MAX_PERMISSION_REQUIREMENTS - 1;

/// Destinations selected for one approval.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BudgetedRelays {
    /// Relay URLs in planner order, including all paths on each selected origin.
    pub relays: Vec<String>,
    /// Some authors have no usable destination, or a router's plan was trimmed.
    pub partial: bool,
}

#[derive(Default)]
struct Group<'a> {
    urls: Vec<&'a str>,
    authors: IndexSet<&'a str>,
}

/// Spend an origin budget on author coverage before redundant relays or hints.
///
/// Each candidate URL maps to the authors that use it. A hint has no authors.
/// A tie goes to the origin with more authors, then the lexically first origin.
/// Plans that fit preserve first-seen origin order.
///
/// ```
/// use indexmap::{indexmap, indexset};
/// use kehto_services::select_read_relays;
/// let candidates = indexmap! {
///     "wss://hint.example".into() => indexset!{},
///     "wss://notes.example".into() => indexset!{"alice".into()},
/// };
/// let plan = select_read_relays(&candidates, 1);
/// assert_eq!(plan.relays, ["wss://notes.example"]);
/// assert!(!plan.partial);
/// ```
pub fn select_read_relays(
    candidates: &IndexMap<String, IndexSet<String>>,
    budget: usize,
) -> BudgetedRelays {
    let mut groups = IndexMap::<String, Group>::new();
    for (url, authors) in candidates {
        if let Some(origin) = relay_origin(url) {
            let group = groups.entry(origin).or_default();
            group.urls.push(url);
            group.authors.extend(authors.iter().map(String::as_str));
        }
    }

    let chosen = if groups.len() <= budget {
        (0..groups.len()).collect()
    } else {
        cover_authors(&groups, budget)
    };
    let mut reached = IndexSet::new();
    let mut relays = Vec::new();
    for index in chosen {
        reached.extend(groups[index].authors.iter().copied());
        relays.extend(groups[index].urls.iter().map(|&s| s.to_owned()));
    }
    let partial = candidates
        .values()
        .flatten()
        .any(|a| !reached.contains(a.as_str()));
    BudgetedRelays { relays, partial }
}

// Count each author once, updating only the remaining origins that serve it.
fn cover_authors(groups: &IndexMap<String, Group<'_>>, budget: usize) -> Vec<usize> {
    let mut by_author: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut gains = IndexMap::new();
    for (i, group) in groups.values().enumerate() {
        gains.insert(i, group.authors.len());
        for author in &group.authors {
            by_author.entry(author).or_default().push(i);
        }
    }
    let mut chosen = Vec::with_capacity(budget);
    for _ in 0..budget {
        let (&best, _) = gains
            .iter()
            .max_by_key(|&(&i, &gain)| {
                let (origin, group) = groups.get_index(i).unwrap();
                (gain, group.authors.len(), Reverse(origin))
            })
            .unwrap();
        chosen.push(best);
        gains.swap_remove(&best);
        for author in &groups[best].authors {
            for holder in by_author.remove(author).into_iter().flatten() {
                if let Some(gain) = gains.get_mut(&holder) {
                    *gain -= 1;
                }
            }
        }
    }
    chosen
}

/// Deduplicate relay origins while preserving the first occurrence of each.
///
/// An invalid URL returns `invalid relay destination` before any approval.
pub fn relay_origins(relays: &[String]) -> Result<IndexSet<String>, &'static str> {
    relays
        .iter()
        .map(|url| relay_origin(url).ok_or("invalid relay destination"))
        .collect()
}

/// Capture a host router's plan for approval without omitting a required target.
///
/// Required URLs must occur in the plan. Required origins that exceed the cap
/// return `too many relays`. An unusable optional destination marks the plan
/// partial unless it leaves the caller with no usable destination at all.
///
/// ```
/// use kehto_services::bound_plan_relays;
/// let urls = ["wss://extra.example".into(), "wss://inbox.example".into()];
/// let plan = bound_plan_relays(&urls, &urls[1..], 1).unwrap();
/// assert_eq!(plan.relays, ["wss://inbox.example"]);
/// assert!(plan.partial);
/// ```
pub fn bound_plan_relays(
    relays: &[String],
    required: &[String],
    budget: usize,
) -> Result<BudgetedRelays, &'static str> {
    let targets: IndexSet<_> = relays.iter().collect();
    if required.iter().any(|url| !targets.contains(url)) {
        return Err("invalid required relay destination");
    }
    let mut kept = relay_origins(required)?;
    if kept.len() > budget {
        return Err("too many relays");
    }
    let mut out = Vec::new();
    for url in targets {
        if let Some(origin) = relay_origin(url)
            && (kept.len() < budget || kept.contains(&origin))
        {
            kept.insert(origin);
            out.push(url.clone());
        }
    }
    if !relays.is_empty() && out.is_empty() {
        return Err("invalid relay destination");
    }
    Ok(BudgetedRelays {
        partial: out.len() < relays.len(),
        relays: out,
    })
}
