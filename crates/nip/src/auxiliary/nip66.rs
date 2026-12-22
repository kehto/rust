//! Collect NIP-66 relay monitor reports through a host-supplied pool.
//!
//! ```
//! use kehto_nip::{
//!     Nip66AggregatorOptions, Nip66EventHandler, Nip66Filter, Nip66RelayPool,
//!     NostrEvent, create_nip66_aggregator,
//! };
//!
//! struct CachedReport(NostrEvent);
//! impl Nip66RelayPool for CachedReport {
//!     type Unsubscribe = fn();
//!     fn subscribe(&mut self, _: &[String], _: Nip66Filter, on_event: Nip66EventHandler) -> fn() {
//!         on_event(&self.0);
//!         || {}
//!     }
//! }
//! let report = NostrEvent {
//!     kind: 30166,
//!     tags: vec![vec!["d".into(), "wss://relay.one.com".into()], vec!["N".into(), "77".into()]],
//!     ..Default::default()
//! };
//! let pool = CachedReport(report);
//! let mut monitor = create_nip66_aggregator(Nip66AggregatorOptions::new(
//!     pool, vec!["wss://monitor.example.com".into()],
//! ));
//! monitor.start();
//! assert!(monitor.relay_supports_nip("wss://relay.one.com", 77));
//! monitor.stop();
//! ```

use crate::NostrEvent;
use indexmap::{IndexMap, IndexSet, indexmap};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

/// Filter supplied to the injected pool. Empty network lists omit `#n`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Nip66Filter {
    /// The relay monitor announcement kind, `[30166]`.
    pub kinds: [u16; 1],
    /// Optional network tags such as `clearnet` and `tor`.
    #[serde(rename = "#n", default, skip_serializing_if = "Vec::is_empty")]
    pub networks: Vec<String>,
}

/// Callback a relay pool can keep and invoke on any thread.
pub type Nip66EventHandler = Arc<dyn Fn(&NostrEvent) + Send + Sync>;

/// Transport supplied by the host. The pool verifies events and applies the filter.
pub trait Nip66RelayPool {
    /// Close one subscription. This can be a local or a thread-safe callback.
    type Unsubscribe: FnOnce();

    /// Subscribe to matching monitor events. Cached reports may arrive immediately.
    fn subscribe(
        &mut self,
        relays: &[String],
        filter: Nip66Filter,
        on_event: Nip66EventHandler,
    ) -> Self::Unsubscribe;
}

/// One tag and its accepted values. Tag names are case-sensitive.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RelayAttributeMatcher {
    /// Name of the tag to check.
    pub tag: String,
    /// Accepted values, compared case-insensitively. An empty list accepts any value.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<String>,
}

/// Named groups. Any matching member selects a relay.
pub type RelayAttributeGroups = IndexMap<String, Vec<RelayAttributeMatcher>>;

/// Attribute conventions for finding relay and author indexers.
pub static DEFAULT_RELAY_ATTRIBUTE_GROUPS: LazyLock<RelayAttributeGroups> = LazyLock::new(|| {
    let matcher = |tag: &str, values: &[&str]| RelayAttributeMatcher {
        tag: tag.into(),
        values: values.iter().map(|value| (*value).to_owned()).collect(),
    };
    let indexer = ["Indexer", "indexer"];
    let relay_indexer = ["RelayIndexer", "relay-indexer", "relay_indexer"];
    indexmap! {
        "Indexer".into() => vec![matcher("T", &indexer), matcher("t", &indexer), matcher("k", &["10002"])],
        "RelayIndexer".into() => vec![matcher("T", &relay_indexer), matcher("t", &relay_indexer), matcher("k", &["30166", "10166"])],
    }
});

/// Configuration for a relay monitor. Each instance owns its pool adapter.
pub struct Nip66AggregatorOptions<P> {
    /// Host implementation of the subscription contract.
    pub pool: P,
    /// Monitor relay URLs chosen by the host.
    pub bootstrap: Vec<String>,
    /// Optional `#n` filter values.
    pub networks: Vec<String>,
    /// Override the built-in matcher groups.
    pub relay_attribute_groups: Option<RelayAttributeGroups>,
}

impl<P> Nip66AggregatorOptions<P> {
    /// Subscribe to the supplied bootstrap relays on all networks.
    pub fn new(pool: P, bootstrap: Vec<String>) -> Self {
        Self {
            pool,
            bootstrap,
            networks: Vec::new(),
            relay_attribute_groups: None,
        }
    }
}

/// A snapshot of the latest monitor tags and the most recent declared NIPs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Nip66RelayAttributes {
    /// Original tags, including any unrecognized extensions.
    pub tags: Vec<Vec<String>>,
    /// Distinct second fields by tag name in observation order.
    pub values: IndexMap<String, IndexSet<String>>,
    /// NIP numbers parsed from uppercase `N` tags.
    pub supported_nips: IndexSet<i64>,
}

impl Nip66RelayAttributes {
    fn matches(&self, matcher: &RelayAttributeMatcher) -> bool {
        self.values.get(&matcher.tag).is_some_and(|observed| {
            matcher.values.is_empty()
                || matcher.values.iter().any(|accepted| {
                    let accepted = accepted.to_lowercase();
                    observed
                        .iter()
                        .any(|value| value.to_lowercase() == accepted)
                })
        })
    }
}

// The web implementation uses parseInt(value, 10), accepting a decimal prefix.
fn nip_number(value: &str) -> Option<i64> {
    let value = value.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    let digits = value.strip_prefix(['+', '-']).unwrap_or(value);
    let len = digits.bytes().take_while(u8::is_ascii_digit).count();
    value[..value.len() - digits.len() + len].parse().ok()
}

#[derive(Default)]
struct Discovery {
    live: Option<Arc<()>>,
    relays: IndexMap<String, Nip66RelayAttributes>,
    // A report may omit all N tags. The web support index orders relays
    // by their first N declaration, which can arrive in a later report.
    declared: IndexSet<String>,
}

impl Discovery {
    fn capture(&mut self, event: &NostrEvent) {
        let Some(url) = event
            .tags
            .iter()
            .find(|tag| tag.first().is_some_and(|name| name == "d"))
            .and_then(|tag| tag.get(1))
            .filter(|url| !url.is_empty())
        else {
            return;
        };
        let attrs = self.relays.entry(url.clone()).or_default();
        attrs.tags.clone_from(&event.tags);
        attrs.values.clear();
        let mut nips = IndexSet::new();
        for tag in &event.tags {
            let [name, value, ..] = tag.as_slice() else {
                continue;
            };
            if name.is_empty() {
                continue;
            }
            attrs
                .values
                .entry(name.clone())
                .or_default()
                .insert(value.clone());
            if name == "N"
                && let Some(nip) = nip_number(value)
            {
                nips.insert(nip);
            }
        }
        if !nips.is_empty() {
            attrs.supported_nips = nips;
            self.declared.insert(url.clone());
        }
    }
}

/// An independent monitor subscription. Dropping it closes the live subscription.
pub struct Nip66Aggregator<P: Nip66RelayPool> {
    options: Nip66AggregatorOptions<P>,
    state: Arc<Mutex<Discovery>>,
    unsubscribe: Option<P::Unsubscribe>,
}

/// Allocate an idle aggregator. Call [`Nip66Aggregator::start`] to open the subscription.
pub fn create_nip66_aggregator<P: Nip66RelayPool>(
    options: Nip66AggregatorOptions<P>,
) -> Nip66Aggregator<P> {
    Nip66Aggregator {
        options,
        state: Arc::default(),
        unsubscribe: None,
    }
}

impl<P: Nip66RelayPool> Nip66Aggregator<P> {
    fn discovery(&self) -> MutexGuard<'_, Discovery> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Subscribe once. Repeating this while subscribed does nothing.
    pub fn start(&mut self) {
        if self.unsubscribe.is_some() {
            return;
        }
        let filter = Nip66Filter {
            kinds: [30166],
            networks: self.options.networks.clone(),
        };
        let token = Arc::new(());
        self.discovery().live = Some(token.clone());
        let weak = Arc::downgrade(&self.state);
        let on_event = Arc::new(move |event: &NostrEvent| {
            let Some(state) = weak.upgrade() else { return };
            let mut reports = state.lock().unwrap_or_else(PoisonError::into_inner);
            if reports
                .live
                .as_ref()
                .is_some_and(|live| Arc::ptr_eq(live, &token))
            {
                reports.capture(event);
            }
        });
        self.unsubscribe = Some(self.options.pool.subscribe(
            &self.options.bootstrap,
            filter,
            on_event,
        ));
    }

    /// Unsubscribe and preserve the reports. Retired callbacks cannot write to a later run.
    pub fn stop(&mut self) {
        if let Some(close) = self.unsubscribe.take() {
            self.discovery().live = None;
            close();
        }
    }

    /// Close any active subscription, clear discovery data and subscribe again.
    pub fn resync(&mut self) {
        self.stop();
        *self.discovery() = Discovery::default();
        self.start();
    }

    /// Snapshot of observed relay URLs in first-seen order.
    pub fn get_relay_set(&self) -> IndexSet<String> {
        self.discovery().relays.keys().cloned().collect()
    }

    /// List relays in order of their first NIP declarations.
    pub fn get_relays_supporting_nip(&self, nip: i64) -> Vec<String> {
        let reports = self.discovery();
        reports
            .declared
            .iter()
            .filter(|url| reports.relays[*url].supported_nips.contains(&nip))
            .cloned()
            .collect()
    }

    /// Check the last nonempty NIP declaration observed for a relay.
    pub fn relay_supports_nip(&self, url: &str, nip: i64) -> bool {
        self.discovery()
            .relays
            .get(url)
            .is_some_and(|attrs| attrs.supported_nips.contains(&nip))
    }

    /// Copy the latest report for a known URL.
    pub fn get_relay_attributes(&self, url: &str) -> Option<Nip66RelayAttributes> {
        self.discovery().relays.get(url).cloned()
    }

    /// Select relays matching at least one attribute matcher.
    pub fn get_relays_matching_attributes(
        &self,
        matchers: &[RelayAttributeMatcher],
    ) -> Vec<String> {
        self.discovery()
            .relays
            .iter()
            .filter(|(_, attrs)| matchers.iter().any(|matcher| attrs.matches(matcher)))
            .map(|(url, _)| url.clone())
            .collect()
    }

    /// Use the supplied groups for this query, or pass `None` to use the configured groups.
    pub fn get_relays_for_attribute_group(
        &self,
        name: &str,
        groups: Option<&RelayAttributeGroups>,
    ) -> Vec<String> {
        let groups = groups
            .or(self.options.relay_attribute_groups.as_ref())
            .unwrap_or(&DEFAULT_RELAY_ATTRIBUTE_GROUPS);
        self.get_relays_matching_attributes(groups.get(name).map(Vec::as_slice).unwrap_or_default())
    }
}

impl<P: Nip66RelayPool> Drop for Nip66Aggregator<P> {
    fn drop(&mut self) {
        self.stop();
    }
}
