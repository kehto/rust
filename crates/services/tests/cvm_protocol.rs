//! NAP-CVM #31 at 28cf1bd and the service traces from kehto/web cce65053.
use kehto_runtime::ServiceHandler;
use kehto_services::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const KEY: &str = "60517f64548279854ee9a122531e4d1a413e3dc956e2d0a450217420623ca688";

#[derive(Default)]
struct Log {
    started: Vec<(Value, CvmTransportExecution, u64)>,
    published: Vec<Value>,
    cancelled: Vec<CvmRequestHandle>,
    closed: Vec<CvmSessionId>,
    disposed: usize,
    elapsed: u64,
    allow: bool,
    reject_cancel: bool,
}

#[derive(Clone, Default)]
struct Backend(Arc<Mutex<Log>>);
impl Backend {
    fn log(&self) -> std::sync::MutexGuard<'_, Log> {
        self.0.lock().unwrap()
    }
    fn service(&self) -> CvmService<Backend> {
        let now = Instant::now();
        let clock = self.clone();
        let mut config = CvmServiceOptions::new(self.clone())
            .with_clock(move || now + Duration::from_millis(clock.log().elapsed));
        config.concurrency = CvmConcurrencyOptions {
            max_in_flight: 1,
            max_queued: 1,
        };
        create_cvm_service(config).unwrap()
    }
}

impl CvmTransport for Backend {
    async fn discover(
        &self,
        q: &CvmDiscoverQuery,
        ctx: &CvmTransportExecution,
    ) -> CvmResult<Vec<CvmServer>> {
        assert!(!ctx.emit(json!({"jsonrpc":"2.0","method":"ping"})));
        let server = CvmServer {
            server: CvmServerRef {
                pubkey: KEY.into(),
                relays: q.relays.clone(),
            },
            name: None,
            description: None,
            capabilities: Some(vec!["tools".into()]),
            payment_required: None,
        };
        Ok(vec![server.clone(), server])
    }
    async fn request(
        &self,
        _: &CvmServerRef,
        m: &Value,
        opts: &CvmRequestOptions,
        ctx: &CvmTransportExecution,
    ) -> CvmResult<Value> {
        self.log()
            .started
            .push((m.clone(), ctx.clone(), opts.timeout_ms));
        match m["method"].as_str().unwrap() {
            "wait" => {
                std::future::poll_fn(|_| {
                    if self.log().allow {
                        std::task::Poll::Ready(())
                    } else {
                        std::task::Poll::Pending
                    }
                })
                .await
            }
            "paid" => {
                return Ok(
                    json!({"jsonrpc":"2.0","id":m["id"],"error":{"code":-32042,"message":"pay"}}),
                );
            }
            "gate" => {
                assert!(
                    !ctx.emit(json!({"jsonrpc":"2.0","method":"notifications/payment_required"}))
                );
                return std::future::pending().await;
            }
            "late" => self.log().elapsed += 30_000,
            "unmatched" => return Ok(json!({"jsonrpc":"2.0","id":"other","result":{}})),
            "failed" => {
                return Ok(
                    json!({"jsonrpc":"2.0","id":m["id"],"error":{"code":-32602,"message":"bad params"}}),
                );
            }
            _ => {}
        }
        Ok(json!({"jsonrpc":"2.0","id":m["id"],"result":{"content":[]}}))
    }
    async fn publish(
        &self,
        _: &CvmServerRef,
        m: &Value,
        _: &CvmRequestOptions,
        _: &CvmTransportExecution,
    ) -> CvmResult<()> {
        self.log().published.push(m.clone());
        Ok(())
    }
    async fn cancel(
        &self,
        _: &CvmServerRef,
        handle: CvmRequestHandle,
        _: &Value,
        _: &CvmRequestOptions,
        _: &CvmTransportExecution,
    ) -> CvmResult<bool> {
        if self.log().reject_cancel {
            return Err(CvmTransportError::PolicyDenied);
        }
        self.log().cancelled.push(handle);
        Ok(true)
    }
    fn close(&self, _: &CvmServerRef, session: CvmSessionId) -> CvmResult<()> {
        self.log().closed.push(session);
        Ok(())
    }
    fn dispose(&self) {
        self.log().disposed += 1;
    }
}

fn request(id: u64, method: &str) -> Value {
    json!({"type":"cvm.request","id":format!("r{id}"),"server":{"pubkey":KEY},
        "message":{"jsonrpc":"2.0","method":method,"id":id}})
}
fn close() -> Value {
    json!({"type":"cvm.close","id":"c","server":{"pubkey":KEY}})
}
fn cancel(id: Value) -> Value {
    json!({"type":"cvm.request","id":"cancel","server":{"pubkey":KEY},
        "message":{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id}}})
}
fn handle(s: &mut CvmService<Backend>, window: &str, msg: Value) -> Vec<Value> {
    let mut replies = vec![];
    s.handle_message(window, &msg, &mut |m| replies.push(m));
    replies
}
fn drain(s: &mut CvmService<Backend>) -> Vec<(String, Value)> {
    let mut replies = vec![];
    s.drain_messages(&mut |w, m| replies.push((w.into(), m)));
    replies
}

#[test]
fn web_request_notification_and_response_shapes() {
    let backend = Backend::default();
    let mut service = backend.service();
    assert_eq!(service.descriptor().name, "cvm");
    assert_eq!(service.in_flight("a"), 0);
    assert_eq!(service.queued("a"), 0);
    assert!(handle(&mut service, "a", json!({"type":"cvm.event"})).is_empty());
    assert!(handle(&mut service, "a", json!({"type":"cvm.request.result"})).is_empty());
    assert!(handle(&mut service, "a", json!({})).is_empty());
    let msg = request(7, "tools/call");
    let expected = json!({"type":"cvm.request.result","id":"r7","message":{"jsonrpc":"2.0","id":7,"result":{"content":[]}}});
    assert_eq!(handle(&mut service, "a", msg.clone()), [expected]);
    assert_eq!(
        handle(&mut service, "a", msg.clone())[0],
        json!({"type":"cvm.request.result","id":"r7","error":"invalid message"})
    );
    let mut string_id = msg.clone();
    string_id["message"]["id"] = json!("7");
    assert_eq!(
        handle(&mut service, "a", string_id)[0]["message"]["id"],
        "7"
    );
    let mut float_id = msg;
    float_id["message"]["id"] = json!(7.0);
    assert_eq!(
        handle(&mut service, "a", float_id)[0]["error"],
        "invalid message"
    );
    let mut notification = request(8, "unused");
    notification["message"] = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
    assert_eq!(
        handle(&mut service, "a", notification.clone()),
        [json!({"type":"cvm.request.result","id":"r8"})]
    );
    assert_eq!(backend.log().published[0], notification["message"]);
    let failed = handle(&mut service, "a", request(9, "failed")).remove(0);
    assert_eq!(failed["message"]["error"]["code"], -32602);
    assert!(failed.get("error").is_none());
    assert_eq!(
        handle(&mut service, "a", request(10, "unmatched"))[0]["error"],
        "invalid message"
    );
}

#[test]
fn server_events_only_reach_the_open_session_and_responses_expire() {
    let backend = Backend::default();
    let mut service = backend.service();
    for window in ["a", "b"] {
        handle(&mut service, window, request(1, "ping"));
    }
    let ctx = backend.log().started[0].1.clone();
    assert_ne!(ctx.session, backend.log().started[1].1.session);
    let ping = json!({"jsonrpc":"2.0","method":"ping","id":"srv-7"});
    assert!(ctx.emit(ping.clone()));
    assert!(ctx.emit(ping.clone()));
    assert!(!ctx.emit(json!({"jsonrpc":"2.0","id":99,"result":{}})));
    assert!(!ctx.emit(json!({"jsonrpc":"2.0","method":"notifications/progress"})));
    assert!(ctx.emit(json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"})));
    let out = drain(&mut service);
    assert_eq!(out.len(), 2);
    assert!(drain(&mut service).is_empty());
    assert_eq!(
        out[0],
        (
            "a".into(),
            json!({"type":"cvm.event","server":{"pubkey":KEY},"message":ping})
        )
    );
    let mut answer = request(2, "unused");
    answer["message"] = json!({"jsonrpc":"2.0","id":"srv-7","result":{}});
    assert_eq!(
        handle(&mut service, "b", answer.clone())[0]["error"],
        "invalid message"
    );
    assert_eq!(
        handle(&mut service, "a", answer.clone()),
        [json!({"type":"cvm.request.result","id":"r2"})]
    );
    assert_eq!(backend.log().published, [answer["message"].clone()]);
    assert_eq!(
        handle(&mut service, "a", answer.clone())[0]["error"],
        "invalid message"
    );
    assert!(ctx.emit(ping.clone()));
    drain(&mut service);
    backend.log().elapsed = 30_000;
    assert_eq!(
        handle(&mut service, "a", answer)[0]["error"],
        "invalid message"
    );
    service.on_window_destroyed("a");
    handle(&mut service, "a", request(1, "ping"));
    assert!(!ctx.emit(ping));
    assert_ne!(ctx.session, backend.log().started[2].1.session);
}

#[test]
fn slots_queues_and_closes_are_isolated_per_endpoint() {
    let backend = Backend::default();
    let mut service = backend.service();
    for w in ["a", "b"] {
        assert!(handle(&mut service, w, request(1, "wait")).is_empty());
        assert!(handle(&mut service, w, request(2, "wait")).is_empty());
        assert_eq!(
            handle(&mut service, w, request(3, "ping"))[0]["error"],
            "policy denied"
        );
        assert_eq!((service.in_flight(w), service.queued(w)), (1, 1));
    }
    let ctx = backend.log().started[0].1.clone();
    assert_eq!(
        handle(&mut service, "a", close()),
        [
            json!({"type":"cvm.request.result","id":"r1","error":"session closed"}),
            json!({"type":"cvm.request.result","id":"r2","error":"session closed"}),
            json!({"type":"cvm.close.result","id":"c"}),
        ]
    );
    assert_eq!(
        handle(&mut service, "a", close()),
        [json!({"type":"cvm.close.result","id":"c"})]
    );
    assert_eq!(ctx.check(), Err(CvmTransportError::SessionClosed));
    assert_eq!(backend.log().closed, [ctx.session.unwrap()]);
    backend.log().allow = true;
    let out = drain(&mut service);
    assert_eq!(
        out.iter()
            .map(|(w, m)| (w.as_str(), m["id"].as_str().unwrap()))
            .collect::<Vec<_>>(),
        [("b", "r1"), ("b", "r2")]
    );
    service.on_capability_revoked("b", Some("theme:read"));
    assert_eq!(backend.log().closed.len(), 1);
    service.on_capability_revoked("b", Some("cvm:call"));
    assert_eq!(backend.log().closed.len(), 2);
    service.dispose();
    service.dispose();
    assert_eq!(backend.log().disposed, 1);
    assert_eq!(
        handle(&mut service, "a", close())[0]["error"],
        "session closed"
    );
}

#[test]
fn cancellation_bypasses_admission_and_preserves_ownership() {
    let backend = Backend::default();
    let mut service = backend.service();
    handle(&mut service, "a", request(1, "wait"));
    handle(&mut service, "a", request(2, "wait"));
    assert_eq!(
        handle(&mut service, "b", cancel(json!(1)))[0]["error"],
        "invalid message"
    );
    assert_eq!(
        handle(&mut service, "a", cancel(Value::Null))[0]["error"],
        "invalid message"
    );
    let ack = json!({"type":"cvm.request.result","id":"cancel"});
    assert_eq!(
        handle(&mut service, "a", cancel(json!(2))),
        [
            json!({"type":"cvm.request.result","id":"r2","error":"session closed"}),
            ack.clone()
        ]
    );
    assert!(backend.log().cancelled.is_empty());
    backend.log().reject_cancel = true;
    assert_eq!(
        handle(&mut service, "a", cancel(json!(1)))[0]["error"],
        "policy denied"
    );
    assert_eq!(service.in_flight("a"), 1);
    backend.log().reject_cancel = false;
    assert_eq!(
        handle(&mut service, "a", cancel(json!(1))),
        [
            json!({"type":"cvm.request.result","id":"r1","error":"session closed"}),
            ack.clone()
        ]
    );
    assert_eq!(handle(&mut service, "a", cancel(json!(1))), [ack]);
    let log = backend.log();
    assert_eq!(log.cancelled, [log.started[0].1.handle]);
}

#[test]
fn the_deadline_includes_queue_time_and_all_stages() {
    let backend = Backend::default();
    let mut service = backend.service();
    let mut long = request(1, "wait");
    long["options"] = json!({"timeoutMs":120000});
    handle(&mut service, "a", long);
    handle(&mut service, "a", request(2, "wait"));
    backend.log().elapsed = 45_000;
    assert_eq!(
        drain(&mut service),
        [(
            "a".into(),
            json!({"type":"cvm.request.result","id":"r2","error":"relay timeout"})
        )]
    );
    assert_eq!(backend.log().started.len(), 1);
    handle(&mut service, "a", request(3, "ping"));
    backend.log().elapsed += 200;
    backend.log().allow = true;
    let answers = drain(&mut service);
    assert_eq!(answers.len(), 2);
    assert_eq!(answers[0].1["message"]["id"], 1);
    assert_eq!(backend.log().started[1].2, 29_800);
    backend.log().allow = false;
    handle(&mut service, "a", request(4, "wait"));
    let ctx = backend.log().started.last().unwrap().1.clone();
    backend.log().elapsed += 30_000;
    assert_eq!(ctx.check(), Err(CvmTransportError::RelayTimeout));
    assert_eq!(drain(&mut service)[0].1["error"], "relay timeout");
    backend.log().allow = true;
    assert!(drain(&mut service).is_empty());
    assert_eq!(
        handle(&mut service, "a", request(5, "late"))[0]["error"],
        "relay timeout"
    );
}

#[test]
fn payment_control_never_becomes_an_application_reply() {
    let backend = Backend::default();
    let mut service = backend.service();
    for (i, payment) in ["deny", "allow", "prompt"].iter().enumerate() {
        let mut msg = request(i as u64, "paid");
        msg["options"] = json!({"payment":payment});
        let answer = handle(&mut service, "a", msg).remove(0);
        assert!(answer.get("message").is_none());
        assert_eq!(
            answer["error"],
            if *payment == "prompt" {
                "payment required"
            } else {
                "payment denied"
            }
        );
    }
    assert_eq!(
        handle(&mut service, "a", request(4, "gate"))[0]["error"],
        "payment required"
    );
    assert!(drain(&mut service).is_empty());
    assert_eq!(
        handle(
            &mut service,
            "a",
            request(5, "notifications/payment_required")
        )[0]["error"],
        "policy denied"
    );
}

#[test]
fn validate_before_network_access_and_limit_discovery() {
    let backend = Backend::default();
    let mut service = backend.service();
    let mut incoming = request(7, "ping");
    for invalid in [
        json!({"pubkey":"wrong"}),
        json!({"pubkey":KEY,"relays":["https://example.com"]}),
        json!({"pubkey":KEY,"relays":["::"]}),
        json!({"pubkey":KEY,"relays":vec!["wss://a";33]}),
    ] {
        incoming["server"] = invalid;
        assert_eq!(
            handle(&mut service, "a", incoming.clone())[0]["error"],
            "invalid request"
        );
        handle(&mut service, "a", close());
    }
    for timeout in [json!(0), json!(300001), json!(null), json!(0.1)] {
        let mut msg = request(2, "ping");
        msg["options"] = json!({"timeoutMs":timeout});
        assert_eq!(
            handle(&mut service, "a", msg)[0]["error"],
            "invalid timeout"
        );
    }
    assert!(backend.log().started.is_empty());
    let discover = json!({"type":"cvm.discover","id":"d"});
    assert_eq!(
        handle(&mut service, "a", discover.clone())[0]["servers"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    for query in [
        json!({"search":null}),
        json!({"search":"x".repeat(257)}),
        json!({"limit":0}),
        json!({"relays":vec!["wss://relay";33]}),
        json!({"kinds":[-1]}),
    ] {
        assert_eq!(
            handle(
                &mut service,
                "a",
                json!({"type":"cvm.discover","id":"d","query":query})
            )[0]["error"],
            "invalid request"
        );
    }
    let mut msg = discover;
    msg["query"] = json!({"kinds":[]});
    assert_eq!(
        handle(&mut service, "a", msg.clone())[0]["servers"],
        json!([])
    );
    msg["query"] = json!({"relays":["wss://EXAMPLE.COM:443","wss://example.com/"],"limit":1});
    assert_eq!(
        handle(&mut service, "a", msg)[0]["servers"],
        json!([{"pubkey":KEY,"relays":["wss://example.com"],"capabilities":["tools"]}])
    );
    let mut denied = Vec::new();
    service.on_permission_denied("a", &request(5, "ping"), "blocked", &mut |m| denied.push(m));
    assert_eq!(
        denied,
        [json!({"type":"cvm.request.result","id":"r5","error":"policy denied"})]
    );
}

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

#[path = "cvm_protocol/runtime.rs"]
mod runtime;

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
