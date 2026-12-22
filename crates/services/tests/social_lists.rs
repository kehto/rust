//! NAP-LISTS wire and NIP-65 mutation vectors, including kehto/web cce65053.
use kehto_runtime::ServiceHandler;
use kehto_services::*;
use serde_json::{Value, json};
use std::sync::mpsc;

fn support() -> ListSupport {
    serde_json::from_value(
        json!({"kind":10003,"type":"bookmarks","addressable":false,"supportedItemTypes":["event"]}),
    )
    .unwrap()
}

fn request() -> Value {
    json!({"list":{"type":"bookmarks"},"items":[{"itemType":"event","value":"e".repeat(64),"relay":"wss://relay.example"}]})
}

fn send(service: &mut ListsService, op: &str, mut req: Value) -> Value {
    req["id"] = format!("{op}-1").into();
    req["type"] = format!("lists.{op}").into();
    let mut replies = vec![];
    service.handle_message("win-lists", &req, &mut |m| replies.push(m));
    assert_eq!(replies.len(), 1);
    let response = replies.pop().unwrap();
    assert_eq!(response["type"], format!("lists.{op}.result"));
    assert_eq!(response["id"], format!("{op}-1"));
    response
}

#[test]
fn web_unavailable_and_unsupported_directions() {
    let mut service = create_lists_service(ListsServiceOptions::default());
    assert_eq!(service.descriptor().name, "lists");
    assert_eq!(
        send(&mut service, "supported", json!({})),
        json!({"type":"lists.supported.result","id":"supported-1","lists":[]})
    );
    for op in ["add", "remove"] {
        assert_eq!(
            send(&mut service, op, request()),
            json!({"type":format!("lists.{op}.result"),"id":format!("{op}-1"),"ok":false,"error":"unsupported","reason":format!("lists.{op} unavailable"),"supported":[]})
        );
    }
    for _ in 0..2 {
        service.handle_message(
            "win-lists",
            &json!({"type":"lists.add.result"}),
            &mut |_| panic!("echoed reply"),
        );
    }
    service.on_unregistered();
}

#[test]
fn web_actions_preserve_inputs_and_warn_once_on_mutation() {
    let (tx, rx) = mpsc::channel();
    let mut service = create_lists_service(ListsServiceOptions {
        supported: Some(Box::new(|ctx| {
            assert_eq!(ctx.window_id, "win-lists");
            Ok(vec![support()])
        })),
        add: Some(Box::new(|list, items, options, ctx| {
            assert_eq!(list.resolve(&[support()], items).unwrap().kind, 10003);
            assert!(options.unwrap().create);
            assert_eq!(ctx.window_id, "win-lists");
            assert!(ctx.relays.is_none());
            ListMutationResult {
                ok: true,
                event_id: Some("add-event".into()),
                added: Some(1),
                ..Default::default()
            }
        })),
        remove: Some(Box::new(|list, items, options, _| {
            assert_eq!(json!(list), request()["list"]);
            assert_eq!(json!(items), request()["items"]);
            assert!(options.is_none());
            ListMutationResult {
                ok: true,
                event_id: Some("remove-event".into()),
                removed: Some(1),
                ..Default::default()
            }
        })),
        warning: LegacyWarning::new().with_sink(move |s| tx.send(s.to_string()).unwrap()),
        ..Default::default()
    });
    assert_eq!(
        send(&mut service, "supported", json!({})),
        json!({"type":"lists.supported.result","id":"supported-1","lists":[support()]})
    );
    assert!(rx.try_recv().is_err());
    let mut add = request();
    add["options"] = json!({"create":true});
    assert_eq!(
        send(&mut service, "add", add),
        json!({"type":"lists.add.result","id":"add-1","ok":true,"eventId":"add-event","added":1})
    );
    assert_eq!(
        send(&mut service, "remove", request()),
        json!({"type":"lists.remove.result","id":"remove-1","ok":true,"eventId":"remove-event","removed":1})
    );
    let warning = rx.try_recv().unwrap();
    assert!(
        warning.contains("[FW-LISTS-LEGACY-001]")
            && warning.contains("mutation planning")
            && warning.contains("once per service instance")
    );
    assert!(rx.try_recv().is_err());
}

#[test]
fn reject_invalid_ref_item_and_marker_before_any_hook() {
    let mut service = create_lists_service(ListsServiceOptions {
        add: Some(Box::new(|_, _, _, _| panic!("called host"))),
        warning: LegacyWarning::new().with_sink(|_| panic!("no mutation")),
        ..Default::default()
    });
    for (field, invalid, error) in [
        (
            "list",
            json!({"kind":10003,"type":"bookmarks"}),
            "invalid-list-ref",
        ),
        ("list", json!({"kind":30000}), "missing-identifier"),
        ("list", json!({"type":"follow-sets"}), "missing-identifier"),
        ("list", json!({"type":"NOT A SLUG"}), "invalid-list-ref"),
        ("list", json!({"kind":10002}), "unsupported-item"),
        (
            "list",
            json!({"type":"relay-list-metadata"}),
            "unsupported-item",
        ),
        (
            "items",
            json!([{"itemType":"event","value":""}]),
            "invalid-item",
        ),
        (
            "items",
            json!([{"itemType":"raw","value":"anything"}]),
            "invalid-item",
        ),
        (
            "items",
            json!([{"itemType":"relay","marker":"both","value":"wss://relay"}]),
            "invalid-item",
        ),
        ("options", json!({"create":"true"}), "invalid-list-ref"),
    ] {
        let mut req = request();
        req[field] = invalid;
        assert_eq!(send(&mut service, "add", req)["error"], error);
    }
}

#[test]
fn unsupported_ambiguous_and_private_sets_return_safe_choices() {
    let a = ListSupport {
        kind: 30020,
        name: "release-artifact-sets".into(),
        addressable: true,
        supported_item_types: None,
        private_items: None,
    };
    let b = ListSupport {
        kind: 30063,
        ..a.clone()
    };
    let registry = [support(), a.clone(), b.clone()];
    let resolve = |list: Value, items: &[ListItem]| {
        serde_json::from_value::<ListRef>(list)
            .unwrap()
            .resolve(&registry, items)
            .cloned()
    };
    let missing = resolve(json!({"type":"other"}), &[]).unwrap_err();
    assert_eq!(missing.error.as_deref(), Some("unsupported-list"));
    assert_eq!(missing.supported.unwrap(), registry);
    let ambiguous = resolve(json!({"type":"release-artifact-sets"}), &[]).unwrap_err();
    assert_eq!(ambiguous.error.as_deref(), Some("ambiguous-list"));
    assert_eq!(ambiguous.supported.unwrap(), [a, b]);
    assert_eq!(
        resolve(json!({"kind":30020,"identifier":"special"}), &[]).unwrap(),
        registry[1]
    );
    let extra = ListSupport {
        kind: 30091,
        name: "custom-set".into(),
        addressable: true,
        ..support()
    };
    let reference: ListRef = serde_json::from_value(json!({"type":"custom-set"})).unwrap();
    assert_eq!(
        reference
            .resolve(&[extra], &[])
            .unwrap_err()
            .error
            .as_deref(),
        Some("missing-identifier")
    );
    let item: ListItem = serde_json::from_value(
        json!({"itemType":"event","visibility":"private","value":"e".repeat(64)}),
    )
    .unwrap();
    assert_eq!(
        resolve(json!({"kind":10003}), &[item])
            .unwrap_err()
            .error
            .as_deref(),
        Some("private-items-unsupported")
    );
    assert_eq!(
        resolve(json!({"kind":10003}), &[relay(None)])
            .unwrap_err()
            .error
            .as_deref(),
        Some("unsupported-item")
    );
}

fn relay(marker: Option<ListMarker>) -> ListItem {
    ListItem {
        item_type: ListItemType::Relay,
        value: "wss://relay.example".into(),
        relay: None,
        marker,
        label: None,
        visibility: None,
    }
}

#[test]
fn nip65_add_deduplicate_rewrite_and_remove_are_atomic() {
    use ListMarker::*;
    let unrelated = vec![
        vec!["client".into(), "Example".into()],
        vec!["r".into(), "wss://other".into()],
    ];
    let mut tags = unrelated.clone();
    for (marker, inverse) in [(Read, "write"), (Write, "read")] {
        assert_eq!(
            mutate_nip65(&mut tags, &[relay(None), relay(Some(ReadWrite))], true),
            Ok(1)
        );
        assert_eq!(tags[2], ["r", "wss://relay.example"]);
        assert_eq!(
            mutate_nip65(&mut tags, &[relay(Some(marker))], false),
            Ok(1)
        );
        assert_eq!(tags[2], ["r", "wss://relay.example", inverse]);
        assert_eq!(
            mutate_nip65(&mut tags, &[relay(Some(marker))], false),
            Ok(0)
        );
        assert_eq!(mutate_nip65(&mut tags, &[relay(None)], false), Ok(1));
    }
    assert_eq!(
        mutate_nip65(&mut tags, &[relay(Some(Read)), relay(Some(Write))], true),
        Ok(2)
    );
    assert_eq!(mutate_nip65(&mut tags, &[relay(Some(Read))], false), Ok(1));
    assert_eq!(tags[2], ["r", "wss://relay.example", "write"]);
    assert_eq!(
        mutate_nip65(&mut tags, &[relay(Some(ReadWrite))], false),
        Ok(1)
    );
    for (invalid, code) in [
        (
            ListItem {
                value: "https://bad".into(),
                ..relay(None)
            },
            "invalid-item",
        ),
        (
            ListItem {
                visibility: Some(ListVisibility::Private),
                ..relay(None)
            },
            "private-items-unsupported",
        ),
    ] {
        assert_eq!(
            mutate_nip65(&mut tags, &[relay(None), invalid], true),
            Err(code)
        );
        assert_eq!(tags, unrelated);
    }
}

#[test]
fn supported_hook_errors_and_revoked_outcomes() {
    let mut service = create_lists_service(ListsServiceOptions {
        supported: Some(Box::new(|_| Err("lists request failed"))),
        ..Default::default()
    });
    assert_eq!(
        send(&mut service, "supported", json!({}))["error"],
        "lists request failed"
    );
    let mut service = create_lists_service(ListsServiceOptions {
        supported: Some(Box::new(|ctx| {
            ctx.signal.cancel();
            Ok(vec![support()])
        })),
        remove: Some(Box::new(|_, _, _, ctx| {
            ctx.signal.cancel();
            ListMutationResult {
                ok: true,
                ..Default::default()
            }
        })),
        ..Default::default()
    });
    assert_eq!(
        send(&mut service, "supported", json!({}))["lists"],
        json!([])
    );
    let failure = send(&mut service, "remove", request());
    assert_eq!(failure["error"], "list-unavailable");
    assert_eq!(failure["reason"], "user-denied");
}
