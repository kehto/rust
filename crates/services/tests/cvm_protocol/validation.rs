use super::*;

#[test]
fn options_reject_invalid_limits_and_do_not_clamp_a_host_maximum() {
    let mut config = CvmServiceOptions::new(Backend::default());
    config.concurrency.max_in_flight = 0;
    assert!(matches!(
        create_cvm_service(config),
        Err(CvmTransportError::InvalidRequest)
    ));
    let mut config = CvmServiceOptions::new(Backend::default());
    config.server_request_timeout_ms = 300001;
    assert!(matches!(
        create_cvm_service(config),
        Err(CvmTransportError::InvalidTimeout)
    ));
    let mut config = CvmServiceOptions::new(Backend::default());
    config.max_timeout_ms = 5000;
    let mut service = create_cvm_service(config).unwrap();
    let mut incoming = request(3, "ping");
    incoming["options"] = json!({"timeoutMs":6000});
    assert_eq!(
        handle(&mut service, "a", incoming.clone())[0]["error"],
        "timeout out of policy"
    );
    incoming["options"] = json!(false);
    assert_eq!(
        handle(&mut service, "a", incoming)[0]["error"],
        "invalid request"
    );
}

#[test]
fn closing_one_server_leaves_other_work_untouched() {
    let backend = Backend::default();
    let mut service = backend.service();
    assert!(handle(&mut service, "a", request(9, "wait")).is_empty());
    let mut unrelated = close();
    unrelated["server"]["pubkey"] = json!("a".repeat(64));
    assert_eq!(
        handle(&mut service, "a", unrelated),
        [json!({"type":"cvm.close.result","id":"c"})]
    );
    assert_eq!(service.in_flight("a"), 1);
    backend.log().allow = true;
    assert_eq!(drain(&mut service)[0].1["id"], "r9");
}

#[test]
fn registry_is_an_optional_local_service_and_missing_ids_never_reuse_an_old_id() {
    let backend = Backend::default();
    let mut service = backend.service();
    assert_eq!(
        handle(
            &mut service,
            "a",
            json!({"type":"cvm.registry.has","id":"r","selector":{"family":"absent"}})
        ),
        [json!({"type":"cvm.registry.has.result","id":"r","has":false})]
    );
    assert_eq!(
        handle(
            &mut service,
            "a",
            json!({"type":"cvm.discover","query":{"kinds":[]}})
        ),
        [json!({"type":"cvm.discover.result","id":"","servers":[]})]
    );
    assert!(backend.log().started.is_empty());
}

#[test]
fn registry_pins_must_be_named_and_inbound_batches_cannot_be_authorized() {
    let backend = Backend::default();
    let mut setup = CvmServiceOptions::new(backend.clone());
    setup.registry.push(CvmRegistryFamily {
        family: "weather".into(),
        server: CvmServerRef {
            pubkey: KEY.into(),
            relays: vec![],
        },
        tools: vec![CvmToolPin {
            name: String::new(),
            schema_hash: "a".repeat(64),
        }],
        description: None,
        categories: vec![],
    });
    assert!(matches!(
        create_cvm_service(setup),
        Err(CvmTransportError::InvalidRequest)
    ));
    let mut service = backend.service();
    let mut batch = request(1, "ping");
    batch["message"] = json!([batch["message"]]);
    assert_eq!(
        handle(&mut service, "a", batch)[0]["error"],
        "invalid message"
    );
    let mut denied = Vec::new();
    service.on_permission_denied("a", &json!({"type":"cvm.event"}), "denied", &mut |v| {
        denied.push(v)
    });
    assert!(denied.is_empty());
    assert!(backend.log().started.is_empty());
}

#[test]
fn web_traces_reset_request_ids_only_after_close() {
    let fixture: Value = serde_json::from_str(include_str!("web.json")).unwrap();
    let exchanges = fixture["requests"].as_array().unwrap();
    assert_eq!(exchanges.len(), 7);
    let mut service = Backend::default().service();
    for exchange in exchanges {
        let results = handle(&mut service, "a", exchange["message"].clone());
        assert_eq!(results.len(), 1);
        assert_eq!(results[0], exchange["reply"]);
    }
}
