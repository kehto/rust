//! NAP-INTENT at napplet/naps 005a70f. One accepted request, independent
//! source and target lifetimes, and only the public fields reach the target.

use super::support::artifact;
use kehto_services::{
    CatalogIntentResolverOptions, IntentError, IntentServiceOptions,
    create_catalog_intent_resolver, create_intent_service, manifest_to_intent_catalog_entry,
};
use kehto_shell::{OriginIdentity, Runtime, ShellBridge, ShellBridgeOptions, normalize_intent_uri};
use serde_json::json;
use std::sync::mpsc::channel;

#[test]
fn accepted_work_reaches_only_the_verified_ready_handler_even_after_source_teardown() {
    let source = artifact("empty");
    let target = artifact("receiver");
    let sender = source.catalog_id().to_owned();
    let entry = manifest_to_intent_catalog_entry(target.manifest()).unwrap();
    let (send, retained) = channel();
    let resolver = create_catalog_intent_resolver(CatalogIntentResolverOptions::new(
        move || Ok(vec![entry.clone()]),
        move |work| send.send(work).map_err(|_| IntentError::Rejected),
    ));
    let service = create_intent_service(IntentServiceOptions::new(resolver, move |window| {
        (window == "source").then(|| sender.clone())
    }));
    let mut runtime = Runtime::default();
    runtime.register_service("intent", service);
    let (sent, handoffs) = channel();
    let mut host = ShellBridge::with_options(
        runtime,
        ShellBridgeOptions {
            on_send_to_napplet: Some(Box::new(move |window, message| {
                sent.send((window.to_owned(), message.clone())).unwrap();
            })),
            ..Default::default()
        },
    );
    let caller = host
        .prepare_napplet("source", &source, ["intent"])
        .unwrap()
        .frame_id;
    let receiver = host
        .prepare_napplet("target", &target, ["intent"])
        .unwrap()
        .frame_id;
    assert!(host.accept_hello(caller));
    let request = normalize_intent_uri("napplet:note/open?event=abc%2B1", None).unwrap();
    let invoke = json!({"type":"intent.invoke","id":"original","request":request});
    let responses = host.handle_message(caller, &invoke);
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0].message["result"]["ok"], true);
    assert_eq!(
        handoffs.try_recv().unwrap(),
        ("source".into(), responses[0].message.clone())
    );
    let work = retained.try_recv().unwrap();
    assert_eq!(work.handler, target.catalog_id());
    assert_eq!(work.delivery.sender, source.catalog_id());
    assert!(
        host.deliver_intent(caller, &work.handler, &work.delivery)
            .is_none()
    );
    assert!(
        host.deliver_intent(caller, source.catalog_id(), &work.delivery)
            .is_none()
    );
    assert!(
        host.deliver_intent(receiver, &work.handler, &work.delivery)
            .is_none()
    );
    assert!(host.close_frame(caller));
    assert!(host.accept_hello(receiver));
    assert!(host.drain_deliveries().is_empty());

    let mut private = json!(work.delivery);
    private["sourceWindowId"] = json!("source");
    assert!(
        host.deliver_intent(receiver, &work.handler, &private)
            .is_none()
    );
    for (field, invalid) in [
        ("convention", "napplet:note/edit"),
        ("convention", "napplet:note/open?event=hidden"),
        ("convention", "http://invalid"),
        ("action", "edit"),
        ("archetype", "other"),
        ("sender", ""),
    ] {
        let mut malformed = json!(work.delivery);
        malformed[field] = json!(invalid);
        assert!(
            host.deliver_intent(receiver, &work.handler, &malformed)
                .is_none()
        );
    }

    assert!(handoffs.try_recv().is_err());
    let destination = host
        .deliver_intent(receiver, &work.handler, &work.delivery)
        .unwrap();
    assert_eq!(destination.frame_id, receiver);
    assert_eq!(
        destination.message,
        json!({
            "type":"intent.deliver",
            "delivery":{
                "sender":source.catalog_id(),"archetype":"note","action":"open",
                "convention":"napplet:note/open","payload":{"event":"abc+1"}
            }
        })
    );
    assert!(host.can_deliver(&destination));
    assert_eq!(
        handoffs.try_recv().unwrap(),
        ("target".into(), destination.message.clone())
    );
    let identity = OriginIdentity::from(&target).identity();
    host.runtime_mut().revoke(&identity, "intent:read");
    assert!(!host.can_deliver(&destination));
    assert!(
        host.deliver_intent(receiver, &work.handler, &work.delivery)
            .is_none()
    );
    assert!(host.close_frame(receiver));
    assert!(
        host.deliver_intent(receiver, &work.handler, &work.delivery)
            .is_none()
    );
    assert!(retained.try_recv().is_err());
    assert!(handoffs.try_recv().is_err());
}
