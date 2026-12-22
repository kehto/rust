//! Captured createCommonService results from kehto/web cce65053.
use kehto_runtime::{RelayEventResult, ServiceHandler};
use kehto_services::*;
use serde_json::{Value, json};
use std::sync::mpsc;

const PUBKEY: &str = "1b84c5567b126440995d3ed5aaba0565d71e1834604819ff9c17f5e9d5dd078f";
const NPUB: &str = "npub1rwzv24nmzfjypx2a8m264ws9vht3uxp5vpypnluuzl67n4waq78suk0wul";
const NPROFILE: &str =
    "nprofile1qy98wumn8ghj76rfde6qqgqmsnz4v7cjv3qfjhf76k4t5pt96u0psdrqfqvll8qh7h5athg83ux8rgam";
const EVENT_ID: &str = "6abbb94e9f420b7462c0d5300971bd4497228d3a0fdee8e804b144780543ddfb";

fn raw() -> Value {
    json!({"event":{"kind":0,"tags":[],"created_at":1790337600,"content":"{\"name\":\"Notes\"}","pubkey":PUBKEY,"id":EVENT_ID,"sig":"68eca4d40df481bddd0380af39119f8110e048d954959c8c95b6352ddbd17e2e7c245ceb321b440dad027b1221acd7c9d4068847032d46d2a829cc5a19830fe4"},"sidecar":{"relayHints":["wss://test"]}})
}

fn send(service: &mut CommonService, op: &str, mut message: Value) -> Value {
    message["type"] = format!("common.{op}").into();
    message["id"] = "i".into();
    let mut replies = Vec::new();
    service.handle_message("w", &message, &mut |m| replies.push(m));
    assert_eq!(replies.len(), 1);
    let response = replies.pop().unwrap();
    assert_eq!(response["type"], format!("common.{op}.result"));
    assert_eq!(response["id"], "i");
    response
}

#[test]
fn web_unavailable_results_and_unknown_direction() {
    let mut service = create_common_service(CommonServiceOptions::default());
    assert_eq!(service.descriptor().name, "common");
    for (op, error) in [
        ("encodeNip19", "invalid input"),
        ("decodeNip19", "invalid value"),
        ("follow", "follow unavailable"),
        ("unfollow", "unfollow unavailable"),
        ("react", "react unavailable"),
        ("report", "report unavailable"),
    ] {
        assert_eq!(
            send(&mut service, op, json!({})),
            json!({"type":format!("common.{op}.result"),"id":"i","ok":false,"error":error})
        );
    }
    assert_eq!(
        send(&mut service, "getProfile", json!({"target":"abc"})),
        json!({"type":"common.getProfile.result","id":"i","ok":false,"pubkey":"abc","error":"profile lookup unavailable"})
    );
    assert_eq!(
        send(&mut service, "follows", json!({})),
        json!({"type":"common.follows.result","id":"i","ok":false,"pubkeys":[],"error":"follows lookup unavailable"})
    );
    for _ in 0..2 {
        service.handle_message(
            "w",
            &json!({"type":"common.follow.result","id":"i"}),
            &mut |_| panic!("echoed reply"),
        );
    }
    service.on_unregistered();
}

#[test]
fn local_identifier_helpers_are_quiet_and_reject_secret_keys() {
    let mut service = create_common_service(CommonServiceOptions {
        warning: LegacyWarning::new().with_sink(|_| panic!("local warning")),
        ..Default::default()
    });
    let encoded = send(
        &mut service,
        "encodeNip19",
        json!({"input":{"type":"npub","hex":PUBKEY}}),
    );
    assert_eq!(
        encoded,
        json!({"type":"common.encodeNip19.result","id":"i","ok":true,"value":NPUB,"nip19Type":"npub"})
    );
    let decoded = send(&mut service, "decodeNip19", json!({"value":NPROFILE}));
    assert_eq!(
        decoded,
        json!({"type":"common.decodeNip19.result","id":"i","ok":true,"nip19Type":"nprofile","pubkey":PUBKEY,"relays":["wss://hint"]})
    );
    for (input, error) in [
        (
            json!({"type":"nsec","hex":PUBKEY}),
            "unsupported NIP-19 type",
        ),
        (json!({"type":"note"}), "invalid input"),
        (json!({"type":"npub","hex":"@"}), "invalid-nip19"),
    ] {
        assert_eq!(
            send(&mut service, "encodeNip19", json!({"input":input}))["error"],
            error
        );
    }
    assert_eq!(
        send(&mut service, "decodeNip19", json!({"value":"no"}))["error"],
        "invalid-nip19"
    );
}

#[test]
fn normalized_profile_and_follows_keep_sidecar_separate() {
    let (tx, rx) = mpsc::channel();
    let mut service = create_common_service(CommonServiceOptions {
        warning: LegacyWarning::new().with_sink(move |s| tx.send(s.to_string()).unwrap()),
        get_profile: Some(Box::new(|target, ctx| {
            assert_eq!(ctx.window_id, "w");
            assert!(ctx.relays.is_none());
            assert_eq!(target.pubkey, PUBKEY);
            if target.relays.is_empty() {
                return Ok(CommonProfileResult::default());
            }
            assert_eq!(target.relays, ["wss://hint"]);
            Ok(CommonProfileResult {
                profile: Some(serde_json::from_value(json!({"name":"Notes"})).unwrap()),
                result: Some(serde_json::from_value(raw()).unwrap()),
            })
        })),
        follows: Some(Box::new(|_| Ok(vec![PUBKEY.into()]))),
        ..Default::default()
    });
    let event: kehto_nip::NostrEvent = serde_json::from_value(raw()["event"].clone()).unwrap();
    assert!(event.verify());
    let lookup = send(&mut service, "getProfile", json!({"target":NPROFILE}));
    assert_eq!(
        lookup,
        json!({"type":"common.getProfile.result","id":"i","ok":true,"pubkey":PUBKEY,"profile":{"name":"Notes"},"result":raw()})
    );
    for target in [NPUB, PUBKEY] {
        assert_eq!(
            send(&mut service, "getProfile", json!({"target":target})),
            json!({"type":"common.getProfile.result","id":"i","ok":true,"pubkey":PUBKEY,"profile":null})
        );
    }
    assert_eq!(
        send(&mut service, "follows", json!({})),
        json!({"type":"common.follows.result","id":"i","ok":true,"pubkeys":[PUBKEY]})
    );
    let warning = rx.try_recv().unwrap();
    assert!(
        warning.contains("[FW-COMMON-LEGACY-001]")
            && warning.contains("relay planning")
            && warning.contains("once per service instance")
    );
    assert!(!warning.contains(PUBKEY));
    assert!(rx.try_recv().is_err());
}

#[test]
fn validate_host_profiles_and_follow_keys_before_returning_them() {
    let mut service = create_common_service(CommonServiceOptions {
        get_profile: Some(Box::new(|_, _| {
            Ok(CommonProfileResult {
                profile: None,
                result: Some(RelayEventResult {
                    event: json!({"kind":1}),
                    sidecar: None,
                }),
            })
        })),
        follows: Some(Box::new(|_| Ok(vec![NPUB.into()]))),
        ..Default::default()
    });
    for target in [json!(false), json!("invalid"), json!(PUBKEY)] {
        assert_eq!(
            send(&mut service, "getProfile", json!({"target":target}))["error"],
            "invalid-profile-target"
        );
    }
    assert_eq!(
        send(&mut service, "follows", json!({}))["error"],
        "invalid-pubkey"
    );
}

#[test]
fn follow_actions_preserve_unrelated_tags_and_are_idempotent() {
    let mut service = create_common_service(CommonServiceOptions {
        follow: Some(Box::new(|keys, _| {
            assert_eq!(keys, [NPUB, NPUB]);
            let current = vec![
                vec!["p".into(), "ff".repeat(32)],
                vec!["client".into(), "Example".into()],
            ];
            let added = merge_follows(&current, keys, true)?;
            assert_eq!(added[2], ["p", PUBKEY]);
            assert_eq!(merge_follows(&added, keys, true)?, added);
            Ok(Default::default())
        })),
        unfollow: Some(Box::new(|keys, _| {
            let current = vec![
                vec![
                    "p".into(),
                    PUBKEY.into(),
                    "wss://hint".into(),
                    "petname".into(),
                ],
                vec!["client".into(), "Example".into()],
                vec!["p".into(), PUBKEY.into()],
                vec!["p".into(), "ff".repeat(32)],
            ];
            let removed = merge_follows(&current, keys, false)?;
            assert_eq!(removed, vec![current[1].clone(), current[3].clone()]);
            assert_eq!(merge_follows(&removed, keys, false)?, removed);
            Ok(Default::default())
        })),
        ..Default::default()
    });
    for op in ["follow", "unfollow"] {
        assert_eq!(
            send(&mut service, op, json!({"pubkeys":[NPUB,NPUB]})),
            json!({"type":format!("common.{op}.result"),"id":"i","ok":true})
        );
        for malformed in [json!([]), json!(false), json!([PUBKEY]), json!([NPROFILE])] {
            assert_eq!(
                send(&mut service, op, json!({"pubkeys":malformed}))["error"],
                "invalid-pubkey"
            );
        }
    }
}

#[test]
fn reactions_reports_and_revocation() {
    let mut service = create_common_service(CommonServiceOptions {
        react: Some(Box::new(|id, reaction, href, ctx| {
            assert_eq!(id, EVENT_ID);
            if reaction == ":party_1:" {
                assert_eq!(href, Some("https://img.example/party.png"));
            }
            if reaction == "-" {
                ctx.signal.cancel();
            }
            Ok(Default::default())
        })),
        report: Some(Box::new(|target, reason, text, _| {
            assert_eq!(reason, CommonReportReason::Spam);
            assert_eq!(text, "Spam");
            match target {
                CommonReportTarget::Event { pubkey: None, .. } => Err("author-unresolved"),
                _ => Ok(Default::default()),
            }
        })),
        ..Default::default()
    });
    for reaction in ["+", "⚡", "👩🏿‍💻"] {
        assert_eq!(
            send(
                &mut service,
                "react",
                json!({"targetEventId":EVENT_ID,"reaction":reaction})
            )["ok"],
            true
        );
    }
    assert_eq!(
        send(
            &mut service,
            "react",
            json!({"targetEventId":EVENT_ID,"reaction":":party_1:","customEmojiHref":"https://img.example/party.png"})
        )["ok"],
        true
    );
    assert_eq!(
        send(
            &mut service,
            "react",
            json!({"targetEventId":EVENT_ID,"reaction":"-"})
        )["error"],
        "user-denied"
    );
    for input in [
        json!({"targetEventId":EVENT_ID,"reaction":"+","customEmojiHref":"https://img.example"}),
        json!({"targetEventId":EVENT_ID,"reaction":"⚡⚡"}),
        json!({"targetEventId":EVENT_ID,"reaction":":party:","customEmojiHref":"javascript:alert()"}),
        json!({"targetEventId":EVENT_ID,"reaction":":bad-code:","customEmojiHref":"https://img.example"}),
    ] {
        assert_eq!(
            send(&mut service, "react", input)["error"],
            "invalid-reaction"
        );
    }
    assert_eq!(
        send(
            &mut service,
            "react",
            json!({"targetEventId":"https://target","reaction":"+"})
        )["error"],
        "invalid-target"
    );
    let submit = |service: &mut CommonService, target: Value, reason: &str| {
        send(
            service,
            "report",
            json!({"target":target,"reason":reason,"text":"Spam"}),
        )
    };
    assert_eq!(
        submit(&mut service, json!({"type":"event","id":EVENT_ID}), "spam")["error"],
        "author-unresolved"
    );
    for target in [
        json!({"type":"pubkey","pubkey":NPUB}),
        json!({"type":"pubkey","pubkey":PUBKEY}),
        json!({"type":"event","id":EVENT_ID,"pubkey":PUBKEY}),
    ] {
        assert_eq!(submit(&mut service, target.clone(), "spam")["ok"], true);
        assert_eq!(
            submit(&mut service, target, "invented")["error"],
            "invalid-report-reason"
        );
    }
    for target in [
        json!(EVENT_ID),
        json!({"type":"pubkey","pubkey":"bad"}),
        json!({"type":"event","id":EVENT_ID,"pubkey":"bad"}),
    ] {
        assert_eq!(
            submit(&mut service, target, "spam")["error"],
            "invalid-target"
        );
    }
}
