//! NAP-RELAY #2 at 9f30b35. The deterministic provider and publication vectors
//! come from kehto/web cce65053 packages/runtime/src/runtime.test.ts.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use kehto_runtime::{
    RelayEncryption, RelayHandler, RelayOperationPlan, RelayOptions, RelayPlanningServiceHandler,
    RelaySigner, ServiceDescriptor, ServiceHandler,
};
use serde_json::{Value, json};

const WINDOW: &str = "win-test-pe";

fn encrypted() -> Value {
    json!({
        "type":"relay.publishEncrypted", "id":"pe1", "recipient":"a".repeat(64),
        "event":{"kind":4, "content":"hello", "tags":[], "created_at":123}
    })
}

fn plain() -> Value {
    json!({
        "type":"relay.publish", "id":"pe1",
        "event":{"kind":1, "content":"hello", "tags":[], "created_at":123}
    })
}

enum Provider {
    Working,
    Reject,
    Empty,
    Unchanged,
    SigningError,
    NoId,
    Changed,
}

impl RelaySigner for Provider {
    fn can_encrypt(&self, _: &str, _: RelayEncryption) -> bool {
        true
    }

    fn encrypt(
        &mut self,
        window: &str,
        recipient: &str,
        scheme: RelayEncryption,
        plaintext: &str,
    ) -> Result<String, String> {
        assert_eq!(window, WINDOW);
        assert_eq!(recipient, "a".repeat(64));
        match self {
            Self::Reject => Err("provider details".into()),
            Self::Empty => Ok(String::new()),
            Self::Unchanged => Ok(plaintext.into()),
            _ => Ok(format!("{}:{plaintext}", scheme.as_str().to_uppercase())),
        }
    }

    fn sign_event(&mut self, window: &str, template: &Value) -> Result<Value, String> {
        assert_eq!(window, WINDOW);
        match self {
            Self::SigningError => return Err("provider details".into()),
            Self::NoId => return Ok(Value::Null),
            Self::Reject | Self::Empty | Self::Unchanged => {
                panic!("signed after encryption failed")
            }
            _ => {}
        }
        let mut signed = template.clone();
        signed["id"] = json!("evt-id");
        signed["sig"] = json!("c".repeat(128));
        if matches!(self, Self::Changed) {
            signed["content"] = json!("hello");
        }
        Ok(signed)
    }
}

struct SignOnly;

impl RelaySigner for SignOnly {
    fn sign_event(&mut self, _: &str, _: &Value) -> Result<Value, String> {
        panic!("no plaintext fallback")
    }
}

struct MissingEncryptor;

impl RelaySigner for MissingEncryptor {
    fn can_encrypt(&self, _: &str, _: RelayEncryption) -> bool {
        true
    }
    fn sign_event(&mut self, _: &str, _: &Value) -> Result<Value, String> {
        panic!("no plaintext fallback")
    }
}

#[derive(Default)]
struct Publisher {
    signals: Vec<kehto_runtime::ApprovalSignal>,
    executed: Vec<(String, Value)>,
    responses: Vec<Value>,
    unwind: bool,
}

impl ServiceHandler for Publisher {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("relay", "1")
    }

    fn relay_planner(&mut self) -> Option<&mut dyn RelayPlanningServiceHandler> {
        Some(self)
    }

    fn handle_message(&mut self, _: &str, _: &Value, _: &mut dyn FnMut(Value)) {
        panic!("bypassed planning")
    }
}

impl RelayPlanningServiceHandler for Publisher {
    fn plan_relay_operation(
        &mut self,
        _: &str,
        message: &Value,
    ) -> Result<RelayOperationPlan, String> {
        Ok(RelayOperationPlan {
            operation: message["type"].as_str().unwrap().into(),
            relay_urls: Vec::new(),
            local_only: true,
        })
    }

    fn execute_relay_operation(
        &mut self,
        window: &str,
        message: &Value,
        plan: &RelayOperationPlan,
        signal: &kehto_runtime::ApprovalSignal,
        send: &mut dyn FnMut(Value),
    ) {
        assert!(!signal.aborted());
        self.signals.push(signal.clone());
        assert_eq!(window, WINDOW);
        self.executed
            .push((plan.operation.clone(), message.clone()));
        for response in &self.responses {
            send(response.clone());
        }
        if self.unwind {
            panic!("private provider failure")
        }
    }
}

fn options() -> RelayOptions {
    RelayOptions {
        now: Box::new(|| 123),
        signer: Some(Box::new(Provider::Working)),
        ..Default::default()
    }
}

fn dispatch(handler: &mut RelayHandler, service: &mut Publisher, message: &Value) -> Vec<Value> {
    let mut replies = Vec::new();
    handler.handle_message(WINDOW, message, Some(service), &mut |m| replies.push(m));
    replies
}

fn receive(handler: &mut RelayHandler, window: &str, response: &Value) -> Vec<Value> {
    let mut replies = Vec::new();
    handler.receive(window, response, None, &mut |m| replies.push(m));
    replies
}

fn accepted() -> Value {
    json!({"type":"relay.publish.result", "id":"pe1", "ok":true})
}

#[test]
fn signed_ciphertext_goes_to_the_service_and_the_original_request_gets_one_reply() {
    for (scheme, content) in [
        (None, "NIP44:hello"),
        (Some("nip44"), "NIP44:hello"),
        (Some("nip04"), "NIP04:hello"),
    ] {
        let mut message = encrypted();
        if let Some(scheme) = scheme {
            message["encryption"] = json!(scheme);
        }
        let mut handler = RelayHandler::new(options());
        let mut publisher = Publisher {
            responses: vec![
                json!({"type":"relay.event","id":"pe1"}),
                json!({"type":"relay.publish.result","id":"wrong","ok":false}),
                accepted(),
                accepted(),
            ],
            ..Default::default()
        };
        let mut event = message["event"].clone();
        event["content"] = json!(content);
        event["id"] = json!("evt-id");
        event["sig"] = json!("c".repeat(128));
        assert_eq!(
            dispatch(&mut handler, &mut publisher, &message),
            [
                json!({"type":"relay.publishEncrypted.result","id":"pe1","ok":true,
                "eventId":"evt-id","event":event})
            ]
        );
        assert_eq!(
            publisher.executed,
            [(
                "publishEncrypted".into(),
                json!({"type":"relay.publish","id":"pe1","event":event})
            )]
        );
        assert_eq!(message["event"]["content"], "hello");
        assert!(handler.get_buffered_events().is_empty());
    }
}

#[test]
fn malformed_templates_and_unsupported_recipients_are_refused_before_execution() {
    let mut handler = RelayHandler::new(options());
    let mut publisher = Publisher::default();
    for (key, value, reason) in [
        ("recipient", Value::Null, "missing recipient"),
        ("recipient", json!("bad"), "invalid recipient"),
        ("recipient", json!("z".repeat(64)), "invalid recipient"),
        ("event", json!([]), "invalid event template"),
        (
            "encryption",
            json!("pgp"),
            "unsupported encryption scheme: pgp",
        ),
        (
            "encryption",
            json!(false),
            "unsupported encryption scheme: invalid",
        ),
    ] {
        let mut message = encrypted();
        message[key] = value;
        assert_eq!(
            dispatch(&mut handler, &mut publisher, &message),
            [json!({"type":"relay.publishEncrypted.result","id":"pe1","ok":false,"error":reason})]
        );
    }
    assert!(publisher.executed.is_empty());
}

#[test]
fn private_failures_are_bounded_and_no_signer_can_downgrade_to_plaintext() {
    type Case = (Option<Box<dyn RelaySigner>>, &'static str);
    let cases: [Case; 9] = [
        (None, "no signer configured"),
        (Some(Box::new(SignOnly)), "encryption unavailable: nip44"),
        (Some(Box::new(MissingEncryptor)), "encryption failed"),
        (Some(Box::new(Provider::Reject)), "encryption failed"),
        (Some(Box::new(Provider::Empty)), "encryption failed"),
        (Some(Box::new(Provider::Unchanged)), "encryption failed"),
        (
            Some(Box::new(Provider::SigningError)),
            "event signing failed",
        ),
        (Some(Box::new(Provider::NoId)), "signEvent returned null"),
        (Some(Box::new(Provider::Changed)), "encryption failed"),
    ];
    let mut publisher = Publisher::default();
    for (signer, reason) in cases {
        let mut handler = RelayHandler::new(RelayOptions {
            signer,
            ..options()
        });
        let result = dispatch(&mut handler, &mut publisher, &encrypted());
        assert_eq!(result[0]["error"], reason);
        assert_eq!(result[0]["ok"], false);
    }
    let mut handler = RelayHandler::new(RelayOptions {
        signer: Some(Box::new(Provider::NoId)),
        ..options()
    });
    let result = dispatch(&mut handler, &mut publisher, &plain());
    assert_eq!(result[0]["error"], "signEvent returned no event");
    assert!(publisher.executed.is_empty());
}

#[test]
fn deferred_acknowledgements_belong_to_one_window_and_commit_replay_once() {
    let mut handler = RelayHandler::new(options());
    let mut publisher = Publisher::default();
    let plan = handler
        .begin_relay_plan(WINDOW, &encrypted(), &mut |_| unreachable!())
        .unwrap();
    assert_eq!(
        dispatch(&mut handler, &mut publisher, &plain())[0]["error"],
        "publish already pending"
    );
    drop(plan);
    assert!(dispatch(&mut handler, &mut publisher, &plain()).is_empty());
    assert_eq!(
        dispatch(&mut handler, &mut publisher, &encrypted())[0]["error"],
        "publish already pending"
    );
    assert!(receive(&mut handler, "other", &accepted()).is_empty());
    let result = receive(&mut handler, WINDOW, &accepted());
    assert_eq!(result[0]["event"], publisher.executed[0].1["event"]);
    assert!(receive(&mut handler, WINDOW, &accepted()).is_empty());
    handler.reset_service();
    assert_eq!(
        dispatch(&mut handler, &mut publisher, &plain())[0]["error"],
        "duplicate: already processed"
    );
    assert_eq!(publisher.executed.len(), 1);
}

#[test]
fn legacy_publish_results_warn_once_and_only_for_live_requests() {
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let output = warnings.clone();
    let mut handler = RelayHandler::new(RelayOptions {
        warn: Box::new(move |message| output.lock().unwrap().push(message)),
        ..options()
    });
    let mut publisher = Publisher::default();
    let error = json!({"type":"relay.publish.error","id":"pe1","message":"offline"});
    assert!(receive(&mut handler, WINDOW, &error).is_empty());
    assert!(dispatch(&mut handler, &mut publisher, &plain()).is_empty());
    let denied = json!({"type":"relay.publish.result","id":"pe1","ok":false,"error":"denied"});
    assert_eq!(receive(&mut handler, WINDOW, &denied)[0]["error"], "denied");
    assert!(warnings.lock().unwrap().is_empty());
    assert!(dispatch(&mut handler, &mut publisher, &plain()).is_empty());
    assert_eq!(receive(&mut handler, WINDOW, &error)[0]["error"], "offline");
    assert!(dispatch(&mut handler, &mut publisher, &plain()).is_empty());
    let legacy = json!({"type":"relay.publish.result","id":"pe1","accepted":true});
    assert_eq!(receive(&mut handler, WINDOW, &legacy)[0]["ok"], true);
    let warnings = warnings.lock().unwrap();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("KEHTO_COMPAT_RELAY_PUBLISH_RESULT"));
    assert!(warnings[0].contains("ok and error"));
    assert!(warnings[0].contains("once per relay handler"));
}

#[test]
fn timeout_replacement_and_document_retirement_release_only_pending_reservations() {
    let now = Arc::new(AtomicU64::new(123));
    let clock = now.clone();
    let mut handler = RelayHandler::new(RelayOptions {
        now: Box::new(move || clock.load(Ordering::Acquire)),
        ..options()
    });
    let mut publisher = Publisher::default();
    assert!(dispatch(&mut handler, &mut publisher, &plain()).is_empty());
    assert!(!publisher.signals[0].aborted());
    now.store(138, Ordering::Release);
    assert_eq!(
        handler.poll(Some(&mut publisher)),
        [(
            WINDOW.into(),
            json!({"type":"relay.publish.result","id":"pe1","ok":false,"error":"relay service unavailable"})
        )]
    );
    assert!(receive(&mut handler, WINDOW, &accepted()).is_empty());
    assert!(dispatch(&mut handler, &mut publisher, &plain()).is_empty());
    handler.reset_service();
    assert!(receive(&mut handler, WINDOW, &accepted()).is_empty());
    assert!(dispatch(&mut handler, &mut publisher, &plain()).is_empty());
    handler.destroy_window(WINDOW);
    assert!(receive(&mut handler, WINDOW, &accepted()).is_empty());
    assert!(dispatch(&mut handler, &mut publisher, &plain()).is_empty());
    assert_eq!(receive(&mut handler, WINDOW, &accepted())[0]["ok"], true);
    assert_eq!(publisher.executed.len(), 4);
    assert!(publisher.signals.iter().all(|signal| signal.aborted()));
}

#[test]
fn write_revocation_correlates_encrypted_results_and_suppresses_stale_acks() {
    let mut handler = RelayHandler::new(options());
    let mut publisher = Publisher::default();
    let mut request = encrypted();
    request["id"] = json!("pe2");
    assert!(dispatch(&mut handler, &mut publisher, &plain()).is_empty());
    assert!(dispatch(&mut handler, &mut publisher, &request).is_empty());
    assert!(handler.revoke_relay_publishes("other").is_empty());
    assert!(publisher.signals.iter().all(|signal| !signal.aborted()));
    assert_eq!(
        handler.revoke_relay_publishes(WINDOW),
        [
            json!({"type":"relay.publish.result","id":"pe1","ok":false,"error":"denied: relay:write"}),
            json!({"type":"relay.publishEncrypted.result","id":"pe2","ok":false,"error":"denied: relay:write"}),
        ]
    );
    assert!(publisher.signals.iter().all(|signal| signal.aborted()));
    assert!(handler.revoke_relay_publishes(WINDOW).is_empty());
    assert!(receive(&mut handler, WINDOW, &accepted()).is_empty());
    assert!(dispatch(&mut handler, &mut publisher, &plain()).is_empty());
    assert_eq!(receive(&mut handler, WINDOW, &accepted())[0]["ok"], true);
}

#[test]
fn a_panicking_publisher_releases_its_reservation_without_double_replying() {
    let mut handler = RelayHandler::new(options());
    let mut publisher = Publisher {
        unwind: true,
        ..Default::default()
    };
    assert_eq!(
        dispatch(&mut handler, &mut publisher, &plain()),
        [
            json!({"type":"relay.publish.result","id":"pe1","ok":false,"error":"relay service unavailable"})
        ]
    );
    publisher.responses.push(accepted());
    let responses = dispatch(&mut handler, &mut publisher, &plain());
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0]["ok"], true);
    assert_eq!(
        dispatch(&mut handler, &mut publisher, &plain())[0]["error"],
        "duplicate: already processed"
    );
}
