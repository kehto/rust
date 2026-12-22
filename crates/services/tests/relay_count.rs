//! NAP-COUNT #69 at 9353a0c. A count must never carry events or an unrequested estimate.

use kehto_runtime::ServiceHandler;
use kehto_services::{
    CountRequest, CountResult, CountServiceOptions, CountTask, create_count_service,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, mpsc};

fn query(filters: Value) -> Value {
    json!({"type":"count.query","id":"c1","filters":filters})
}

fn send(service: &mut dyn ServiceHandler, msg: Value) -> Vec<Value> {
    let mut replies = vec![];
    service.handle_message("feed", &msg, &mut |m| replies.push(m));
    replies
}

fn drain(service: &mut dyn ServiceHandler) -> Vec<Value> {
    let mut replies = vec![];
    service.drain_messages(&mut |w, m| {
        assert_eq!(w, "feed");
        replies.push(m)
    });
    replies
}

#[test]
fn rejects_empty_or_invalid_lists_tags_and_options_before_counting() {
    let mut service = create_count_service(|_: &CountRequest<'_>| panic!("must not count"));
    assert_eq!(service.descriptor().name, "count");
    assert!(send(&mut service, json!({"type":"count.query.result"})).is_empty());
    for filters in [
        json!([]),
        json!([[]]),
        json!([null]),
        json!({"kinds":[1]}),
        json!([{"kinds":[]}]),
        json!([{"kinds":[1.5]}]),
        json!([{"ids":[]}]),
        json!([{"authors":[1]}]),
        json!([{"#p":[]}]),
        json!([{"#ab":["x"]}]),
        json!([{"#9":["x"]}]),
        json!([{"until":-1}]),
        json!([{"limit":false}]),
    ] {
        let reply = send(&mut service, query(filters));
        assert_eq!(reply[0]["error"], "invalid-filter");
    }
    for options in [
        json!([]),
        json!(false),
        json!({"hll":1}),
        json!({"approximate":"false"}),
    ] {
        let mut m = query(json!([{}]));
        m["options"] = options;
        assert_eq!(send(&mut service, m)[0]["error"], "invalid-filter");
    }
    let many = Value::Array(vec![json!({}); 17]);
    assert_eq!(send(&mut service, query(many))[0]["error"], "too-expensive");
}

#[test]
fn exact_zero_and_or_filters_pass_through_one_aggregated_count() {
    let mut service = create_count_service(|request: &CountRequest<'_>| {
        assert_eq!(request.window_id, "feed");
        assert!(request.signal.is_some());
        assert_eq!(request.filters.len(), 2);
        Ok(0_u64.into())
    });
    let filters = json!([{"kinds":[1],"authors":["a"],"since":0,"limit":1},{"#E":["x"],"until":1}]);
    assert_eq!(
        send(&mut service, query(filters)),
        [json!({"type":"count.query.result","id":"c1","ok":true,"count":0,"approximate":false})]
    );
}

#[test]
fn estimate_and_hll_are_separately_opt_in() {
    // All-zero NIP-45 registers are the empty-set sketch.
    let mut service = create_count_service(|_: &CountRequest<'_>| {
        Ok(CountTask::Ready(CountResult::Success {
            count: 0,
            approximate: true,
            hll: Some("00".repeat(256)),
            relays: vec!["wss://count.example".into()],
        }))
    });
    let mut m = query(json!([{"kinds":[3],"#p":["f".repeat(64)]}]));
    for options in [json!({}), json!({"hll":true})] {
        m["options"] = options;
        assert_eq!(
            send(&mut service, m.clone()),
            [
                json!({"type":"count.query.result","id":"c1","ok":false,"error":"exact-count-unavailable"})
            ]
        );
    }
    m["options"] = json!({"approximate":true});
    let answers = send(&mut service, m.clone());
    assert_eq!(answers[0]["approximate"], true);
    assert_eq!(answers[0]["relays"], json!(["wss://count.example"]));
    assert!(answers[0].get("hll").is_none());
    m["options"]["hll"] = json!(true);
    assert_eq!(send(&mut service, m.clone())[0]["hll"], "00".repeat(256));
    let mut invalid = create_count_service(|_: &CountRequest<'_>| {
        Ok(CountTask::Ready(CountResult::Success {
            count: 1,
            approximate: false,
            hll: Some("zz".repeat(256)),
            relays: vec![],
        }))
    });
    assert!(send(&mut invalid, m)[0].get("hll").is_none());
}

struct Plan(Vec<String>);

impl CountServiceOptions for Plan {
    fn plan_count(&mut self, req: &CountRequest<'_>) -> Result<Vec<String>, String> {
        assert!(req.relays.is_empty());
        assert!(req.signal.is_none());
        if self.0.is_empty() {
            return Err("no relay reachable".into());
        }
        Ok(self.0.clone())
    }
    fn count(&mut self, req: &CountRequest<'_>) -> Result<CountTask, String> {
        assert_eq!(req.relays, self.0);
        Ok((req.relays.len() as u64).into())
    }
    fn is_filter_supported(&self, filter: &Value, _: usize) -> Result<(), String> {
        if filter == &json!({}) {
            return Err("empty filters are too expensive".into());
        }
        Ok(())
    }
}

#[test]
fn legacy_uses_the_same_plan_and_warns_only_at_execution() {
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let capture = warnings.clone();
    let mut service = create_count_service(Plan(vec!["wss://count.example".into()]))
        .with_warning_sink(move |warning| capture.lock().unwrap().push(warning.to_owned()));
    assert_eq!(
        send(&mut service, query(json!([{}])))[0]["error"],
        "unsupported-filter"
    );
    assert!(warnings.lock().unwrap().is_empty());
    let m = query(json!([{"kinds":[7]}]));
    for _ in 0..2 {
        assert_eq!(send(&mut service, m.clone())[0]["count"], 1);
    }
    let warnings = warnings.lock().unwrap();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("FW-COUNT-LEGACY-001"));
    assert!(warnings[0].contains("RuntimeAdapter.permissions"));
    assert!(warnings[0].contains("once per service instance"));
    assert!(!warnings[0].contains("count.example"));
    assert_eq!(
        send(&mut create_count_service(Plan(vec![])), m)[0]["error"],
        "count-unavailable"
    );
}

#[test]
fn failures_exclude_success_fields_and_reject_empty_error_codes() {
    let m = query(json!([{}]));
    let mut failed = create_count_service(|_: &CountRequest<'_>| {
        Ok(CountTask::Ready(CountResult::Failure {
            error: String::new(),
            reason: None,
        }))
    });
    assert_eq!(
        send(&mut failed, m.clone()),
        [json!({"type":"count.query.result","id":"c1","ok":false,"error":"count-unavailable"})]
    );
    let mut failed = create_count_service(|_: &CountRequest<'_>| Err("relay refused".into()));
    assert_eq!(send(&mut failed, m)[0]["reason"], "relay refused");
}

#[test]
fn retires_async_work_on_replacement_revocation_or_unregistration() {
    let (outputs, observer) = mpsc::channel();
    let mut service = create_count_service(move |request: &CountRequest<'_>| {
        let (sender, receiver) = mpsc::channel();
        outputs
            .send((sender, request.signal.unwrap().clone()))
            .unwrap();
        Ok(CountTask::Pending(receiver))
    });
    let m = query(json!([{}]));
    assert!(send(&mut service, m.clone()).is_empty());
    let (old, signal) = observer.recv().unwrap();
    assert!(drain(&mut service).is_empty());
    send(&mut service, m.clone());
    assert!(signal.aborted());
    assert!(old.send(2_u64.into()).is_err());
    let (live, _) = observer.recv().unwrap();
    service.on_capability_revoked("feed", Some("relay:write"));
    live.send(3_u64.into()).unwrap();
    assert_eq!(drain(&mut service)[0]["count"], 3);
    for mode in 0..4 {
        send(&mut service, m.clone());
        let (tx, signal) = observer.recv().unwrap();
        tx.send(4_u64.into()).unwrap();
        match mode {
            0 => service.on_permission_revoked("feed"),
            1 => service.on_capability_revoked("feed", Some("relay:read")),
            2 => signal.cancel(),
            _ => service.on_unregistered(),
        }
        assert!(signal.aborted());
        assert!(drain(&mut service).is_empty());
    }
    send(&mut service, m.clone());
    drop(observer.recv().unwrap());
    assert_eq!(drain(&mut service)[0]["error"], "count-unavailable");
    let mut cancelled = create_count_service(|request: &CountRequest<'_>| {
        request.signal.unwrap().cancel();
        Ok(1_u64.into())
    });
    assert!(send(&mut cancelled, m).is_empty());
}

fn scoped(action: kehto_runtime::PermissionRuleAction, relays: &[&str]) -> Value {
    use kehto_runtime::{
        PermissionAdapter, PermissionCategory, PermissionPolicyOptions, PermissionRuleAction,
        RuntimeAdapter, RuntimePermissions, SessionEntry, create_runtime,
    };
    let mut runtime = create_runtime(RuntimeAdapter {
        permissions: Some(
            RuntimePermissions::new(PermissionAdapter {
                default_decision: Some(Box::new(move |_, requirements| {
                    if requirements
                        .iter()
                        .any(|r| r.category == PermissionCategory::Network)
                    {
                        action
                    } else {
                        PermissionRuleAction::Allow
                    }
                })),
                policy: PermissionPolicyOptions {
                    max_requirements: Some(2),
                    ..Default::default()
                },
                ..Default::default()
            })
            .unwrap(),
        ),
        ..Default::default()
    });
    runtime.register_session(
        SessionEntry::new("feed", "chat", "a".repeat(64))
            .with_manifest_key(format!("nip5d:35129:{}:chat", "b".repeat(64)))
            .with_domains(["count"]),
    );
    let backend = Plan(relays.iter().map(|s| s.to_string()).collect());
    runtime.register_service(
        "count",
        create_count_service(backend).with_warning_sink(|_| panic!("scoped count must not warn")),
    );
    let responses = runtime.handle_message("feed", &query(json!([{"kinds":[7]}])));
    assert_eq!(responses.len(), 1);
    responses[0].message.clone()
}

#[test]
fn scoped_counts_approve_distinct_origins_and_keep_network_errors_separate() {
    use kehto_runtime::PermissionRuleAction::{Allow, Ask, Deny};
    let hosts = ["wss://a.example", "wss://b.example"];
    assert_eq!(
        scoped(Allow, &["wss://a.example", "wss://a.example/path"])["count"],
        2
    );
    assert_eq!(scoped(Allow, &hosts)["error"], "too-expensive");
    assert_eq!(
        scoped(Allow, &["ws://user:pw@a.example"])["reason"],
        "invalid relay destination"
    );
    assert_eq!(scoped(Deny, &hosts[..1])["error"], "policy-denied");
    assert_eq!(scoped(Ask, &hosts[..1])["reason"], "approval unavailable");
}

#[test]
fn runtime_replies_only_to_the_registration_that_requested_the_count() {
    use kehto_runtime::{Runtime, SessionEntry};
    let (outputs, observer) = mpsc::channel();
    let mut runtime = Runtime::default();
    let session = || SessionEntry::new("feed", "chat", "a".repeat(64)).with_domains(["count"]);
    runtime.register_session(session());
    runtime.register_service(
        "count",
        create_count_service(move |_: &CountRequest<'_>| {
            let (sender, receiver) = mpsc::channel();
            outputs.send(sender).unwrap();
            Ok(CountTask::Pending(receiver))
        }),
    );
    let m = query(json!([{"kinds":[1]}]));
    assert!(runtime.handle_message("feed", &m).is_empty());
    observer.recv().unwrap().send(3_u64.into()).unwrap();
    let replies = runtime.poll();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].message["count"], 3);
    assert!(runtime.handle_message("feed", &m).is_empty());
    observer.recv().unwrap().send(4_u64.into()).unwrap();
    runtime.register_session(session());
    assert!(runtime.poll().is_empty());
}

#[test]
fn asynchronous_provider_completion_wakes_the_runtime_even_when_provider_drops() {
    use kehto_runtime::{Runtime, RuntimeAdapter, SessionEntry};
    let (wake, woken) = mpsc::channel();
    let mut runtime = Runtime::new(RuntimeAdapter {
        on_deliveries_pending: Some(Arc::new(move || wake.send(()).unwrap())),
        ..Default::default()
    });
    let (outputs, observer) = mpsc::channel();
    runtime.register_service(
        "count",
        create_count_service(move |request: &CountRequest<'_>| {
            let (sender, task) = request.pending();
            outputs.send(sender).unwrap();
            Ok(task)
        }),
    );
    runtime.register_session(
        SessionEntry::new("feed", "reader", "a".repeat(64)).with_domains(["count"]),
    );
    let msg = query(json!([{"kinds":[1]}]));
    assert!(runtime.handle_message("feed", &msg).is_empty());
    let sender = observer.try_recv().unwrap();
    sender.send(8_u64.into()).unwrap();
    assert!(woken.try_recv().is_ok());
    assert_eq!(runtime.poll()[0].message["count"], 8);
    woken.try_iter().for_each(drop);
    runtime.handle_message("feed", &msg);
    drop(observer.try_recv().unwrap());
    assert!(woken.try_recv().is_ok());
    assert_eq!(runtime.poll()[0].message["error"], "count-unavailable");
}
