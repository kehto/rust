//! An independently implemented router must obey the same approval budget and
//! origin snapshot as the built-in NIP-65 router.

use kehto_runtime::{
    ApprovalSignal, PermissionAdapter, PermissionCategory, PermissionPolicyOptions,
    PermissionRuleAction, Runtime, RuntimeAdapter, RuntimePermissions, SessionEntry,
};
use kehto_services::{
    OutboxPublishOptions, OutboxPublishResult, OutboxQueryOptions, OutboxQueryStream,
    OutboxQueryStreamSink, OutboxRelayPlan, OutboxResult, OutboxRouter, OutboxRouterSubscription,
    OutboxServiceOptions, OutboxSubscriptionSink, OutboxTarget, create_outbox_service,
};
use serde_json::{Value, json};

const OWN: &str = "wss://own.example";
const HINT: &str = "wss://hint.example";

struct OneShot(bool);
impl OutboxQueryStream for OneShot {
    fn poll(&mut self, _: &mut OutboxQueryStreamSink<'_>) -> Option<OutboxResult> {
        if self.0 {
            self.0 = false;
            return None;
        }
        Some(OutboxResult::default())
    }
    fn close(&mut self) -> OutboxResult {
        OutboxResult::default()
    }
}

struct Closed;
impl OutboxRouterSubscription for Closed {
    fn poll(&mut self, sink: &mut dyn OutboxSubscriptionSink) {
        sink.closed(None);
        sink.closed(Some("late"));
        sink.event(json!({"event":{}}));
    }
    fn close(&mut self) {}
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Route {
    Normal,
    Invalid,
    MissingRequired,
    ExcessRequired,
    PlanFailure,
    TransportFailure,
    Cancel,
}

impl OutboxRouter for Route {
    fn resolve_relays(&mut self, _: &OutboxTarget) -> Result<OutboxRelayPlan, String> {
        let mut plan = OutboxRelayPlan {
            relays: vec![OWN.into(), HINT.into()],
            ..Default::default()
        };
        match self {
            Route::PlanFailure => return Err("policy denied".into()),
            Route::Invalid => plan.relays = vec!["https://invalid.example".into()],
            _ => {}
        }
        Ok(plan)
    }
    fn plan_read(
        &mut self,
        _: &[Value],
        _: &OutboxQueryOptions,
    ) -> Result<OutboxRelayPlan, String> {
        self.resolve_relays(&Default::default())
    }
    fn query_with_plan(
        &mut self,
        _: &[Value],
        _: &OutboxQueryOptions,
        plan: &OutboxRelayPlan,
        signal: ApprovalSignal,
    ) -> Result<Box<dyn OutboxQueryStream>, String> {
        if self == &Route::Cancel {
            signal.cancel();
        }
        if self == &Route::TransportFailure {
            return Err("relay timeout".into());
        }
        assert!(plan.relays == [OWN] || plan.relays == [OWN, HINT]);
        Ok(Box::new(OneShot(true)))
    }
    fn subscribe_with_plan(
        &mut self,
        _: &[Value],
        _: &OutboxQueryOptions,
        _: &OutboxRelayPlan,
        signal: ApprovalSignal,
    ) -> Result<Box<dyn OutboxRouterSubscription>, String> {
        if self == &Route::Cancel {
            signal.cancel();
        }
        if self == &Route::TransportFailure {
            return Err("transport offline".into());
        }
        Ok(Box::new(Closed))
    }
    fn plan_publish(&mut self, _: &OutboxPublishOptions) -> Result<OutboxRelayPlan, String> {
        let mut plan = self.resolve_relays(&Default::default())?;
        plan.required_relays = match self {
            Route::MissingRequired => vec![],
            Route::ExcessRequired | Route::Invalid => plan.relays.clone(),
            _ => vec![OWN.into()],
        };
        Ok(plan)
    }
    fn publish_with_plan(
        &mut self,
        _: &Value,
        plan: &OutboxRelayPlan,
        signal: &ApprovalSignal,
    ) -> Result<OutboxPublishResult, String> {
        if self == &Route::Cancel {
            signal.cancel();
        }
        if self == &Route::TransportFailure {
            return Err("transport offline".into());
        }
        assert_eq!(plan.required_relays, [OWN]);
        Ok(OutboxPublishResult {
            ok: true,
            relays: plan.relays.iter().map(|u| (u.clone(), true)).collect(),
            ..Default::default()
        })
    }
}

fn scoped(router: Route, action: PermissionRuleAction) -> Runtime {
    let permissions = RuntimePermissions::new(PermissionAdapter {
        policy: PermissionPolicyOptions {
            max_requirements: Some(2),
            ..Default::default()
        },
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
        ..Default::default()
    })
    .unwrap();
    let mut runtime = Runtime::new(RuntimeAdapter {
        permissions: Some(permissions),
        ..Default::default()
    });
    runtime.register_service(
        "outbox",
        create_outbox_service(OutboxServiceOptions::new(router)),
    );
    runtime.register_session(
        SessionEntry::new("w", "chat", "a".repeat(64))
            .with_domains(["outbox"])
            .with_manifest_key(format!("nip5d:35129:{}:chat", "b".repeat(64))),
    );
    runtime
}

fn request(kind: &str) -> Value {
    json!({"type":kind,"id":"request","subId":"news","eventId":"wanted","event":{"kind":1},"filters":{"kinds":[1]}})
}

fn answer(router: Route, action: PermissionRuleAction, kind: &str) -> Value {
    let mut runtime = scoped(router, action);
    let replies = runtime.handle_message("w", &request(kind));
    assert_eq!(replies.len(), 1);
    replies[0].message.clone()
}

#[test]
fn rejects_missing_required_fanout_and_clips_best_effort_urls_before_signing() {
    use PermissionRuleAction::*;
    let kind = "outbox.publish";
    for (route, reason) in [
        (Route::Invalid, "relay list unavailable"),
        (Route::ExcessRequired, "too many relays"),
        (
            Route::MissingRequired,
            "publish plan must identify required relay destinations",
        ),
        (Route::PlanFailure, "policy denied"),
        (Route::TransportFailure, "relay timeout"),
        (Route::Cancel, "policy denied"),
    ] {
        let reply = answer(route, Allow, kind);
        assert_eq!(reply["error"], reason);
        assert_eq!(reply["ok"], false);
    }
    let accepted = answer(Route::Normal, Allow, kind);
    assert_eq!(accepted["relays"], json!({OWN:true}));
    assert_eq!(answer(Route::Normal, Deny, kind)["error"], "policy denied");
    assert_eq!(
        answer(Route::Normal, Ask, kind)["error"],
        "approval unavailable"
    );
}

#[test]
fn distinguishes_network_errors_from_approval_and_marks_trimmed_reads_partial() {
    use PermissionRuleAction::*;
    for (route, reason) in [
        (Route::PlanFailure, "relay list unavailable"),
        (Route::Invalid, "relay list unavailable"),
        (Route::TransportFailure, "relay timeout"),
    ] {
        for action in ["outbox.query", "outbox.getEvent"] {
            let reply = answer(route, Allow, action);
            assert_eq!(reply["error"], reason);
            assert_eq!(reply["incomplete"], true);
            assert_eq!(reply["type"], format!("{action}.result"));
        }
    }
    let closed = answer(Route::TransportFailure, Allow, "outbox.subscribe");
    assert_eq!(closed["reason"], "relay list unavailable");
    let policy = answer(Route::Normal, Deny, "outbox.query");
    assert_eq!(policy["error"], "policy denied");
    assert!(policy.get("incomplete").is_none());
    let partial = answer(Route::Normal, Allow, "outbox.query");
    assert_eq!(partial["incomplete"], true);
    assert_eq!(partial["events"], json!([]));
    assert_eq!(
        answer(Route::Cancel, Allow, "outbox.query"),
        json!({"type":"outbox.query.result","id":"request","events":[],"error":"policy denied"})
    );
    assert_eq!(
        answer(Route::Cancel, Allow, "outbox.subscribe"),
        json!({"type":"outbox.closed","subId":"news","reason":"policy denied"})
    );
}

#[test]
fn trusted_router_convenience_drives_a_stream_without_changing_the_plan() {
    let mut router = Route::Normal;
    let mut live = router.subscribe(&[json!({})], &Default::default()).unwrap();
    live.close();
    let read = router.query(&[json!({})], &Default::default()).unwrap();
    assert_eq!(read, OutboxResult::default());
    let publish = router
        .publish(&json!({"kind":1}), &Default::default())
        .unwrap();
    assert_eq!(publish.relays.len(), 2);
    assert_eq!(
        answer(router, PermissionRuleAction::Allow, "outbox.subscribe"),
        json!({"type":"outbox.closed","subId":"news"})
    );
}
