//! NAP-COUNT PR #69 at 9353a0c. Test hostile providers as well as native services.

use kehto_runtime::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

fn query() -> Value {
    json!({"type":"count.query","id":"q","filters":[{"kinds":[7],"#e":["a".repeat(64)]},{"kinds":[1,1111],"#q":["b".repeat(64)]}]})
}

#[derive(Clone, Default)]
struct Backend {
    reply: Option<Value>,
    context: Arc<Mutex<Option<ServiceRuntimeContext>>>,
}

impl Backend {
    fn endpoint(&self) -> ServiceEndpoint {
        self.context
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .endpoint("w")
            .unwrap()
    }
}

impl ServiceHandler for Backend {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("count", "1")
    }
    fn on_registered(&mut self, c: ServiceRuntimeContext) {
        *self.context.lock().unwrap() = Some(c);
    }
    fn handle_message(&mut self, _: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        assert_eq!(message["filters"], query()["filters"]);
        if let Some(reply) = &self.reply {
            send(json!({"type":"relay.event"}));
            send(reply.clone());
            send(json!({"type":"count.query.result","id":"q","ok":true,"count":999}));
        }
    }
}

fn host() -> Runtime {
    let mut runtime = Runtime::default();
    runtime.register_session(SessionEntry::new("w", "counter", "hash").with_domains(["count"]));
    runtime
}

#[test]
fn filters_are_checked_before_the_provider_or_fallback_can_run() {
    assert!(is_valid_count_filter(
        &json!({"ids":["a"],"authors":["b"],"since":0,"until":1,"limit":0,"#P":["c"],"kinds":[1]})
    ));
    assert!(is_valid_count_filter(&json!({})));
    let mut runtime = host();
    for filters in [
        json!([]),
        json!([null]),
        json!([{"since":-1}]),
        json!([{"kinds":[]}]),
        json!([{"kinds":["7"]}]),
        json!([{"authors":[1]}]),
        json!([{"search":["hello"]}]),
        json!([{"#tag":["p"]}]),
        json!([{"#e":[]}]),
    ] {
        let reply = runtime.handle_message(
            "w",
            &json!({"type":"count.query","id":"q","filters":filters}),
        );
        assert_eq!(reply[0].message["error"], "invalid-filter");
    }
    for options in [
        json!({"approximate":"yes"}),
        json!(false),
        json!({"hll":null}),
    ] {
        let mut message = query();
        message["options"] = options;
        assert_eq!(
            runtime.handle_message("w", &message)[0].message["error"],
            "invalid-filter"
        );
    }
    assert_eq!(
        runtime.handle_message("w", &query())[0].message["error"],
        "count-unavailable"
    );
}

#[test]
fn canonical_results_never_contain_events_unrequested_hll_or_an_undisclosed_estimate() {
    let mut runtime = host();
    for (fields, expected) in [
        (
            json!({"ok":true,"count":0,"events":[{"secret":true}],"error":"leak","hll":"aa".repeat(256)}),
            json!({"ok":true,"count":0}),
        ),
        (
            json!({"ok":true,"count":1.5}),
            json!({"ok":false,"error":"count-unavailable"}),
        ),
        (
            json!({"ok":true,"count":1,"approximate":"yes"}),
            json!({"ok":false,"error":"count-unavailable"}),
        ),
        (
            json!({"ok":true,"count":9,"approximate":true}),
            json!({"ok":false,"error":"exact-count-unavailable"}),
        ),
        (
            json!({"ok":false,"error":"timeout","reason":"too slow","count":20,"relays":["bad"]}),
            json!({"ok":false,"error":"timeout","reason":"too slow"}),
        ),
    ] {
        let mut response = fields;
        response["type"] = json!("count.query.result");
        response["id"] = json!("wrong-request");
        runtime.register_service(
            "count",
            Backend {
                reply: Some(response),
                ..Default::default()
            },
        );
        let got = runtime.handle_message("w", &query());
        assert_eq!(got.len(), 1);
        let mut expected = expected;
        expected["type"] = json!("count.query.result");
        expected["id"] = json!("q");
        assert_eq!(got[0].message, expected);
    }
}

#[test]
fn pending_results_are_bound_to_the_source_options_and_live_reader() {
    let mut runtime = host();
    let service = Backend::default();
    runtime.register_service("count", service.clone());
    let mut request = query();
    request["id"] = json!("q".repeat(257));
    assert_eq!(
        runtime.handle_message("w", &request)[0].message["error"],
        "too-expensive"
    );
    let mut request = query();
    request["options"] = json!({"approximate":true,"hll":true});
    assert!(runtime.handle_message("w", &request).is_empty());
    assert!(runtime.handle_message("w", &query()).is_empty());
    let endpoint = service.endpoint();
    let hll = "aa".repeat(256);
    let response = json!({"type":"count.query.result","id":"q","ok":true,"count":7,
        "approximate":true,"hll":hll,"events":[],"relays":[4,"https://invalid","wss://relay.example"]});
    assert!(endpoint.reply(response.clone()));
    assert!(endpoint.reply(response.clone()));
    let got = runtime.poll();
    assert_eq!(got.len(), 1);
    assert_eq!(
        got[0].message,
        json!({"type":"count.query.result","id":"q","ok":true,"count":7,
        "approximate":true,"hll":hll,"relays":["wss://relay.example"]})
    );
    runtime.handle_message("w", &request);
    let identity = Identity::new("counter", "hash");
    runtime.revoke(&identity, "relay:read");
    runtime.grant(&identity, "relay:read");
    assert!(!endpoint.reply(response.clone()));
    assert!(service.endpoint().reply(response));
    assert!(runtime.poll().is_empty());
}
