//! NAP-INTENT. Wire snapshots from kehto/web cce65053 createIntentService.
//! The manifest fixture was signed with nostr-tools against "<p>Notes</p>".
use kehto_runtime::ServiceHandler;
use kehto_services::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, mpsc};

const FIRST: &str = "nip5d:35129:aa:primary";
const SECOND: &str = "nip5d:35129:bb:secondary";
const SENDER: &str = "catalog-source";
const PUBKEY: &str = "1b84c5567b126440995d3ed5aaba0565d71e1834604819ff9c17f5e9d5dd078f";

fn entry(id: &str) -> IntentCatalogEntry {
    serde_json::from_value(
        json!({"id":id,"title":"Notes","archetypes":{"note":{"contracts":[
          {"convention":"napplet:note/open","params":["event","relay"]}
        ]}}}),
    )
    .unwrap()
}

fn context() -> IntentResolverContext {
    IntentResolverContext {
        sender: SENDER.into(),
        ..Default::default()
    }
}

fn request() -> Value {
    json!({"archetype":"note","action":"open","convention":"napplet:note/open","payload":null})
}

fn config() -> CatalogIntentResolverOptions {
    CatalogIntentResolverOptions::new(|| Ok(vec![entry(FIRST), entry(SECOND)]), |_| Ok(()))
}

fn invoke(options: CatalogIntentResolverOptions, extra: Value) -> IntentResult {
    let mut req = request();
    req.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    create_catalog_intent_resolver(options)
        .invoke(&serde_json::from_value(req).unwrap(), &context())
}

fn send(service: &mut impl ServiceHandler, window: &str, message: Value) -> Value {
    let mut replies = Vec::new();
    service.handle_message(window, &message, &mut |v| replies.push(v));
    assert_eq!(replies.len(), 1);
    replies.pop().unwrap()
}

#[test]
fn signed_ads_use_matching_roles_and_keep_all_parameter_contracts() {
    let event = serde_json::from_value(json!({"kind":35129,"created_at":1790337600,"content":"Notes applet","tags":[["d","Notes"],["x","649bb39542b7b00e00baf7ed302b580ecd7461555a54ba2bafe0a765405dfb14"],["i","napplet:note/open","event","relay"],["z","note"],["i","napplet:note/open","event","relay"],["i","napplet:note/open","event"],["i","napplet:note/edit"],["i","napplet:other/open"],["title","Notes"]],"pubkey":PUBKEY,"id":"75f6e04e79d762533de2e15748b8b05ca2540360a09f04a225b6040fffdd78e5","sig":"5c6c95eaad34065aebe3e3c0b6c84a7d94b32c4f2a3f5fdbf6b2b1bf59e203fa003906d8b8195023e915f4833516f81d4f9d93b20195e5fd1d35ee49dab180d8"})).unwrap();
    let artifact = kehto_nip::verify_artifact(&event, b"<p>Notes</p>").unwrap();
    let mut manifest = artifact.manifest().clone();
    let item = manifest_to_intent_catalog_entry(&manifest).unwrap();
    assert_eq!(item.id, manifest.catalog_id);
    assert_eq!(item.title.as_deref(), Some("Notes"));
    assert_eq!(item.archetypes.len(), 1);
    let mut options = config();
    options.load_catalog = Box::new(move || Ok(vec![item.clone()]));
    let resolver = create_catalog_intent_resolver(options);
    let role = resolver.available("note").unwrap();
    let candidate = &role.candidates[0];
    assert_eq!(candidate.actions, ["open", "edit"]);
    assert_eq!(
        candidate.conventions,
        ["napplet:note/open", "napplet:note/edit"]
    );
    assert_eq!(candidate.contracts[0].params, ["event", "relay"]);
    assert_eq!(candidate.contracts[1].params, ["event"]);
    assert!(candidate.contracts[2].params.is_empty());
    assert_eq!(candidate.contracts.len(), 3);
    assert!(!resolver.available("other").unwrap().available);
    manifest.archetypes[0].slug = "feed".into();
    assert_eq!(
        manifest_to_intent_catalog_entry(&manifest),
        Err(IntentError::InvalidConvention)
    );
    manifest.format = kehto_nip::ManifestFormat::Legacy;
    assert!(
        manifest_to_intent_catalog_entry(&manifest)
            .unwrap()
            .archetypes
            .is_empty()
    );
}

#[test]
fn web_invocation_chooses_installed_default_and_retains_delivery() {
    let (tx, rx) = mpsc::channel();
    let mut options = CatalogIntentResolverOptions::new(
        || Ok(vec![entry(FIRST)]),
        move |accepted| tx.send(accepted).map_err(|_| IntentError::Rejected),
    );
    options.get_default_handler = Some(Box::new(|role| (role == "note").then(|| FIRST.into())));
    let resolver = create_catalog_intent_resolver(options);
    let mut service = create_intent_service(IntentServiceOptions::new(resolver, |w| {
        (w == "w").then(|| SENDER.into())
    }));
    assert_eq!(service.descriptor().name, "intent");
    let available = json!({"archetype":"note","available":true,"candidates":[{"id":FIRST,"title":"Notes","actions":["open"],"conventions":["napplet:note/open"],"contracts":[{"convention":"napplet:note/open","params":["event","relay"]}],"isDefault":true}],"hasDefault":true});
    assert_eq!(
        send(
            &mut service,
            "w",
            json!({"type":"intent.available","id":"a","archetype":"note"})
        ),
        json!({"type":"intent.available.result","id":"a","availability":available})
    );
    assert_eq!(
        send(
            &mut service,
            "w",
            json!({"type":"intent.handlers","id":"h"})
        ),
        json!({"type":"intent.handlers.result","id":"h","handlers":[available]})
    );
    let message = json!({"type":"intent.invoke","id":"i","request":request()});
    assert_eq!(
        send(&mut service, "wrong", message.clone())["result"],
        json!({"ok":false,"error":"invoke rejected"})
    );
    assert_eq!(
        send(&mut service, "w", message),
        json!({"type":"intent.invoke.result","id":"i","result":{"ok":true,"archetype":"note","action":"open","convention":"napplet:note/open","handler":FIRST}})
    );
    for kind in ["intent.deliver", "intent.changed", "intent.invoke.result"] {
        service.handle_message("w", &json!({"type":kind}), &mut |_| {
            panic!("unexpected response")
        });
    }
    service.on_window_destroyed("w");
    service.on_unregistered();
    drop(service);
    let accepted = rx.try_recv().unwrap();
    assert_eq!(accepted.handler, FIRST);
    assert_eq!(accepted.source_window_id.as_deref(), Some("w"));
    assert!(accepted.behavior.is_none());
    assert_eq!(
        json!(accepted.delivery),
        json!({"sender":SENDER,"archetype":"note","action":"open","convention":"napplet:note/open","payload":null})
    );
    assert!(rx.try_recv().is_err());
}

#[test]
fn malformed_or_spoofed_requests_never_touch_the_catalog() {
    let options =
        CatalogIntentResolverOptions::new(|| panic!("read catalog"), |_| panic!("dispatch"));
    let resolver = create_catalog_intent_resolver(options);
    let mut service =
        create_intent_service(IntentServiceOptions::new(resolver, |_| Some(SENDER.into())));
    for (field, invalid) in [
        ("sender", json!("forged")),
        ("action", json!("edit")),
        ("handler", json!("")),
        ("handler", Value::Null),
        ("behavior", json!({"focus":null})),
        ("behavior", json!({"hide":true})),
        (
            "handlerHint",
            json!({"address":format!("35129:{}:",PUBKEY)}),
        ),
        (
            "handlerHint",
            json!({"address":format!("35129:{}:target",PUBKEY.to_uppercase())}),
        ),
        (
            "handlerHint",
            json!({"address":format!("15129:{PUBKEY}:target")}),
        ),
        ("convention", json!("napplet:note/open?k=v")),
        ("convention", json!("napplet:note/open#frag")),
        ("convention", json!("napplet:note")),
        ("convention", json!("note/open")),
    ] {
        let mut req = request();
        req[field] = invalid;
        let result = send(
            &mut service,
            "w",
            json!({"type":"intent.invoke","id":"i","request":req}),
        );
        assert_eq!(
            result["result"],
            json!({"ok":false,"error":"invalid convention"})
        );
    }
}

#[test]
fn failed_lookup_and_replaced_sender_do_not_leak_host_state() {
    let mut options = config();
    options.load_catalog = Box::new(|| Err(IntentError::CatalogUnavailable));
    let resolver = create_catalog_intent_resolver(options);
    let mut service =
        create_intent_service(IntentServiceOptions::new(resolver, |_| Some(SENDER.into())));
    let msg = json!({"type":"intent.invoke","id":"i","request":request()});
    assert_eq!(
        send(&mut service, "w", msg.clone())["result"]["error"],
        "invoke rejected"
    );
    assert_eq!(
        send(
            &mut service,
            "w",
            json!({"type":"intent.handlers","id":"h"})
        ),
        json!({"type":"intent.handlers.result","id":"h","handlers":[],"error":"catalog unavailable"})
    );
    for (role, error) in [("", "invalid archetype"), ("note", "catalog unavailable")] {
        assert_eq!(
            send(
                &mut service,
                "w",
                json!({"type":"intent.available","id":"a","archetype":role})
            ),
            json!({"type":"intent.available.result","id":"a","availability":{"archetype":role,"available":false,"candidates":[],"hasDefault":false},"error":error})
        );
    }
    let sender = Mutex::new(Some(SENDER.to_string()));
    let mut service = create_intent_service(IntentServiceOptions::new(
        create_catalog_intent_resolver(config()),
        move |_| sender.lock().unwrap().take(),
    ));
    assert_eq!(
        send(&mut service, "w", msg)["result"]["error"],
        "invoke rejected"
    );
}

#[test]
fn explicit_authorization_then_default_then_hint_then_fallback() {
    let with_hint = json!({"handlerHint":{"address":format!("35129:{PUBKEY}:Upper:Case"), "relays":["wss://hint"]}});
    let mut options = config();
    options.get_default_handler = Some(Box::new(|_| Some(FIRST.into())));
    options.resolve_handler_hint = Some(Box::new(|_, _| panic!("hint overrides default")));
    assert_eq!(invoke(options, with_hint.clone()).unwrap().handler, FIRST);
    let mut options = config();
    options.resolve_handler_hint = Some(Box::new(|hint, candidates| {
        assert_eq!(hint.address, format!("35129:{PUBKEY}:Upper:Case"));
        assert_eq!(hint.relays.as_deref().unwrap(), ["wss://hint"]);
        Some(candidates[1].id.clone())
    }));
    assert_eq!(invoke(options, with_hint.clone()).unwrap().handler, SECOND);
    let mut options = config();
    options.resolve_handler_hint = Some(Box::new(|_, _| Some("uninstalled".into())));
    options.choose_handler = Some(Box::new(|role, items, sender| {
        assert_eq!((role, sender), ("note", SENDER));
        Some(items[0].id.clone())
    }));
    assert_eq!(invoke(options, with_hint).unwrap().handler, FIRST);
    let mut options = config();
    options.authorize_explicit_handler = Some(Box::new(|sender, id, req, candidate, ctx| {
        sender == SENDER
            && ctx.sender == SENDER
            && req.action == "open"
            && id == SECOND
            && candidate.id == SECOND
    }));
    options.get_default_handler = Some(Box::new(|_| Some(FIRST.into())));
    assert_eq!(
        invoke(options, json!({"handler":SECOND})).unwrap().handler,
        SECOND
    );
    let mut options = config();
    options.choose_handler = Some(Box::new(|_, _, _| Some(SECOND.into())));
    options.get_default_handler = Some(Box::new(|_| Some(FIRST.into())));
    assert_eq!(
        invoke(options, json!({"handler":"choose"}))
            .unwrap()
            .handler,
        SECOND
    );
    for handler in [FIRST, "missing"] {
        let mut options = config();
        options.get_default_handler = Some(Box::new(|_| Some(FIRST.into())));
        assert_eq!(
            invoke(options, json!({"handler":handler})),
            Err(IntentError::Rejected)
        );
    }
    assert_eq!(invoke(config(), json!({})), Err(IntentError::Rejected));
    assert_eq!(
        invoke(config(), json!({"handler":"choose"})),
        Err(IntentError::Cancelled)
    );
    for choice in [None, Some("missing")] {
        let mut options = config();
        options.choose_handler = Some(Box::new(move |_, _, _| choice.map(str::to_string)));
        assert_eq!(
            invoke(options, json!({})),
            Err(if choice.is_none() {
                IntentError::Cancelled
            } else {
                IntentError::Rejected
            })
        );
    }
}

#[test]
fn installation_requires_verified_support_and_host_acceptance() {
    let missing = json!({"action":"edit", "convention":"napplet:note/edit"});
    assert_eq!(
        invoke(config(), missing.clone()),
        Err(IntentError::UnsupportedAction)
    );
    let mut options = config();
    options.offer_uninstalled_handlers = Some(Box::new(|_, _| Some(FIRST.into())));
    assert_eq!(
        invoke(options, missing),
        Err(IntentError::UnsupportedAction)
    );
    let mut options = config();
    options.offer_uninstalled_handlers = Some(Box::new(|_, _| panic!("explicit fallback")));
    assert_eq!(
        invoke(
            options,
            json!({"handler":SECOND,"archetype":"profile","convention":"napplet:profile/open"})
        ),
        Err(IntentError::NoHandler)
    );
    let catalog = Arc::new(Mutex::new(Vec::new()));
    let installed = catalog.clone();
    let mut options = CatalogIntentResolverOptions::new(
        move || Ok(installed.lock().unwrap().clone()),
        |params| {
            assert_eq!(
                params.behavior.unwrap(),
                IntentBehavior {
                    focus: Some(true),
                    reuse: Some(false)
                }
            );
            Ok(())
        },
    );
    options.offer_uninstalled_handlers = Some(Box::new(move |_, _| {
        catalog.lock().unwrap().push(entry(FIRST));
        Some(FIRST.into())
    }));
    assert_eq!(
        invoke(options, json!({"behavior":{"focus":true,"reuse":false}}))
            .unwrap()
            .handler,
        FIRST
    );
    let options = CatalogIntentResolverOptions::new(
        || Ok(vec![entry(FIRST)]),
        |_| Err(IntentError::CatalogUnavailable),
    );
    assert_eq!(invoke(options, json!({})), Err(IntentError::Rejected));
}

#[test]
fn cancellation_and_ineligible_contracts() {
    let resolver = create_catalog_intent_resolver(CatalogIntentResolverOptions::new(
        || {
            let mut mismatched = entry(SECOND);
            mismatched.archetypes["note"].contracts[0].convention = "napplet:other/open".into();
            Ok(vec![
                entry("default"),
                entry("choose"),
                mismatched,
                entry(FIRST),
            ])
        },
        |_| panic!("should reject"),
    ));
    let req = serde_json::from_value(request()).unwrap();
    assert_eq!(
        resolver.invoke(&req, &Default::default()),
        Err(IntentError::Rejected)
    );
    let context = context();
    context.signal.cancel();
    assert_eq!(resolver.invoke(&req, &context), Err(IntentError::Rejected));
    let (tx, rx) = mpsc::channel();
    let off = resolver
        .on_changed(Arc::new(move |role| tx.send(role.clone()).unwrap()))
        .unwrap();
    resolver.notify_changed("note").unwrap();
    let snapshot = rx.try_recv().unwrap();
    assert_eq!(snapshot.candidates.len(), 1);
    assert!(!snapshot.has_default);
    off();
    resolver.notify_changed("note").unwrap();
    assert!(rx.try_recv().is_err());
}
