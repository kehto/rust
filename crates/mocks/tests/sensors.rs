//! Browser-independent transcripts and contract tests for the three sensor mocks.
use kehto_mocks::{
    MockOptions, MockService, coarsen_position, create_mock_capture_service,
    create_mock_location_service, create_mock_motion_service, create_mock_nap_environment,
    motion_sample_at, select_capture_mime_type,
};
use kehto_runtime::{Runtime, ServiceHandler, SessionEntry};
use serde_json::{Value, json};

fn control(service: &mut MockService, step: &Value) -> Value {
    let args = &step["args"];
    let window = || args[0].as_str().unwrap();
    match step["method"].as_str().unwrap() {
        "emitSample" => return json!(service.motion_emit_sample()),
        "setFocus" => service.motion_set_focus(args[0].as_str()),
        "advance" => return service.location_advance().unwrap(),
        "setVisible" => service.location_set_visible(window(), args[1].as_bool().unwrap()),
        "advanceBy" => {
            service.mock.advance_by(args[0].as_u64().unwrap());
        }
        "revoke" if service.descriptor().name == "location" => service.location_revoke(window()),
        "revoke" => service.motion_revoke(window()),
        "onWindowDestroyed" => service.on_window_destroyed(window()),
        "onCapabilityRevoked" => service.on_capability_revoked(window(), args[1].as_str()),
        "expire" => service.capture_expire(window()),
        "userStop" => service.capture_user_stop(window()),
        "userDiscard" => service.capture_user_discard(window()),
        "loseDevice" => service.capture_lose_device(window()),
        other => panic!("unexpected web control {other}"),
    }
    Value::Null
}

#[test]
fn web_reference_sequences_match_every_delivery_and_control() {
    let traces: Vec<Value> = serde_json::from_str(include_str!("web/sensors.json")).unwrap();
    for trace in traces {
        let domain = trace["domain"].as_str().unwrap();
        let options = MockOptions::default()
            .with_domains([domain])
            .with_override(domain, trace["options"].clone());
        let env = create_mock_nap_environment(options);
        let mut service = env.get(domain).unwrap().clone();
        let mut cursor = 0;
        for (index, step) in trace["steps"].as_array().unwrap().iter().enumerate() {
            if let Some(window) = step["windowId"].as_str() {
                service.dispatch(window, &step["message"]);
            } else {
                assert_eq!(
                    control(&mut service, step),
                    step["result"],
                    "{domain} control {index}"
                );
            }
            let sent = service.mock.sent();
            assert_eq!(
                json!(sent[cursor..]),
                step["deliveries"],
                "{domain} step {index} {step}"
            );
            cursor = sent.len();
        }
    }
}

fn capture_with(info: Value) -> MockService {
    create_mock_capture_service(
        MockOptions::default().with_override("capture", json!({"info":info})),
    )
}

fn start() -> Value {
    json!({"type":"capture.start","id":"start","request":{"source":"microphone"}})
}

fn operation(op: &str) -> Value {
    json!({"type":format!("capture.{op}"),"id":op,"captureId":"capture-1"})
}

#[test]
fn codec_matching_unquotes_preserves_value_case_and_validates_the_whole_list() {
    let formats = [
        "unsupported",
        r#"audio/mp4;profile=" A;B ";codecs="opus,pcm""#,
    ];
    let select = |wanted: &[&str]| select_capture_mime_type(&formats, wanted);
    assert_eq!(select(&[]), Ok(Some(formats[1])));
    assert_eq!(
        select(&[r#"AuDIO/mp4; codecs="opus, pcm" ;PROFILE = " A\;B ""#]),
        Ok(Some(formats[1]))
    );
    for mismatch in [
        "audio/mp4;codecs=pcm,opus",
        "audio/mp4;codecs=OPUS,pcm",
        "audio/mp4;profile=A",
    ] {
        assert_eq!(select(&[mismatch]), Ok(None), "{mismatch}");
    }
    for invalid in [
        "audio/",
        "audio/ webm",
        "audio/webm;a",
        "audio/mp4;a=\"ab\ncd\"",
        "audio/mp4;a=\"ab",
        "audio/mp4;a=\"oops\\",
        "audio/mp4;a",
        "audio/mp4;a=b c",
        "audio/mp4;codecs=opus,",
        "audio/mp4;x=1;X=2",
        "audio/mp4;a=\"b\"c",
    ] {
        assert_eq!(
            select(&["audio/mp4", invalid]),
            Err("malformed MIME type"),
            "{invalid:?}"
        );
    }
}

#[test]
fn capture_limits_commit_once_at_the_deadline_and_release_the_slot_at_expiry() {
    for limits in [
        json!({"maxDurationMs":2,"retentionMs":10,"mimeTypes":["audio/mp4"]}),
        json!({"maxBytes":16,"retentionMs":10}),
    ] {
        let svc = capture_with(limits);
        let start_reply = svc.dispatch("a", &start());
        let info = &start_reply[0]["session"];
        assert!(svc.mock.advance_by(1).is_empty());
        let notifications = svc.mock.advance_by(3);
        assert_eq!(notifications.len(), 1);
        assert_eq!(
            notifications[0].message,
            json!({"type":"capture.changed","event":{"captureId":"capture-1","state":"completed"}})
        );
        svc.capture_lose_device("capture-1");
        svc.capture_user_stop("capture-1");
        let stopped = svc.dispatch("a", &operation("stop"));
        assert_eq!(stopped.len(), 1);
        let artifact = &stopped[0]["artifact"];
        assert_eq!(artifact["truncated"], true);
        assert_eq!(artifact["reason"], "limit");
        assert_eq!(artifact["durationMs"], 2);
        assert_eq!(artifact["size"], 16);
        assert_eq!(artifact["mimeType"], info["mimeType"]);
        assert_eq!(artifact["data"].as_array().unwrap().len(), 16);
        assert!(svc.mock.advance_by(7).is_empty());
        assert_eq!(svc.dispatch("a", &start())[0]["error"]["code"], "busy");
        assert!(svc.mock.advance_by(1).is_empty());
        assert_eq!(
            svc.dispatch("a", &start())[0]["session"]["captureId"],
            "capture-2"
        );
    }
}

#[test]
fn a_too_small_artifact_fails_the_waiting_operation_without_partial_bytes() {
    let svc = capture_with(json!({"maxBytes":4}));
    svc.dispatch("owner", &start());
    let replies = svc.dispatch("owner", &operation("stop"));
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0]["event"]["state"], "failed");
    assert_eq!(replies[1]["error"], json!({"code":"quota-exceeded"}));
    assert!(replies[1].get("artifact").is_none());
    assert_eq!(
        svc.dispatch("owner", &operation("stop"))[0]["error"]["code"],
        "invalid-state"
    );
}

#[test]
fn prompt_budget_survives_window_teardown_and_replenishes() {
    let mut svc = create_mock_capture_service(
        MockOptions::default().with_override("capture", json!({"consent":"deny"})),
    );
    for _ in 0..20 {
        assert_eq!(
            svc.dispatch("owner", &start())[0]["error"]["code"],
            "user-cancelled"
        );
        svc.on_window_destroyed("owner");
    }
    assert_eq!(
        svc.dispatch("owner", &start())[0]["error"]["code"],
        "policy-denied"
    );
    assert_eq!(
        svc.dispatch("other", &start())[0]["error"]["code"],
        "user-cancelled"
    );
    svc.mock.advance_by(60_000);
    assert_eq!(
        svc.dispatch("owner", &start())[0]["error"]["code"],
        "user-cancelled"
    );
}

#[test]
fn the_manifest_reserves_one_capture_but_only_its_endpoint_can_control_it() {
    let mut runtime = Runtime::default();
    let service = capture_with(json!({}));
    runtime.register_service("capture", service.clone());
    let entry = |window: &str| {
        SessionEntry::new(window, "feed", "artifact")
            .with_domains(["capture"])
            .with_manifest_key("manifest:feed")
    };
    let a = runtime.register_session(entry("a"));
    let b = runtime.register_session(entry("b"));
    let started = runtime.handle_bound_message(&a, &start());
    assert_eq!(started[0].message["session"]["captureId"], "capture-1");
    assert_eq!(
        runtime.handle_bound_message(&b, &start())[0].message["error"]["code"],
        "busy"
    );
    assert_eq!(
        runtime.handle_bound_message(&b, &operation("stop"))[0].message["error"]["code"],
        "capture-not-found"
    );
    let new = runtime.register_session(entry("a"));
    assert!(
        runtime
            .handle_bound_message(&a, &operation("status"))
            .is_empty()
    );
    assert_eq!(
        runtime.handle_bound_message(&new, &operation("status"))[0].message["error"]["code"],
        "capture-not-found"
    );
    assert_eq!(
        runtime.handle_bound_message(&b, &start())[0].message["session"]["captureId"],
        "capture-2"
    );
}

#[test]
fn higher_latitudes_need_a_wider_grid_and_protected_fields_are_never_copied() {
    let fix = json!({"latitude":85.103,"longitude":15.123,"timestamp":123,"heading":12,"speed":3.1,"precise":true});
    let coarse = coarsen_position(&fix);
    let mut nearby = fix.clone();
    nearby["longitude"] = json!(coarse["longitude"].as_f64().unwrap() + 0.04);
    assert_eq!(coarsen_position(&nearby), coarse);
    assert_eq!(coarse["timestamp"], 123);
    assert_eq!(coarse["precise"], false);
    assert!(coarse["heading"].is_null() && coarse["speed"].is_null());
    assert_eq!(coarsen_position(&coarse), coarse);
}

#[test]
fn simulation_controls_cannot_change_another_domain_or_revive_destroyed_grants() {
    let mut svc = create_mock_motion_service(MockOptions::default());
    let initial = svc.mock.state();
    svc.location_revoke("a");
    svc.location_set_visible("a", false);
    assert_eq!(svc.location_advance(), None);
    svc.capture_user_stop("unknown");
    svc.capture_user_discard("unknown");
    svc.capture_expire("unknown");
    assert_eq!(svc.mock.state(), initial);
    svc.dispatch("a", &json!({"type":"motion.subscribe","frequency":0}));
    svc.dispatch("a", &json!({"type":"motion.permission","id":"p"}));
    svc.on_window_destroyed("a");
    svc.motion_revoke("a");
    assert!(!svc.motion_emit_sample());
    let location = create_mock_location_service(MockOptions::default());
    assert!(!location.motion_emit_sample());
    location.motion_set_focus(Some("a"));
    location.motion_revoke("a");
    assert!(location.mock.state().get("focusedWindow").is_none());
}

#[test]
fn autoplay_follows_grant_focus_and_unsubscribe_with_no_rate_drift() {
    let svc = create_mock_motion_service(
        MockOptions::default().with_override("motion", json!({"autoplay":true})),
    );
    svc.dispatch("a", &json!({"type":"motion.subscribe"}));
    svc.dispatch("a", &json!({"type":"motion.permission","id":"p"}));
    let samples = svc.mock.advance_by(1000);
    assert_eq!(samples.len(), 60);
    assert_eq!(
        samples[59].message["orientation"],
        motion_sample_at(59, 0, 16.7, false)["orientation"]
    );
    svc.motion_set_focus(None);
    assert!(svc.mock.advance_by(1000).is_empty());
    svc.motion_set_focus(Some("a"));
    assert_eq!(svc.mock.advance_by(50).len(), 3);
    svc.dispatch("a", &json!({"type":"motion.unsubscribe"}));
    assert!(svc.mock.advance_by(1000).is_empty());
    svc.mock.reset();
    assert!(svc.mock.sent().is_empty());
    assert_eq!(svc.mock.state()["sampleIndex"], 0);
}

#[test]
fn visibility_change_arms_or_cancels_the_simulated_location_clock() {
    let svc = create_mock_location_service(MockOptions {
        latency_ms: 20,
        ..MockOptions::default().with_override("location", json!({"autoplay":true}))
    });
    svc.location_set_visible("a", false);
    svc.dispatch("a", &json!({"type":"location.subscribe"}));
    svc.dispatch("a", &json!({"type":"location.permission","id":"p"}));
    assert_eq!(svc.mock.sent().len(), 2);
    assert_eq!(svc.mock.advance_by(1000).len(), 1);
    svc.location_set_visible("a", true);
    assert_eq!(
        svc.mock.advance_by(1000)[0].message["type"],
        "location.position"
    );
    svc.location_revoke("a");
    assert!(svc.mock.advance_by(1000).is_empty());
}

#[test]
fn queued_fixes_recheck_visibility_and_precision_at_delivery() {
    let mut svc = create_mock_location_service(MockOptions {
        latency_ms: 25,
        ..Default::default()
    });
    // Destruction is harmless even when a session never opted in.
    svc.on_window_destroyed("a");
    svc.dispatch("a", &json!({"type":"location.unsubscribe"}));
    assert!(svc.mock.state()["windows"].get("a").is_none());
    let grant = json!({"type":"location.permission","precise":true,"id":"grant"});
    let current = json!({"type":"location.current","id":"fix"});
    svc.dispatch("a", &grant);
    svc.mock.advance_by(25);
    svc.dispatch("a", &current);
    let allowed = svc.mock.advance_by(25);
    assert_eq!(allowed[0].message["position"]["precise"], true);
    svc.dispatch("a", &current);
    svc.location_set_visible("a", false);
    let hidden = svc.mock.advance_by(25);
    assert_eq!(
        hidden[0].message,
        json!({"type":"location.current.result","id":"fix","error":"inactive"})
    );
    svc.location_set_visible("a", true);
    svc.dispatch("a", &current);
    svc.location_revoke("a");
    let revoked = svc.mock.advance_by(25);
    assert_eq!(
        revoked[0].message,
        json!({"type":"location.current.result","id":"fix","error":"denied"})
    );
    svc.dispatch("a", &grant);
    svc.mock.advance_by(25);
    svc.dispatch("a", &current);
    svc.location_revoke("a");
    svc.dispatch("a", &json!({"type":"location.permission","id":"coarse"}));
    let limited = svc.mock.advance_by(25);
    assert_eq!(limited[0].message["position"]["precise"], false);
    assert!(limited[0].message["position"]["speed"].is_null());
}

#[test]
fn delayed_artifact_replies_cannot_survive_discard_or_retention_expiry() {
    for discard in [true, false] {
        let options = MockOptions {
            latency_ms: 20,
            ..MockOptions::default().with_override("capture", json!({"info":{"retentionMs":10}}))
        };
        let svc = create_mock_capture_service(options);
        svc.dispatch("a", &start());
        assert_eq!(
            svc.mock.advance_by(20)[0].message["session"]["captureId"],
            "capture-1"
        );
        svc.dispatch("a", &operation("stop"));
        svc.dispatch("a", &operation("status"));
        if discard {
            svc.capture_user_discard("capture-1");
        }
        let sent = svc.mock.advance_by(20);
        assert_eq!(sent.len(), 2);
        for (envelope, name) in sent.iter().zip(["stop", "status"]) {
            assert_eq!(
                envelope.message,
                json!({
                    "type":format!("capture.{name}.result"),"id":name,"error":{"code":"capture-not-found"}
                })
            );
        }
        assert!(svc.mock.state()["captures"].as_object().unwrap().is_empty());
    }
}

#[test]
fn status_cannot_cross_a_reused_window_and_concurrent_slots_are_bounded() {
    let mut svc = capture_with(json!({"retentionMs":0,"maxDurationMs":-1,"sources":["camera"]}));
    for n in 0..16 {
        let reply = svc.dispatch(&n.to_string(), &start());
        assert_eq!(reply[0]["session"]["source"], "microphone");
        assert_eq!(reply[0]["session"]["retentionMs"], 300000);
    }
    assert_eq!(svc.dispatch("extra", &start())[0]["error"]["code"], "busy");
    svc.on_window_destroyed("0");
    assert_eq!(
        svc.dispatch("0", &operation("status"))[0]["error"]["code"],
        "capture-not-found"
    );
    assert_eq!(
        svc.dispatch("extra", &start())[0]["session"]["captureId"],
        "capture-17"
    );
    svc.on_capability_revoked("0", None);
    assert_eq!(svc.mock.state()["captures"].as_object().unwrap().len(), 16);
}

#[test]
fn closing_one_surface_keeps_the_shared_route_running_for_other_grants() {
    let mut svc = create_mock_location_service(
        MockOptions::default().with_override("location", json!({"autoplay":true})),
    );
    for window in ["z", "a"] {
        svc.dispatch(window, &json!({"type":"location.subscribe"}));
        svc.dispatch(window, &json!({"type":"location.permission","id":"p"}));
    }
    let first = svc.mock.advance_by(1000);
    assert_eq!(
        first
            .iter()
            .map(|message| message.window_id.as_str())
            .collect::<Vec<_>>(),
        ["z", "a"]
    );
    svc.on_window_destroyed("z");
    let second = svc.mock.advance_by(1000);
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].window_id, "a");
    svc.on_window_destroyed("a");
    assert!(svc.mock.advance_by(1000).is_empty());
}
