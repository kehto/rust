//! Golden replies from the built kehto/web modules. Regenerate with relay_web.mjs.

use kehto_runtime::{
    ApprovalSignal, RelaySubscriptionHandle, ServiceHandler, is_relay_planning_service_handler,
};
use kehto_services::{
    CacheServiceOptions, CoordinatedRelayOptions, CountRequest, RelayCallback, RelayDelivery,
    RelayPoolServiceOptions, create_coordinated_relay, create_count_service,
    create_relay_pool_service,
};
use serde_json::{Value, json};

struct Pool(Value);

impl RelayPoolServiceOptions for Pool {
    fn subscribe(
        &mut self,
        _: &[Value],
        callback: RelayCallback,
        _: &[String],
        _: bool,
    ) -> Result<RelaySubscriptionHandle, String> {
        callback(RelayDelivery::event(self.0["event"].clone()));
        callback(RelayDelivery::Eose);
        Ok(RelaySubscriptionHandle::new(|| {}))
    }
    fn publish_to_relays(&mut self, urls: &[String], event: &Value) -> Result<(), String> {
        assert_eq!(json!(urls), json!([self.0["urls"]["inbox"]]));
        assert_eq!(event, &self.0["event"]);
        Ok(())
    }
    fn select_relay_tier(&mut self, _: &[Value]) -> Vec<String> {
        vec![self.0["urls"]["relay"].as_str().unwrap().into(); 2]
    }
    fn select_publish_relay_tier(&mut self) -> Vec<String> {
        vec![self.0["urls"]["inbox"].as_str().unwrap().into()]
    }
    fn is_available(&self) -> bool {
        true
    }
}

struct Offline;
impl CacheServiceOptions for Offline {
    fn query(&mut self, _: &[Value]) -> Result<Vec<Value>, String> {
        panic!("cache unavailable")
    }
    fn store(&mut self, _: &Value) -> Result<(), String> {
        panic!("cache unavailable")
    }
    fn is_available(&self) -> bool {
        false
    }
}

fn replay_direct(mut service: impl ServiceHandler, vectors: &Value) {
    for case in vectors.as_array().unwrap() {
        let request = &case["request"];
        let mut replies = vec![];
        service.handle_message("feed", request, &mut |v| replies.push(v));
        assert_eq!(json!(replies), case["replies"], "{}", request["type"]);
    }
}

fn replay_approved(mut service: impl ServiceHandler, vectors: &Value) {
    assert!(is_relay_planning_service_handler(&mut service));
    for case in vectors.as_array().unwrap() {
        let request = &case["request"];
        let mut replies = vec![];
        let mut send = |v| replies.push(v);
        if let Some(expected) = case.get("plan") {
            let planner = service
                .relay_planner()
                .expect("web fixture includes a relay plan");
            let plan = planner.plan_relay_operation("feed", request).unwrap();
            assert_eq!(json!(plan), *expected, "{}", request["type"]);
            planner.execute_relay_operation(
                "feed",
                request,
                &plan,
                &ApprovalSignal::default(),
                &mut send,
            );
        } else {
            assert_eq!(request["type"], "relay.close");
            service.handle_message("feed", request, &mut send);
        }
        assert_eq!(json!(replies), case["replies"], "{}", request["type"]);
    }
}

#[test]
fn approved_relay_execution_matches_web_handlers_without_replanning() {
    let tape: Value = serde_json::from_str(include_str!("relay_web.json")).unwrap();
    replay_approved(
        create_relay_pool_service(Pool(tape.clone())),
        &tape["relay"],
    );
    replay_approved(
        create_coordinated_relay(CoordinatedRelayOptions::new(Pool(tape.clone()), Offline)),
        &tape["coordinated"],
    );
}

#[test]
fn web_plans_hints_eose_publish_and_count_match() {
    let tape: Value = serde_json::from_str(include_str!("relay_web.json")).unwrap();
    replay_direct(
        create_relay_pool_service(Pool(tape.clone())),
        &tape["relay"],
    );
    replay_direct(
        create_coordinated_relay(CoordinatedRelayOptions::new(Pool(tape.clone()), Offline)),
        &tape["coordinated"],
    );
    let mut count =
        create_count_service(|r: &CountRequest<'_>| Ok((r.filters.len() as u64).into()));
    assert!(!is_relay_planning_service_handler(&mut count));
    replay_direct(count, &tape["count"]);
}

impl kehto_services::OutboxRelayPool for Pool {
    fn subscribe(
        &mut self,
        filters: &[Value],
        urls: &[String],
        callback: RelayCallback,
        _: kehto_services::OutboxRelayOrigin,
        _: &[String],
    ) -> Result<RelaySubscriptionHandle, String> {
        RelayPoolServiceOptions::subscribe(self, filters, callback, urls, false)
    }
    fn publish(
        &mut self,
        event: &Value,
        _: &[String],
    ) -> Result<Option<std::collections::BTreeMap<String, bool>>, String> {
        assert_eq!(*event, self.0["event"]);
        Ok(None)
    }
    fn is_available(&self) -> bool {
        true
    }
}

#[test]
fn web_outbox_reads_resolutions_and_publish_match_the_scoped_rust_runtime() {
    use kehto_runtime::{
        PermissionAdapter, PermissionRuleAction, RuntimeAdapter, RuntimePermissions, SessionEntry,
        create_runtime,
    };
    use kehto_services::{
        OutboxServiceOptions, RelayListEntry, RelayPoolOutboxRouterOptions, create_outbox_service,
        create_relay_pool_outbox_router,
    };
    let tape: Value = serde_json::from_str(include_str!("relay_web.json")).unwrap();
    let event = tape["event"].clone();
    let key = event["pubkey"].as_str().unwrap().to_owned();
    let url = |name: &str| tape["urls"][name].as_str().unwrap().to_owned();
    let list = RelayListEntry {
        read: vec![url("inbox")],
        write: vec![url("relay")],
    };
    let author = key.clone();
    let mut options = RelayPoolOutboxRouterOptions::new(
        Pool(tape.clone()),
        move |_| Ok([(author.clone(), list.clone())].into()),
        vec![url("fallback")],
    );
    options.get_signer_pubkey = Some(Box::new(move || Ok(key.clone())));
    options.sign_event = Some(Box::new(move |_| Ok(event.clone())));
    let router = create_relay_pool_outbox_router(options);
    let mut runtime = create_runtime(RuntimeAdapter {
        permissions: Some(
            RuntimePermissions::new(PermissionAdapter {
                default_decision: Some(Box::new(|_, _| PermissionRuleAction::Allow)),
                ..Default::default()
            })
            .unwrap(),
        ),
        ..Default::default()
    });
    runtime.register_session(
        SessionEntry::new("feed", "reader", "a".repeat(64))
            .with_manifest_key(format!("nip5d:35129:{}:reader", "b".repeat(64)))
            .with_domains(["outbox"]),
    );
    runtime.register_service(
        "outbox",
        create_outbox_service(OutboxServiceOptions::new(router))
            .with_warning_sink(|_| panic!("scoped outbox service emitted legacy warning")),
    );
    for case in tape["outbox"].as_array().unwrap() {
        let replies: Vec<_> = runtime
            .handle_message("feed", &case["request"])
            .into_iter()
            .map(|d| d.message)
            .collect();
        assert_eq!(
            json!(replies),
            case["replies"],
            "{}",
            case["request"]["type"]
        );
    }
}
