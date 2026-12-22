//! Port of the best-effort and required-origin cases in web's outbox-relay-budget.test.ts.

use indexmap::{indexmap, indexset};
use kehto_services::{
    OUTBOX_RELAY_ORIGIN_BUDGET, bound_plan_relays, relay_origins, select_read_relays,
};

fn relay(i: usize) -> String {
    format!("wss://r{i}.example")
}

#[test]
fn prioritizes_uncovered_authors_then_redundancy_then_hints() {
    assert_eq!(
        OUTBOX_RELAY_ORIGIN_BUDGET + 1,
        kehto_firewall::MAX_PERMISSION_REQUIREMENTS
    );
    let candidates = indexmap! {
        "wss://hint.example".into() => indexset!{},
        relay(1) => indexset!{"a".into(),"b".into()},
        relay(2) => indexset!{"a".into(),"b".into(),"c".into()},
        relay(3) => indexset!{"d".into()},
    };
    let plan = select_read_relays(&candidates, 2);
    assert_eq!(plan.relays, [relay(2), relay(3)]);
    assert!(!plan.partial);
    assert_eq!(
        select_read_relays(&candidates, 3).relays,
        [relay(2), relay(3), relay(1)]
    );
    assert_eq!(
        select_read_relays(&candidates, 4).relays,
        candidates.keys().cloned().collect::<Vec<_>>()
    );
    assert!(select_read_relays(&candidates, 0).partial);
}

#[test]
fn groups_paths_and_breaks_ties_by_origin() {
    let candidates = (0..5)
        .rev()
        .map(|i| (relay(i), indexset! {format!("author-{i}")}))
        .collect();
    let plan = select_read_relays(&candidates, 3);
    assert_eq!(plan.relays, [relay(0), relay(1), relay(2)]);
    assert!(plan.partial);
    let same = indexmap! {
        "wss://same.example/a".into() => indexset!{"a".into()},
        "wss://same.example/b".into() => indexset!{"b".into()},
        relay(1) => indexset!{"c".into()},
        "invalid".into() => indexset!{"a".into()},
    };
    let plan = select_read_relays(&same, 1);
    assert_eq!(
        plan.relays,
        ["wss://same.example/a", "wss://same.example/b"]
    );
    assert!(plan.partial);
    assert!(!select_read_relays(&same, 2).partial);
    assert_eq!(
        relay_origins(&plan.relays)
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>(),
        ["wss://same.example"]
    );
}

#[test]
fn reserves_all_required_origins_and_refuses_unusable_plans() {
    let many: Vec<_> = (0..5).map(relay).collect();
    let plan = bound_plan_relays(&many, &many[4..], 2).unwrap();
    assert_eq!(plan.relays, [relay(0), relay(4)]);
    assert!(plan.partial);
    assert_eq!(bound_plan_relays(&many, &many, 2), Err("too many relays"));
    assert_eq!(
        bound_plan_relays(&many, &[relay(6)], 2),
        Err("invalid required relay destination")
    );
    let invalid = ["not a url".into()];
    assert_eq!(
        bound_plan_relays(&invalid, &invalid, 2),
        Err("invalid relay destination")
    );
    assert_eq!(
        bound_plan_relays(&invalid, &[], 2),
        Err("invalid relay destination")
    );
    let plan = bound_plan_relays(&[invalid[0].clone(), relay(1)], &[], 2).unwrap();
    assert!(plan.partial);
    assert_eq!(plan.relays, [relay(1)]);
    assert!(!bound_plan_relays(&[], &[], 2).unwrap().partial);
}
