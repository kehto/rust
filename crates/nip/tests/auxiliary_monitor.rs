//! NIP-66 pool lifecycle, stale delivery and web comparison tests.

use kehto_nip::{
    DEFAULT_RELAY_ATTRIBUTE_GROUPS, Nip66AggregatorOptions, Nip66EventHandler, Nip66Filter,
    Nip66RelayPool, NostrEvent, RelayAttributeGroups, RelayAttributeMatcher,
    create_nip66_aggregator,
};
use serde_json::{Value, from_value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[derive(Clone, Default)]
struct Pool {
    calls: Rc<RefCell<Vec<Value>>>,
    callbacks: Rc<RefCell<Vec<Nip66EventHandler>>>,
    closed: Rc<Cell<usize>>,
    cached: Option<NostrEvent>,
}

impl Nip66RelayPool for Pool {
    type Unsubscribe = Box<dyn FnOnce()>;

    fn subscribe(
        &mut self,
        relays: &[String],
        filter: Nip66Filter,
        on_event: Nip66EventHandler,
    ) -> Self::Unsubscribe {
        self.calls
            .borrow_mut()
            .push(json!({"relays": relays, "filter": filter}));
        if let Some(report) = &self.cached {
            on_event(report);
        }
        // Keep the handle to model a callback already scheduled at cancellation.
        self.callbacks.borrow_mut().push(on_event);
        let closed = self.closed.clone();
        Box::new(move || closed.set(closed.get() + 1))
    }
}

fn vectors() -> Value {
    let vectors: Value = serde_json::from_str(include_str!("auxiliary.json")).unwrap();
    vectors["nip66"].clone()
}

#[test]
fn tag_snapshots_group_selection_and_subscriptions_match_web() {
    let data = vectors();
    let pool = Pool::default();
    let mut options =
        Nip66AggregatorOptions::new(pool.clone(), vec!["wss://monitor.example.com".into()]);
    options.networks = vec!["clearnet".into(), "tor".into()];
    let mut monitor = create_nip66_aggregator(options);
    monitor.start();
    monitor.start();
    for event in data["inputs"].as_array().unwrap() {
        pool.callbacks.borrow()[0](&from_value(event.clone()).unwrap());
    }
    for report in data["reports"].as_array().unwrap() {
        let relay = report["url"].as_str().unwrap();
        let attrs = monitor.get_relay_attributes(relay).unwrap();
        assert_eq!(json!(attrs.tags), report["tags"]);
        assert_eq!(json!(attrs.values), report["values"]);
        assert_eq!(json!(attrs.supported_nips), report["supportedNips"]);
    }
    for query in data["support"].as_array().unwrap() {
        let nip = query["nip"].as_i64().unwrap();
        assert_eq!(
            json!(monitor.get_relays_supporting_nip(nip)),
            query["relays"]
        );
    }
    assert_eq!(json!(*DEFAULT_RELAY_ATTRIBUTE_GROUPS), data["defaults"]);
    for (name, relays) in data["groups"].as_object().unwrap() {
        assert_eq!(
            json!(monitor.get_relays_for_attribute_group(name, None)),
            *relays
        );
    }
    let matcher = RelayAttributeMatcher {
        tag: "x-kehto-role".into(),
        values: vec![],
    };
    assert_eq!(
        json!(monitor.get_relays_matching_attributes(&[matcher])),
        data["roles"]
    );
    monitor.stop();
    monitor.stop();
    assert_eq!(json!(monitor.get_relay_set()), data["stopped"]);
    monitor.resync();
    assert_eq!(json!(monitor.get_relay_set()), data["reset"]);
    monitor.stop();
    assert_eq!(json!(*pool.calls.borrow()), data["subscriptions"]);
    assert_eq!(pool.closed.get(), data["closed"]);
}

#[test]
fn cached_reports_and_group_overrides_are_local_to_each_monitor() {
    let cached = from_value(vectors()["inputs"][3].clone()).unwrap();
    let pool = Pool {
        cached: Some(cached),
        ..Default::default()
    };
    let mut options =
        Nip66AggregatorOptions::new(pool.clone(), vec!["wss://monitor.example.com".into()]);
    let groups: RelayAttributeGroups = from_value(json!({
        "ProfileSearch": [{"tag":"x-kehto-role", "values":["PROFILE-SEARCH"]}]
    }))
    .unwrap();
    options.relay_attribute_groups = Some(groups.clone());
    let mut custom = create_nip66_aggregator(options);
    let mut standard = create_nip66_aggregator(Nip66AggregatorOptions::new(
        pool.clone(),
        vec!["wss://monitor.example.com".into()],
    ));
    custom.start();
    assert_eq!(pool.calls.borrow()[0]["filter"], json!({"kinds":[30166]}));
    assert!(standard.get_relay_set().is_empty());
    assert_eq!(
        custom.get_relays_for_attribute_group("ProfileSearch", None),
        ["wss://search.relay"]
    );
    standard.start();
    assert!(
        standard
            .get_relays_for_attribute_group("ProfileSearch", None)
            .is_empty()
    );
    assert_eq!(
        standard.get_relays_for_attribute_group("ProfileSearch", Some(&groups)),
        ["wss://search.relay"]
    );
}

#[test]
fn retired_callbacks_cannot_repopulate_the_index() {
    let data = vectors();
    let first = from_value(data["inputs"][1].clone()).unwrap();
    let late = from_value(data["inputs"][2].clone()).unwrap();
    let pool = Pool::default();
    let mut monitor = create_nip66_aggregator(Nip66AggregatorOptions::new(
        pool.clone(),
        vec!["wss://monitor.example.com".into()],
    ));
    monitor.stop();
    assert_eq!(pool.closed.get(), 0);
    monitor.start();
    let retired = pool.callbacks.borrow()[0].clone();
    retired(&first);
    assert!(monitor.relay_supports_nip("wss://relay-indexer.relay", 66));
    monitor.stop();
    retired(&late);
    assert!(
        monitor
            .get_relay_attributes("wss://indexer.relay")
            .is_none()
    );
    monitor.start();
    retired(&late);
    assert!(!monitor.relay_supports_nip("wss://indexer.relay", 65));
    monitor.resync();
    assert_eq!(pool.closed.get(), 2);
    pool.callbacks.borrow()[1](&first);
    assert!(monitor.get_relay_set().is_empty());
    let current = pool.callbacks.borrow()[2].clone();
    std::thread::spawn(move || current(&late)).join().unwrap();
    assert!(monitor.relay_supports_nip("wss://indexer.relay", 65));
    drop(monitor);
    assert_eq!(pool.closed.get(), 3);
    retired(&first);
}
