//! Registry results cross-checked against the built kehto/web cce65053 service.
use kehto_runtime::ServiceHandler;
use kehto_services::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const HASH: &str = "c042f92e9ab085590656cea78e2628d44ffed49ea8da90aa32e208155fedd84e";
fn server() -> Value {
    json!({"pubkey":"60517f64548279854ee9a122531e4d1a413e3dc956e2d0a450217420623ca688","relays":["wss://relay.example"]})
}
fn weather() -> Value {
    json!({"name":"get_weather","inputSchema":{"properties":{"location":{"type":"string"}},"required":["location"]},"outputSchema":{"properties":{"temperature":{"type":"number"}},"required":["temperature"]}})
}
fn family() -> CvmRegistryFamily {
    serde_json::from_value(json!({"family":"weather","server":server(),"tools":[{"name":"get_weather","schemaHash":HASH}],"categories":["local"]})).unwrap()
}

#[derive(Clone)]
struct Registry {
    response: Value,
    messages: Arc<Mutex<Vec<Value>>>,
}

impl CvmTransport for Registry {
    async fn discover(
        &self,
        _: &CvmDiscoverQuery,
        _: &CvmTransportExecution,
    ) -> CvmResult<Vec<CvmServer>> {
        unreachable!()
    }
    async fn request(
        &self,
        s: &CvmServerRef,
        m: &Value,
        _: &CvmRequestOptions,
        _: &CvmTransportExecution,
    ) -> CvmResult<Value> {
        assert_eq!(json!(s), server());
        let mut messages = self.messages.lock().unwrap();
        assert!(
            m["id"]
                .as_str()
                .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
        );
        assert!(messages.iter().all(|other| m["id"] != other["id"]));
        messages.push(m.clone());
        let mut result = json!({"jsonrpc":"2.0","id":m["id"]});
        match m["method"].as_str().unwrap() {
            "tools/list" => result["result"] = self.response.clone(),
            "tools/call" if m["params"]["arguments"]["location"] == "error" => {
                result["error"] = json!({"code":-32000,"message":"location unavailable"})
            }
            "tools/call" => result["result"] = json!({"content":[]}),
            _ => unreachable!(),
        }
        Ok(result)
    }
    async fn publish(
        &self,
        _: &CvmServerRef,
        _: &Value,
        _: &CvmRequestOptions,
        _: &CvmTransportExecution,
    ) -> CvmResult<()> {
        unreachable!()
    }
    async fn cancel(
        &self,
        _: &CvmServerRef,
        _: CvmRequestHandle,
        _: &Value,
        _: &CvmRequestOptions,
        _: &CvmTransportExecution,
    ) -> CvmResult<bool> {
        unreachable!()
    }
    fn close(&self, _: &CvmServerRef, _: CvmSessionId) -> CvmResult<()> {
        Ok(())
    }
}

fn service(tools: Value, families: Vec<CvmRegistryFamily>) -> (Registry, CvmService<Registry>) {
    let provider = Registry {
        response: tools,
        messages: Arc::default(),
    };
    let mut setup = CvmServiceOptions::new(provider.clone());
    setup.registry = families;
    (provider, create_cvm_service(setup).unwrap())
}
fn send(service: &mut CvmService<Registry>, operation: &str, mut params: Value) -> Value {
    params["type"] = json!(format!("cvm.registry.{operation}"));
    params["id"] = json!("r");
    let mut out = Vec::new();
    service.handle_message("a", &params, &mut |v| out.push(v));
    assert_eq!(out.len(), 1);
    let response = out.remove(0);
    assert_eq!(response["type"], format!("cvm.registry.{operation}.result"));
    assert_eq!(response["id"], "r");
    response
}

#[test]
fn web_registry_vectors_and_hash_precedence() {
    let (provider, mut service) = service(json!({"tools":[weather()]}), vec![family()]);
    let hash = json!({"schemaHash":HASH,"family":"another-host-name"});
    let selector = json!({"selector":hash});
    assert_eq!(
        send(&mut service, "has", selector.clone()),
        json!({"type":"cvm.registry.has.result","id":"r","has":true})
    );
    let mut tool = weather();
    tool["schemaHash"] = json!(HASH);
    let entry = json!({"family":"weather","schemaHashes":[HASH],"selected":server(),"providers":[server()],"tools":[tool]});
    assert_eq!(
        send(&mut service, "describe", selector.clone())["entry"],
        entry
    );
    assert_eq!(
        send(&mut service, "list", json!({"query":hash}))["entries"],
        json!([entry])
    );
    assert_eq!(
        send(
            &mut service,
            "call",
            json!({"selector":hash,"tool":"get_weather","args":{"location":"Budapest"},"options":{"cache":"no-store","server":server()}})
        ),
        json!({"type":"cvm.registry.call.result","id":"r","result":{"content":[]}})
    );
    let msg = provider.messages.lock().unwrap().last().unwrap().clone();
    assert_eq!(msg["method"], "tools/call");
    assert_eq!(
        msg["params"],
        json!({"name":"get_weather","arguments":{"location":"Budapest"}})
    );
    assert_eq!(
        send(
            &mut service,
            "call",
            json!({"selector":hash,"tool":"get_weather","args":{"location":"error"}})
        )["error"],
        "location unavailable"
    );
    assert_eq!(
        send(
            &mut service,
            "call",
            json!({"selector":hash,"tool":"different"})
        )["error"],
        "schema mismatch"
    );
    assert_eq!(
        provider.messages.lock().unwrap().last().unwrap()["method"],
        "tools/list"
    );
}

#[test]
fn registry_filters_pin_providers_and_require_the_full_tool_set() {
    let mut alias = family();
    alias.family = "climate".into();
    alias.description = Some("Forecast".into());
    let mut missing = family();
    missing.family = "unknown".into();
    missing.tools.push(CvmToolPin {
        name: "not_present".into(),
        schema_hash: "f".repeat(64),
    });
    let mut empty = family();
    empty.tools.clear();
    let (provider, mut service) = service(
        json!({"tools":[weather()]}),
        vec![family(), alias, missing, empty],
    );
    assert_eq!(
        send(&mut service, "list", json!({}))["entries"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(provider.messages.lock().unwrap().len(), 1);
    assert_eq!(
        send(
            &mut service,
            "list",
            json!({"query":{"category":"local","search":"FORECAST","limit":1}})
        )["entries"][0]["family"],
        "climate"
    );
    assert_eq!(
        send(&mut service, "list", json!({"query":{"category":"other"}}))["entries"],
        json!([])
    );
    let before = provider.messages.lock().unwrap().len();
    let pin =
        json!({"selector":{"family":"weather"},"options":{"server":{"pubkey":"f".repeat(64)}}});
    assert_eq!(send(&mut service, "has", pin.clone())["has"], false);
    assert_eq!(
        send(&mut service, "describe", pin)["error"],
        "provider unavailable"
    );
    assert_eq!(provider.messages.lock().unwrap().len(), before);
    assert_eq!(
        send(
            &mut service,
            "describe",
            json!({"selector":{"family":"unknown"}})
        )["error"],
        "family not found"
    );
    assert_eq!(
        send(
            &mut service,
            "describe",
            json!({"selector":{"schemaHash":"f".repeat(64)}})
        )["error"],
        "schema mismatch"
    );
    assert_eq!(
        send(
            &mut service,
            "call",
            json!({"selector":{"family":"weather"},"tool":"get_weather"})
        )["result"],
        json!({"content":[]})
    );
    assert_eq!(
        provider.messages.lock().unwrap().last().unwrap()["params"]["arguments"],
        json!({})
    );
}

#[test]
fn malformed_selectors_and_cache_choices_are_rejected_before_publication() {
    let (provider, mut service) = service(json!({"tools":[weather()]}), vec![family()]);
    for selector in [
        json!({}),
        json!([]),
        json!({"schemaHash":"x"}),
        json!({"family":"  "}),
        json!({"family":true}),
    ] {
        assert_eq!(
            send(&mut service, "has", json!({"selector":selector}))["error"],
            "invalid request"
        );
    }
    for query in [
        json!({"limit":0}),
        json!({"category":false}),
        json!({"search":null}),
    ] {
        assert_eq!(
            send(&mut service, "list", json!({"query":query}))["error"],
            "invalid request"
        );
    }
    let params = json!({"selector":{"family":"weather"}});
    assert_eq!(
        send(&mut service, "call", params.clone())["error"],
        "invalid request"
    );
    assert_eq!(
        send(
            &mut service,
            "call",
            json!({"selector":{"family":"weather"},"tool":"get_weather","args":[]})
        )["error"],
        "invalid request"
    );
    assert_eq!(
        send(
            &mut service,
            "has",
            json!({"selector":{"family":"weather"},"options":{"cache":"unsafe"}})
        )["error"],
        "cache policy denied"
    );
    assert!(provider.messages.lock().unwrap().is_empty());
    let mut config = CvmServiceOptions::new(provider);
    let mut malformed = family();
    malformed.tools[0].schema_hash = "wrong".into();
    config.registry = vec![malformed];
    assert!(matches!(
        create_cvm_service(config),
        Err(CvmTransportError::InvalidRequest)
    ));
}

#[test]
fn no_registry_and_unverified_or_incomplete_inventories_do_not_claim_a_match() {
    let selector = json!({"selector":{"family":"weather"}});
    let (_, mut unsupported) = service(json!({}), vec![]);
    assert_eq!(
        send(&mut unsupported, "has", selector.clone())["has"],
        false
    );
    assert_eq!(
        send(&mut unsupported, "list", json!({}))["error"],
        "unsupported method"
    );
    let mut forged = weather();
    forged["_meta"]["io.contextvm/common-schema"]["schemaHash"] = json!("a".repeat(64));
    let mut annotated = weather();
    annotated["description"] = json!("weather tool");
    for (reply, error) in [
        (json!({"tools":[forged]}), "schema mismatch"),
        (json!({"tools":[annotated,weather()]}), "schema mismatch"),
        (
            json!({"tools":[weather()],"nextCursor":"2"}),
            "provider unavailable",
        ),
        (json!({"tools":vec![weather();257]}), "schema mismatch"),
    ] {
        let (_, mut svc) = service(reply, vec![family()]);
        assert_eq!(send(&mut svc, "has", selector.clone())["has"], false);
        assert_eq!(send(&mut svc, "describe", selector.clone())["error"], error);
    }
}

#[test]
fn registry_service_replays_the_built_web_package() {
    let fixture: Value = serde_json::from_str(include_str!("cvm_protocol/web.json")).unwrap();
    let registry = serde_json::from_value(fixture["registry"].clone()).unwrap();
    let (_, mut service) = service(json!({"tools":[weather()]}), registry);
    let exchanges = fixture["operations"].as_array().unwrap();
    assert_eq!(exchanges.len(), 5);
    for exchange in exchanges {
        let mut results = vec![];
        service.handle_message("a", &exchange["message"], &mut |m| results.push(m));
        assert_eq!(results.len(), 1);
        assert_eq!(results[0], exchange["reply"]);
    }
}
