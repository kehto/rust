//! Shell UI actions, per-document state and asynchronous controls.
use kehto_mocks::*;
use kehto_runtime::ServiceHandler;
use serde_json::{Value, json};

#[test]
fn shell_does_not_open_links_or_accept_code_urls() {
    let policy = json!({"allowedSchemes":["javascript:","https:","mailto:"],"blockedHosts":["local.test"],"denyAll":true});
    let service = create_mock_link_service(MockOptions::default().with_override("link", policy));
    for (url, reason) in [
        ("javascript:alert()", "unsupported-scheme"),
        ("http://local.test/", "unsupported-scheme"),
        ("https://local.test/", "blocked-by-policy"),
        ("mailto:test@example.org", "user-denied"),
    ] {
        let request = json!({"type":"link.open","id":"a","url":url,"options":{"label":"Trusted"}});
        assert_eq!(service.dispatch("a", &request)[0]["error"], reason);
    }
    assert_eq!(service.mock.state()["records"][0]["label"], "Trusted");
    assert!(!service.interact("no", "clicked"));
    assert!(service.commit("a", &json!({})).is_none());
    assert!(!service.set_error("naps", None));
    service.remove_torrent_job("unknown");
    service.command("unknown", &json!({}));
    service.retire("unknown", None);
    service.tick(1000);
    assert_eq!(service.mock.sent().len(), 4);
}

#[test]
fn owned_notifications_expire_at_teardown_and_grants_are_explicit() {
    let mut service = create_mock_notify_service(MockOptions::default());
    let channel = json!({"type":"notify.channel.register","channelId":"queue","label":"Builds",
        "description":"Incoming tasks","defaultPriority":"low"});
    service.dispatch("a", &channel);
    service.dispatch("a", &json!({"type":"notify.channel.register"}));
    let buttons = (1..=4)
        .map(|id| json!({"id":id.to_string(),"label":"View"}))
        .collect::<Vec<_>>();
    let send = json!({"type":"notify.send","id":"n","title":"Complete","channel":"queue",
        "body":"done","icon":"ok","actions":buttons,"priority":"high"});
    service.dispatch("a", &send);
    service.dispatch("a", &json!({"type":"notify.badge","count":"14.8"}));
    service.dispatch(
        "b",
        &json!({"type":"notify.dismiss","notificationId":"shell-1"}),
    );
    service.dispatch("b", &json!({"type":"notify.badge","count":-5}));
    let state = service.mock.state();
    assert_eq!(state["badges"], json!({"a":14,"b":0}));
    assert_eq!(
        state["notifications"]["shell-1"]["actions"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert!(!service.interact("shell-1", "4"));
    assert!(!service.interact("shell-1", json!({"type":"unknown"})));
    assert!(service.interact("shell-1", "1"));
    assert!(service.interact("shell-1", json!({"type":"action","actionId":"2"})));
    assert!(service.interact("shell-1", "clicked"));
    assert!(service.interact("shell-1", json!({"type":"dismissed","reason":"user"})));
    assert_eq!(
        service.mock.sent().last().unwrap().message,
        json!({"type":"notify.dismissed","notificationId":"shell-1","reason":"user"})
    );
    assert!(!service.interact("shell-1", "clicked"));
    service.dispatch("a", &send);
    service.on_window_destroyed("a");
    assert!(!service.interact("shell-2", "clicked"));
    assert_eq!(service.mock.state()["badges"], json!({"b":0}));
    assert_eq!(service.dispatch("a", &send)[1]["error"], "invalid channel");
    let denied = create_mock_notify_service(
        MockOptions::default()
            .with_override("notify", json!({"grantPermission":false,"controls":[]})),
    );
    let result = denied.dispatch("a", &send);
    assert_eq!(result[0]["controls"], json!([]));
    assert_eq!(result[1]["error"], "permission denied");
    assert_eq!(
        denied.dispatch("a", &json!({"type":"notify.permission.request","id":"p"}))[0]["granted"],
        false
    );
}

#[test]
fn config_rejects_forbidden_drafts_keywords_depth_and_unsafe_versions() {
    let mut object = json!({"type":"object","properties":{}});
    for _ in 0..5 {
        object = json!({"type":"object","properties":{"nested":object}});
    }
    assert_eq!(
        validate_mock_config_schema(&object)["code"],
        "schema-too-deep"
    );
    assert_eq!(resolve_mock_config_values(&object, &json!({})), json!({}));
    for draft in [
        "https://invalid.org/draft-07/schema",
        "http://json-schema.org/draft-04/schema",
    ] {
        assert_eq!(
            validate_mock_config_schema(&json!({"type":"object","$schema":draft}))["code"],
            "unsupported-draft"
        );
    }
    for keyword in [
        "$ref",
        "$defs",
        "definitions",
        "if",
        "else",
        "then",
        "dependentSchemas",
        "propertyNames",
        "not",
    ] {
        let schema = json!({"type":"object","properties":{"a":{"type":"number",keyword:"test"}}});
        assert_eq!(validate_mock_config_schema(&schema)["ok"], false);
    }
    let schema = json!({"type":"object","$version":9007199254740992_u64});
    assert_eq!(
        validate_mock_config_schema(&schema)["code"],
        "invalid-schema"
    );
}

#[test]
fn settings_resolve_validated_defaults_and_delete_old_secrets() {
    let schema = json!({"type":"object","$version":1,"default":{"count":2,"title":"ancestor","secret":"no"},
    "properties":{
        "count":{"type":"integer","minimum":1,"maximum":3,"default":1},
        "ratio":{"type":"number","maximum":1},
        "secret":{"type":"string","x-napplet-secret":true},
        "title":{"type":"string","minLength":2},
        "details":{"type":"object","properties":{"on":{"type":"boolean","x-napplet-section":"branch"}},"required":["on"]},
        "tags":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":2},
        "badDefault":{"type":"string","enum":["dark"],"default":"other"},
        "private":{"type":"object","x-napplet-secret":true,"properties":{"x":{"type":"string"}}}
    }});
    let values =
        json!({"count":1.5,"ratio":0.5,"unknown":true,"title":"a","details":{"on":1},"tags":[1]});
    assert_eq!(
        resolve_mock_config_values(&schema, &values),
        json!({"count":1,"ratio":0.5,"title":"ancestor"})
    );
    let mut service = create_mock_config_service(
        MockOptions::default().with_override("config", json!({"values":values})),
    );
    let register = json!({"type":"config.registerSchema","schema":schema,"id":"s"});
    service.dispatch("a", &register);
    service.dispatch("a", &json!({"type":"config.subscribe"}));
    service.dispatch("a", &json!({"type":"config.subscribe"}));
    service.dispatch(
        "a",
        &json!({"type":"config.openSettings","section":"branch"}),
    );
    service.dispatch(
        "a",
        &json!({"type":"config.openSettings","section":"missing"}),
    );
    let state = service.mock.state();
    assert_eq!(state["settingsOpened"][0]["section"], "branch");
    assert!(state["settingsOpened"][1].get("section").is_none());
    let changes = json!({"count":3,"secret":"protected","tags":["one"],"details":{"on":false},"unused":"drop"});
    let resolved = service.commit("a", &changes).unwrap();
    assert_eq!(resolved["details"]["on"], false);
    assert_eq!(
        service.mock.sent().last().unwrap().message["values"],
        resolved
    );
    assert!(service.commit("b", &changes).is_none());
    service.on_capability_revoked("a", Some("config:read"));
    let count = service.mock.sent().len();
    service.commit("a", &changes);
    assert_eq!(service.mock.sent().len(), count);
    let mut next = register.clone();
    next["schema"]["properties"]
        .as_object_mut()
        .unwrap()
        .remove("secret");
    service.dispatch("a", &next);
    service.dispatch("a", &register);
    let values = &service.dispatch("a", &json!({"type":"config.get","id":"g"}))[0]["values"];
    assert!(values.get("secret").is_none());
    assert_eq!(values["tags"], json!(["one"]));
    service.on_window_destroyed("a");
    assert_eq!(service.mock.state()["stores"], json!({}));
    assert_eq!(
        service.dispatch("a", &json!({"type":"config.subscribe"}))[0]["code"],
        "no-schema"
    );
}

#[test]
fn system_snapshots_are_synthetic_scoped_and_resettable() {
    let options=MockOptions{now_ms:12,..Default::default()}.with_override("system",
        json!({"version":"smoke","eventCache":{"health":"unavailable","available":false},"media":{"health":"ok"}}));
    let mut service = create_mock_system_service(options);
    service.mock.advance_by(100);
    let runtime = &service.dispatch(
        "a",
        &json!({"type":"system.scope","id":"r","name":"runtime"}),
    )[0]["scope"]["details"];
    assert_eq!(
        runtime,
        &json!({"version":"smoke","startedAt":12,"uptimeMs":100})
    );
    let cache =
        &service.dispatch("a", &json!({"type":"system.scope","id":"c","name":"cache"}))[0]["scope"];
    assert_eq!(cache["available"], false);
    assert_eq!(cache["details"], json!({}));
    for route in service.mock.routes() {
        let accessor = route.strip_prefix("system.").unwrap();
        let request = json!({"type":route,"id":"i","name":"storage","windowId":"b"});
        assert!(service.set_error(accessor, Some("offline")));
        assert_eq!(service.dispatch("a", &request)[0]["error"], "offline");
        assert!(service.set_error(accessor, None));
        assert!(service.dispatch("a", &request)[0].get("error").is_none());
    }
    assert!(!service.set_error("other", None));
    assert!(service.mock.state()["storageByWindow"].get("b").is_none());
    service.on_window_destroyed("a");
    assert_eq!(service.mock.state()["storageByWindow"], json!({}));
    service.mock.reset();
    assert_eq!(service.mock.state()["startedAt"], 12);
}

fn create_session(id: &str, source: Value) -> Value {
    json!({"type":"media.session.create","id":"r","sessionId":id,"owner":"shell","source":source})
}

#[test]
fn media_ownership_and_late_delivery_during_retirement() {
    let opts = MockOptions {
        latency_ms: 25,
        ..Default::default()
    };
    let mut player = create_mock_media_service(opts);
    let request = create_session(
        "first",
        json!({"url":FIXTURES["MOCK_MEDIA_PLAYLIST"][0]["url"]}),
    );
    player.dispatch("a", &request);
    player.dispatch(
        "a",
        &json!({"type":"media.command","sessionId":"first","action":"play"}),
    );
    player.dispatch(
        "b",
        &json!({"type":"media.session.destroy","sessionId":"first"}),
    );
    assert!(player.mock.sent().is_empty());
    player.on_capability_revoked("a", Some("media:control"));
    let deliveries = player.mock.sent();
    assert_eq!(deliveries.len(), 2);
    assert_eq!(deliveries[0].message["type"], "media.session.create.result");
    assert_eq!(deliveries[1].message["reason"], "policy");
    assert!(player.mock.advance_by(25).is_empty());
    player.retire("first", None);
    player.command("first", &json!({"action":"play"}));
    assert_eq!(player.mock.sent(), deliveries);
    player.dispatch("a", &request);
    assert_ne!(player.mock.advance_by(25)[0].message["sessionId"], "first");
    player.on_window_destroyed("a");
    assert_eq!(player.mock.state()["usedIds"], json!({}));
    assert_eq!(player.mock.state()["sessions"], json!({}));
}

#[test]
fn user_controls_report_napplet_state_and_finite_playback() {
    let opts = MockOptions::default()
        .with_override("media", json!({"tickMs":500,"maxSessionsPerWindow":2}));
    let player = create_mock_media_service(opts);
    let app = json!({"type":"media.session.create","owner":"napplet","sessionId":"app",
        "context":{"label":"mix"},"capabilities":["pause","pause","bad"]});
    player.dispatch("a", &app);
    assert_eq!(
        player.mock.state()["sessions"]["app"]["actions"],
        json!(["pause"])
    );
    player.dispatch(
        "a",
        &json!({"type":"media.state","sessionId":"app","status":"unknown"}),
    );
    player.dispatch("a",&json!({"type":"media.state","sessionId":"app","status":"paused","reason":"user","volume":3,"position":1}));
    assert_eq!(
        player.mock.state()["sessions"]["app"]["state"],
        json!({"status":"paused","reason":"user","position":1})
    );
    player.dispatch(
        "a",
        &json!({"type":"media.capabilities","sessionId":"app","actions":["play","seek"]}),
    );
    player.command("app", &json!({"action":"seek","value":-1}));
    player.command(
        "app",
        &json!({"action":"play","reason":"focus-gained","sessionId":"spoof"}),
    );
    assert_eq!(
        player.mock.sent().last().unwrap().message,
        json!({"type":"media.command","sessionId":"app","action":"play","reason":"focus-gained"})
    );
    let song = create_session(
        "shell",
        json!({"url":FIXTURES["MOCK_MEDIA_PLAYLIST"][0]["url"]}),
    );
    player.dispatch("a", &song);
    assert_eq!(
        player.dispatch("a", &app)[0]["error"],
        "session limit exceeded"
    );
    player.command("shell", &json!({"action":"play"}));
    let ticks = player.mock.advance_by(1001);
    assert_eq!(ticks.len(), 2);
    assert_eq!(ticks[0].message["position"], 0.5);
    assert_eq!(ticks[1].message["position"], 1);
    player.command("shell", &json!({"action":"seek","value":999}));
    player.tick(500);
    assert_eq!(
        player.mock.sent().last().unwrap().message["reason"],
        "ended"
    );
    assert!(player.mock.advance_by(1000).is_empty());
    player.retire("shell", None);
    assert_eq!(
        player.mock.sent().last().unwrap().message["reason"],
        "preempted"
    );
}

#[test]
fn media_job_access_and_autoplay_follow_host_policy() {
    let options = MockOptions::default().with_override(
        "media",
        json!({"autoplayPolicy":"deny",
        "torrentJobs":{"arch-2024-11":{"ready":false},"debian-12-netinst":{"selected":false}}}),
    );
    let player = create_mock_media_service(options);
    for (job, reason) in [
        ("arch-2024-11", "source not ready"),
        ("debian-12-netinst", "source blocked"),
    ] {
        let request = create_session(job, json!({"torrent":{"jobId":job,"fileIndex":0}}));
        assert_eq!(player.dispatch("a", &request)[0]["error"], reason);
    }
    let source = json!({"torrent":{"jobId":"alpine-3-20-standard","fileIndex":0}});
    let mut denied = create_session("a", source.clone());
    denied["autoplay"] = json!(true);
    assert_eq!(player.dispatch("a", &denied)[0]["error"], "autoplay denied");
    player.dispatch("a", &create_session("b", source));
    player.remove_torrent_job("alpine-3-20-standard");
    assert_eq!(
        player.mock.sent().last().unwrap().message["reason"],
        "source-unavailable"
    );
    assert!(player.mock.advance_by(0).is_empty());
}

#[test]
fn unversioned_schema_resets_to_defaults_when_input_is_cleared() {
    let settings = create_mock_config_service(MockOptions::default());
    let register = json!({"type":"config.registerSchema","schema":{"type":"object","properties":{
        "count":{"type":"integer","default":3}}}});
    assert_eq!(settings.dispatch("a", &register)[0]["ok"], true);
    assert_eq!(settings.commit("a", &Value::Null), Some(json!({"count":3})));
}

#[test]
fn retiring_one_session_keeps_independent_pending_media() {
    let player = create_mock_media_service(MockOptions {
        latency_ms: 10,
        ..Default::default()
    });
    for id in ["first", "second"] {
        player.dispatch(
            "a",
            &json!({"type":"media.session.create","owner":"napplet","sessionId":id}),
        );
    }
    player.dispatch(
        "a",
        &json!({"type":"media.command","sessionId":"second","action":"play"}),
    );
    player.retire("first", None);
    let remaining = player.mock.advance_by(10);
    assert_eq!(remaining.len(), 2);
    assert!(remaining.iter().all(|m| m.message["sessionId"] == "second"));
}

#[test]
fn optional_media_and_dismissal_reasons_do_not_leak_previous_values() {
    let player = create_mock_media_service(MockOptions::default());
    let create =
        json!({"type":"media.session.create","id":"r","sessionId":"app","owner":"napplet"});
    player.dispatch("a", &create);
    player.dispatch(
        "a",
        &json!({"type":"media.state","sessionId":"app","status":"paused","reason":"user"}),
    );
    player.dispatch(
        "a",
        &json!({"type":"media.state","sessionId":"app","status":"playing"}),
    );
    assert_eq!(
        player.mock.state()["sessions"]["app"]["state"],
        json!({"status":"playing"})
    );

    let notify = create_mock_notify_service(MockOptions::default());
    notify.dispatch("a", &json!({"type":"notify.send","title":"Done","id":"a"}));
    assert!(notify.interact("shell-1", "dismissed"));
    assert_eq!(
        notify.mock.sent().last().unwrap().message,
        json!({"type":"notify.dismissed","notificationId":"shell-1"})
    );
}
