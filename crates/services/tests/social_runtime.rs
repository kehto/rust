//! Exercise real runtime policy, stale endpoint and push boundaries for social services.

use kehto_runtime::{
    PermissionAdapter, PermissionCategory, PermissionPrincipal, PermissionRequirement,
    PermissionRuleAction, Runtime, RuntimeAdapter, RuntimePermissions, SessionEntry,
    create_runtime,
};
use kehto_services::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, mpsc};

const PUBKEY: &str = "1b84c5567b126440995d3ed5aaba0565d71e1834604819ff9c17f5e9d5dd078f";
const NPUB: &str = "npub1rwzv24nmzfjypx2a8m264ws9vht3uxp5vpypnluuzl67n4waq78suk0wul";
const RELAY: &str = "wss://RELAY.example:443/";

fn session(id: &str, domain: &str) -> SessionEntry {
    let mut entry = SessionEntry::new(id, "Reader", "a".repeat(64)).with_domains([domain]);
    entry.permission_principal = Some(PermissionPrincipal::Development {
        target: "http://localhost:5173".into(),
        artifact_hash: entry.aggregate_hash.clone(),
    });
    entry
}

fn runtime(domain: &str, approve: bool) -> (Runtime, mpsc::Receiver<Vec<PermissionRequirement>>) {
    let (tx, rx) = mpsc::channel();
    let adapter = PermissionAdapter {
        default_decision: Some(Box::new(move |request, _| {
            if request
                .requirements
                .iter()
                .any(|r| r.category != PermissionCategory::Interface)
            {
                tx.send(request.requirements.clone()).ok();
                if !approve {
                    return PermissionRuleAction::Deny;
                }
            }
            PermissionRuleAction::Allow
        })),
        ..Default::default()
    };
    let mut rt = create_runtime(RuntimeAdapter {
        permissions: Some(RuntimePermissions::new(adapter).unwrap()),
        ..Default::default()
    });
    let token = rt.register_session(session("w", domain));
    assert!(rt.is_current(&token));
    (rt, rx)
}

fn send(rt: &mut Runtime, kind: &str, id: &str, mut request: Value) -> Value {
    request["type"] = kind.into();
    request["id"] = id.into();
    let mut replies = rt.handle_message("w", &request);
    assert_eq!(replies.len(), 1, "{kind}");
    let reply = replies.pop().unwrap();
    assert_eq!(reply.window_id, "w");
    assert_eq!(reply.message["id"], id);
    assert_eq!(reply.message["type"], format!("{kind}.result"));
    reply.message
}

fn quiet() -> LegacyWarning {
    LegacyWarning::new().with_sink(|_| panic!("legacy"))
}

#[test]
fn link_approval_sees_only_exact_canonical_destination() {
    for approve in [true, false] {
        let (mut rt, rx) = runtime("link", approve);
        let (opened, calls) = mpsc::channel();
        rt.register_service(
            "link",
            create_link_service(LinkServiceOptions {
                open: Some(Box::new(move |ctx| {
                    opened.send(ctx.url.to_string()).unwrap();
                    LinkOpenResult::Opened
                })),
                warning: quiet(),
                ..Default::default()
            }),
        );
        let request = json!({"url":"https://EXAMPLE.com:443/a?b=1","options":{"label":"unsafe"}});
        let reply = send(&mut rt, "link.open", "l", request);
        let expected = "https://example.com/a?b=1";
        let requirements = rx.try_recv().unwrap();
        assert!(
            requirements
                .iter()
                .any(|r| r.operation == "link.open" && r.scope.value == expected)
        );
        assert_eq!(reply["status"], if approve { "opened" } else { "denied" });
        assert_eq!(
            calls.try_recv().ok().as_deref(),
            approve.then_some(expected)
        );
        rt.unregister_service("link");
    }
}

fn approved(ctx: &CommonServiceContext<'_>) {
    assert_eq!(ctx.window_id, "w");
    assert_eq!(ctx.relays.unwrap(), [RELAY]);
    assert!(!ctx.signal.aborted());
}

#[test]
fn common_authorization_precedes_all_hooks_and_local_helpers_need_no_relay() {
    let (mut rt, rx) = runtime("common", true);
    let options = CommonServiceOptions {
        plan_relays: Some(Box::new(|op, target| {
            assert_eq!(target.is_none(), op == CommonRelayOperation::Follows);
            Some(vec![RELAY.into(), RELAY.into()])
        })),
        get_profile: Some(Box::new(|target, ctx| {
            approved(ctx);
            assert_eq!(target.pubkey, PUBKEY);
            Ok(Default::default())
        })),
        follows: Some(Box::new(|ctx| {
            approved(ctx);
            Ok(vec![])
        })),
        follow: Some(Box::new(|_, ctx| {
            approved(ctx);
            Ok(Default::default())
        })),
        unfollow: Some(Box::new(|_, ctx| {
            approved(ctx);
            Ok(Default::default())
        })),
        react: Some(Box::new(|_, _, _, ctx| {
            approved(ctx);
            Ok(Default::default())
        })),
        report: Some(Box::new(|_, _, _, ctx| {
            approved(ctx);
            Ok(Default::default())
        })),
        warning: quiet(),
    };
    rt.register_service("common", create_common_service(options));
    assert_eq!(
        send(
            &mut rt,
            "common.encodeNip19",
            "0",
            json!({"input":{"type":"npub","hex":PUBKEY}})
        )["value"],
        NPUB
    );
    assert!(rx.try_recv().is_err());
    for (op, target, resource) in [
        ("getProfile", json!({"target":NPUB}), Some(NPUB)),
        ("follows", json!({}), None),
        ("follow", json!({"pubkeys":[NPUB]}), Some(NPUB)),
        ("unfollow", json!({"pubkeys":[NPUB]}), Some(NPUB)),
        (
            "react",
            json!({"targetEventId":PUBKEY,"reaction":"+"}),
            Some(PUBKEY),
        ),
        (
            "report",
            json!({"target":{"type":"pubkey","pubkey":NPUB},"reason":"spam","text":"reason"}),
            Some(NPUB),
        ),
    ] {
        let reply = send(&mut rt, &format!("common.{op}"), op, target);
        assert_eq!(reply["ok"], true, "{reply}");
        let snapshots = rx.try_iter().collect::<Vec<_>>();
        let requirements = snapshots.first().unwrap();
        assert!(snapshots.iter().all(|other| other == requirements));
        let wanted = format!("common.{}", if op == "getProfile" { "profile" } else { op });
        assert!(
            requirements
                .iter()
                .any(|r| r.operation == wanted && r.scope.value == "wss://relay.example")
        );
        if let Some(value) = resource {
            assert!(
                requirements
                    .iter()
                    .any(|r| r.category == PermissionCategory::Resource && r.scope.value == value)
            );
        }
    }
}

#[test]
fn no_network_for_unplanned_origins_or_denials() {
    let (mut rt, _) = runtime("common", false);
    for (url, error) in [
        ("", "invalid request"),
        ("https://relay.example", "forbidden"),
        ("wss://relay.example/sub", "forbidden"),
        ("wss://relay.example/?query", "forbidden"),
        (RELAY, "user-denied"),
    ] {
        rt.register_service(
            "common",
            create_common_service(CommonServiceOptions {
                plan_relays: Some(Box::new(move |_, _| {
                    (!url.is_empty()).then(|| vec![url.into()])
                })),
                follows: Some(Box::new(|_| panic!("executed denied request"))),
                warning: quiet(),
                ..Default::default()
            }),
        );
        assert_eq!(
            send(&mut rt, "common.follows", "f", json!({}))["error"],
            error
        );
    }
}

fn catalog() -> CatalogIntentResolver {
    create_catalog_intent_resolver(CatalogIntentResolverOptions::new(
        || {
            Ok(vec![
        serde_json::from_value(json!({"id":"catalog-target","archetypes":{"note":{"contracts":[{"convention":"napplet:note/open","params":[]}]}}})).unwrap()
    ])
        },
        |_| Ok(()),
    ))
}

#[test]
fn intent_changes_only_reach_current_injected_sources() {
    for approve in [true, false] {
        let (mut rt, rx) = runtime("intent", approve);
        rt.register_session(session("other", "common"));
        let resolver = catalog();
        rt.register_service(
            "intent",
            create_intent_service(IntentServiceOptions::new(resolver.clone(), |_| {
                Some("verified".into())
            })),
        );
        resolver.notify_changed("note").unwrap();
        let pushes = rt.drain_deliveries();
        assert_eq!(pushes.len(), 1);
        assert_eq!(pushes[0].window_id, "w");
        assert_eq!(pushes[0].message["type"], "intent.changed");
        let req = json!({"request":{"archetype":"note","action":"open","convention":"napplet:note/open"}});
        assert_eq!(
            send(&mut rt, "intent.invoke", "i", req)["result"]["ok"],
            approve
        );
        assert!(
            rx.try_recv()
                .unwrap()
                .iter()
                .any(|r| r.scope.value == "intent:target:note:action:open")
        );
        resolver.notify_changed("note").unwrap();
        rt.register_session(session("w", "intent"));
        assert!(rt.drain_deliveries().is_empty());
        rt.unregister_service("intent");
        resolver.notify_changed("note").unwrap();
        assert!(rt.drain_deliveries().is_empty());
    }
}

#[test]
fn detached_handlers_release_their_catalog_callback() {
    use kehto_runtime::{ServiceDescriptor, ServiceHandler, ServiceRuntimeContext};
    #[derive(Default)]
    struct Capture(Arc<Mutex<Option<ServiceRuntimeContext>>>);
    impl ServiceHandler for Capture {
        fn descriptor(&self) -> ServiceDescriptor {
            ServiceDescriptor::new("intent", "1.0.0")
        }
        fn handle_message(&mut self, _: &str, _: &Value, _: &mut dyn FnMut(Value)) {}
        fn on_registered(&mut self, context: ServiceRuntimeContext) {
            *self.0.lock().unwrap() = Some(context);
        }
    }
    let (mut rt, _) = runtime("intent", true);
    let capture = Capture::default();
    let slot = capture.0.clone();
    rt.register_service("intent", capture);
    let context = slot.lock().unwrap().take().unwrap();
    let resolver = catalog();
    let mut service = create_intent_service(IntentServiceOptions::new(resolver.clone(), |_| {
        Some("source".into())
    }));
    service.on_registered(context.clone());
    drop(service);
    resolver.notify_changed("note").unwrap();
    assert!(rt.drain_deliveries().is_empty());

    struct EmptyCatalog;
    impl IntentResolver for EmptyCatalog {
        fn available(&self, _: &str) -> Result<IntentAvailability, IntentError> {
            Ok(Default::default())
        }
        fn handlers(&self) -> Result<Vec<IntentAvailability>, IntentError> {
            Ok(vec![])
        }
        fn invoke(&self, _: &IntentRequest, _: &IntentResolverContext) -> IntentResult {
            Err(IntentError::NoHandler)
        }
    }
    rt.register_service(
        "intent",
        create_intent_service(IntentServiceOptions::new(EmptyCatalog, |_| {
            Some("source".into())
        })),
    );
    let req =
        json!({"request":{"archetype":"note","action":"open","convention":"napplet:note/open"}});
    assert_eq!(
        send(&mut rt, "intent.invoke", "i", req)["result"]["error"],
        "no handler"
    );
}
#[test]
fn lists_grants_the_planned_identifier_and_no_other_relays() {
    let req = json!({"list":{"type":"follow-sets","identifier":"team"},"items":[{"itemType":"pubkey","value":PUBKEY}]});
    for approve in [true, false] {
        let (mut rt, rx) = runtime("lists", approve);
        let options = ListsServiceOptions {
            supported: Some(Box::new(|_| Ok(vec![]))),
            plan_mutation: Some(Box::new(|list, _, _| {
                Ok(ListsMutationPlan {
                    resource: format!("30000:{}", list.identifier().unwrap()),
                    relays: vec![RELAY.into()],
                })
            })),
            add: Some(Box::new(|list, items, _, ctx| {
                approved(ctx);
                assert_eq!(list.identifier(), Some("team"));
                assert_eq!(items[0].value, PUBKEY);
                ListMutationResult {
                    ok: true,
                    added: Some(1),
                    ..Default::default()
                }
            })),
            warning: quiet(),
            ..Default::default()
        };
        rt.register_service("lists", create_lists_service(options));
        assert_eq!(
            send(&mut rt, "lists.supported", "s", json!({}))["lists"],
            json!([])
        );
        let result = send(&mut rt, "lists.add", "a", req.clone());
        assert_eq!(result["ok"], approve);
        let scopes = rx.try_recv().unwrap();
        assert!(scopes.iter().any(|r| r.scope.value == "30000:team"));
        assert!(
            scopes
                .iter()
                .any(|r| r.scope.value == "wss://relay.example")
        );
        if !approve {
            assert_eq!(result["error"], "list-unavailable");
            assert_eq!(result["reason"], "user-denied");
        }
    }
}

#[test]
fn lists_fail_closed_without_destination_or_if_validation_failed() {
    let (mut rt, rx) = runtime("lists", true);
    for mode in ["missing", "invalid", "unsupported"] {
        let mut options = ListsServiceOptions {
            add: Some(Box::new(|_, _, _, _| panic!("mutation executed"))),
            warning: quiet(),
            ..Default::default()
        };
        if mode != "missing" {
            options.plan_mutation = Some(Box::new(move |_, _, _| {
                if mode == "unsupported" {
                    return Err(Box::new(ListMutationResult::failure(
                        "unsupported-list",
                        "Unavailable",
                    )));
                }
                Ok(ListsMutationPlan {
                    relays: vec![],
                    resource: "bookmarks".into(),
                })
            }));
        }
        rt.register_service("lists", create_lists_service(options));
        let reply = send(
            &mut rt,
            "lists.add",
            mode,
            json!({"list":{"kind":10003},"items":[]}),
        );
        assert_eq!(
            reply["error"],
            if mode == "unsupported" {
                "unsupported-list"
            } else {
                "list-unavailable"
            }
        );
        assert!(rx.try_recv().is_err());
    }
}

#[test]
fn rejected_interface_authorization_conceals_support() {
    let permissions = RuntimePermissions::new(PermissionAdapter {
        default_decision: Some(Box::new(|_, _| PermissionRuleAction::Allow)),
        allowed: Some(Box::new(|_, _, _| false)),
        ..Default::default()
    })
    .unwrap();
    let mut rt = create_runtime(RuntimeAdapter {
        permissions: Some(permissions),
        ..Default::default()
    });
    rt.register_session(session("w", "lists"));
    rt.register_service(
        "lists",
        create_lists_service(ListsServiceOptions {
            supported: Some(Box::new(|_| panic!("read support"))),
            ..Default::default()
        }),
    );
    assert_eq!(
        send(&mut rt, "lists.supported", "s", json!({}))["lists"],
        json!([])
    );
}
