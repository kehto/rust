use super::*;
use crate::{ServiceDescriptor, ServiceHandler, create_session_registry};
use kehto_acl::CAP_THEME_READ;
use serde_json::json;

fn context() -> ServiceRuntimeContext {
    ServiceRuntimeContext::new(None, MessageCapabilities::new(), "theme")
}

fn active(c: &ServiceRuntimeContext) -> (SessionEntry, SessionToken) {
    let entry = SessionEntry::new("tab", "reader", "sha256").with_manifest_key("manifest");
    let token = create_session_registry().register(entry.clone());
    c.update_window(
        &entry,
        &token,
        BTreeSet::from([CAP_THEME_READ.into()]),
        None,
    );
    (entry, token)
}

fn changed() -> Value {
    // NAP-THEME example colors at 005a70f.
    json!({"type":"theme.changed","theme":{"colors":{
        "background":"#1a1a2e","text":"#e0e0e0","primary":"#6c3ce0"
    }}})
}

#[test]
fn a_service_observes_host_metadata_and_loses_it_on_unregistration() {
    let c = context();
    let (entry, token) = active(&c);
    assert_eq!(c.list_window_ids(), ["tab"]);
    assert_eq!(c.resolve_d_tag("tab").as_deref(), Some("reader"));
    assert_eq!(c.resolve_manifest_key("tab").as_deref(), Some("manifest"));
    assert_eq!(c.resolve_artifact_hash("tab"), Some(entry.aggregate_hash));
    assert!(c.has_capability("tab", CAP_THEME_READ));
    assert!(!c.has_capability("tab", "storage:write"));
    assert!(!c.has_capability("gone", CAP_THEME_READ));
    assert!(c.send_to_eligible_napplet("tab", changed()));
    assert_eq!(c.drain(), [(token, changed())]);
    assert!(c.drain().is_empty());
    assert_eq!(c.max_permission_requirements(), None);
    c.authorize_operation("tab", "theme.get", &[]).unwrap();
    let endpoint = c.endpoint("tab").unwrap();
    assert!(endpoint.push(changed()));
    let pending = c.authorize_with_signal("tab", "theme.get", &[]).unwrap();
    c.clone().detach();
    assert!(pending.aborted());
    assert!(c.drain().is_empty());
    assert!(c.resolve_d_tag("tab").is_none());
    assert!(!endpoint.is_current());
    assert!(!endpoint.is_same_registration());
    assert!(!endpoint.push(changed()));
    assert_eq!(
        c.authorize_operation("tab", "theme.get", &[]),
        Err(ApprovalFailure::Cancelled)
    );
}

#[test]
fn grants_cannot_resurrect_a_revoked_endpoint_or_a_pending_message() {
    let c = context();
    let (entry, token) = active(&c);
    let caps = BTreeSet::from([CAP_THEME_READ.into()]);
    let initial = c.authorize_with_signal("tab", "theme.get", &[]).unwrap();
    c.update_window(&entry, &token, caps.clone(), None);
    assert!(!initial.aborted());
    let old = c.endpoint("tab").unwrap();
    let theme = Some(BTreeSet::from(["theme".into()]));
    c.update_window(&entry, &token, caps.clone(), theme.clone());
    assert!(!old.is_current());
    assert!(initial.aborted());
    let subscriber = c.endpoint("tab").unwrap();
    assert!(subscriber.push(changed()));
    c.update_window(&entry, &token, caps.clone(), theme.clone());
    assert!(subscriber.is_current());
    c.retire_window("tab");
    c.update_window(&entry, &token, BTreeSet::new(), theme.clone());
    assert!(!subscriber.is_current());
    assert!(subscriber.is_same_registration());
    assert!(!c.send_to_eligible_napplet("tab", changed()));
    assert!(c.drain().is_empty());
    c.update_window(&entry, &token, caps.clone(), theme);
    assert!(!subscriber.push(changed()));
    assert!(c.send_to_eligible_napplet("tab", changed()));
    c.update_window(&entry, &token, caps, Some(BTreeSet::new()));
    assert!(!c.send_to_eligible_napplet("tab", changed()));
    assert!(c.drain().is_empty());
}

#[test]
fn background_producers_wake_once_per_batch_after_releasing_the_queue_lock() {
    let c = context();
    assert!(c.delivery_waker().is_none());
    let attachment = Arc::downgrade(&c.attachment);
    let (sender, events) = std::sync::mpsc::channel();
    let c = c.with_waker(Some(Arc::new(move || {
        let queue = attachment.upgrade().unwrap();
        let ready = queue
            .try_lock()
            .is_ok_and(|state| !state.pending.is_empty());
        sender.send(ready).unwrap();
    })));
    assert!(c.delivery_waker().is_some());
    let (_, token) = active(&c);
    let endpoint = c.endpoint("tab").unwrap();
    std::thread::spawn(move || {
        assert!(endpoint.push(changed()));
        assert!(endpoint.push(changed()));
    })
    .join()
    .unwrap();
    assert!(events.try_recv().unwrap());
    assert!(events.try_recv().is_err());
    assert_eq!(c.drain().len(), 2);
    assert!(c.send_to_eligible_napplet("tab", changed()));
    assert!(events.try_recv().unwrap());
    assert_eq!(c.drain(), [(token, changed())]);
    c.detach();
    assert!(!c.send_to_eligible_napplet("tab", changed()));
    assert!(events.try_recv().is_err());
}

#[test]
fn a_panicking_waker_cannot_lose_a_committed_reply_or_poison_the_queue() {
    let c = context().with_waker(Some(Arc::new(|| panic!("event loop closed"))));
    let (_, token) = active(&c);
    let reply = json!({"type":"theme.get.result","id":"a","theme":changed()["theme"]});
    assert!(c.endpoint("tab").unwrap().reply(reply.clone()));
    assert_eq!(c.drain(), [(token, reply)]);
}

#[test]
fn cancelling_an_operation_suppresses_only_its_undelivered_events() {
    let c = context();
    let (_, token) = active(&c);
    let endpoint = c.endpoint("tab").unwrap();
    let first = c.authorize_with_signal("tab", "theme.get", &[]).unwrap();
    let next = c.authorize_with_signal("tab", "theme.get", &[]).unwrap();
    let mut later = changed();
    later["theme"]["colors"]["primary"] = json!("#206349");
    assert!(endpoint.push_with_signal(changed(), &first));
    assert!(endpoint.push_with_signal(later.clone(), &next));
    first.cancel();
    assert!(!endpoint.push_with_signal(changed(), &first));
    assert!(endpoint.is_current());
    assert_eq!(c.drain(), [(token, later)]);
}

#[test]
fn a_new_document_cannot_inherit_deferred_replies() {
    let c = context();
    let (_, token) = active(&c);
    let old = c.endpoint("tab").unwrap();
    let msg = json!({"type":"theme.get.result","id":"t1","theme":changed()["theme"]});
    assert!(old.reply(msg.clone()));
    let other = SessionEntry::new("tab", "settings", "different");
    let replacement = create_session_registry().register(other.clone());
    assert_ne!(replacement, token);
    c.update_window(&other, &replacement, BTreeSet::new(), None);
    assert!(!old.is_same_registration());
    assert!(c.resolve_manifest_key("tab").is_none());
    assert!(c.drain().is_empty());
    assert!(!std::thread::spawn(move || old.reply(msg)).join().unwrap());
    assert!(c.endpoint("tab").unwrap().is_current());
    c.retire_window("tab");
    c.retire_window("tab");
    assert!(c.endpoint("tab").is_none());
}

#[test]
fn malformed_or_undeclared_pushes_and_queue_overflow_fail_closed() {
    let c = context();
    active(&c);
    let endpoint = c.endpoint("tab").unwrap();
    for kind in [
        json!(false),
        json!(""),
        json!(".get"),
        json!("theme."),
        json!("unlisted.event"),
        json!("gamepad.state"),
    ] {
        assert!(!endpoint.push(json!({"type":kind})));
    }
    let reply = json!({"type":"theme.get.result","id":"a","theme":changed()["theme"]});
    for _ in 0..QUEUE_LIMIT {
        assert!(endpoint.reply(reply.clone()));
    }
    assert!(!endpoint.reply(reply.clone()));
    assert_eq!(c.drain().len(), QUEUE_LIMIT);
    assert!(endpoint.reply(reply));
}

struct Policy {
    revoke: Mutex<Option<ServiceRuntimeContext>>,
    on_approval: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl ServicePolicy for Policy {
    fn max_requirements(&self) -> usize {
        4
    }
    fn has_interface(&self, window: &str, domain: &str) -> bool {
        window == "tab" && domain == "theme"
    }
    fn authorize(
        &self,
        window: &str,
        operation: &str,
        requirements: &[PermissionRequirement],
        lease: Arc<CancellationSource>,
    ) -> Result<ApprovalSignal, ApprovalFailure> {
        assert!(!lease.cancelled());
        if let Some(revoke) = self.revoke.lock().unwrap().take() {
            revoke.retire_window(window);
            assert!(lease.cancelled());
        }
        if let Some(on_approval) = self.on_approval.lock().unwrap().take() {
            on_approval();
        }
        let signal = ApprovalSignal::default();
        if operation != "theme.get" {
            return Err(ApprovalFailure::Denied);
        }
        if requirements.is_empty() {
            signal.cancel();
        }
        Ok(signal)
    }
}

#[test]
fn policy_decisions_and_reentrant_retirement_are_checked_before_return() {
    let policy = Arc::new(Policy {
        revoke: Mutex::default(),
        on_approval: Mutex::default(),
    });
    let c = ServiceRuntimeContext::new(Some(policy.clone()), MessageCapabilities::new(), "theme");
    active(&c);
    let read = [PermissionRequirement::interface("theme")];
    assert_eq!(c.max_permission_requirements(), Some(4));
    assert!(c.send_to_eligible_napplet("tab", changed()));
    assert!(
        !c.endpoint("tab")
            .unwrap()
            .reply(json!({"type":"identity.getPublicKey.result"}))
    );
    assert_eq!(c.authorize_operation("tab", "theme.get", &read), Ok(()));
    let active = c.authorize_with_signal("tab", "theme.get", &read).unwrap();
    assert!(!active.aborted());
    assert_eq!(
        c.authorize_operation("tab", "identity.getPublicKey", &read),
        Err(ApprovalFailure::Denied)
    );
    assert_eq!(
        c.authorize_operation("tab", "theme.get", &[]),
        Err(ApprovalFailure::Cancelled)
    );
    *policy.revoke.lock().unwrap() = Some(c.clone());
    assert_eq!(
        c.authorize_operation("tab", "theme.get", &read),
        Err(ApprovalFailure::Cancelled)
    );
    assert!(active.aborted());
    assert!(c.drain().is_empty());
}

fn artwork() -> PermissionRequirement {
    // Theme background artwork needs independent permission to fetch bytes.
    PermissionRequirement {
        category: PermissionCategory::Resource,
        domain: "resource".into(),
        operation: "resource.bytes".into(),
        scope: kehto_firewall::PermissionScope::exact("https://images.example.org/paper.png"),
    }
}

#[test]
fn withdrawing_a_delegated_grant_cancels_the_effect_without_retiring_the_caller() {
    for policy in [
        None,
        Some(Arc::new(Policy {
            revoke: Mutex::default(),
            on_approval: Mutex::default(),
        }) as Arc<dyn ServicePolicy>),
    ] {
        let c = ServiceRuntimeContext::new(policy, MessageCapabilities::new(), "theme");
        let (entry, token) = active(&c);
        let read = [PermissionRequirement::interface("theme")];
        let caps = BTreeSet::from([CAP_THEME_READ.into(), "resource:fetch".into()]);
        c.update_window(&entry, &token, caps.clone(), None);
        let theme = c.authorize_with_signal("tab", "theme.get", &read).unwrap();
        let request = [read[0].clone(), artwork()];
        let art = c
            .authorize_with_signal("tab", "theme.get", &request)
            .unwrap();
        let another = c
            .authorize_with_signal("tab", "theme.get", &request)
            .unwrap();
        let endpoint = c.endpoint("tab").unwrap();
        assert!(endpoint.push_with_signal(changed(), &art));
        c.update_window(&entry, &token, caps.clone(), None);
        assert!(!art.aborted());
        c.update_window(
            &entry,
            &token,
            BTreeSet::from([CAP_THEME_READ.into()]),
            None,
        );
        assert!(art.aborted());
        assert!(another.aborted());
        assert!(!theme.aborted());
        assert!(endpoint.is_current());
        c.update_window(&entry, &token, caps, None);
        assert_eq!(art.check(), Err(ApprovalFailure::Cancelled));
        assert!(!endpoint.push_with_signal(changed(), &art));
        assert!(c.drain().is_empty());
        let fresh = c
            .authorize_with_signal("tab", "theme.get", &request)
            .unwrap();
        assert!(!fresh.aborted());
        assert!(endpoint.push_with_signal(changed(), &fresh));
        assert_eq!(c.drain().len(), 1);
        c.detach();
        assert!(fresh.aborted());
        assert!(theme.aborted());
    }
}

#[test]
fn service_effects_share_only_their_required_grants() {
    let c = context();
    let (entry, token) = active(&c);
    let caps = BTreeSet::from([
        "relay:read".into(),
        "resource:fetch".into(),
        CAP_THEME_READ.into(),
    ]);
    c.update_window(&entry, &token, caps, None);
    let source = PermissionRequirement {
        category: PermissionCategory::Network,
        domain: "relay".into(),
        operation: "relay.subscribe".into(),
        scope: kehto_firewall::PermissionScope::exact("wss://relay.example.org"),
    };
    let fetch = [artwork()];
    let combined = [artwork(), source.clone()];
    // A worker that retains only a cancellation listener still needs to
    // hear about capability withdrawal when unused leases are collected.
    let art = c
        .authorize_with_signal("tab", "theme.get", &fetch)
        .unwrap()
        .listen();
    c.authorize_operation("tab", "theme.get", &combined)
        .unwrap();
    let relay = c
        .authorize_with_signal("tab", "theme.get", &[source])
        .unwrap();
    // The completed two-capability operation is no longer retained.
    assert_eq!(c.state().targets["tab"].operations.len(), 2);
    let both = c
        .authorize_with_signal("tab", "theme.get", &combined)
        .unwrap();
    let retired = both.listen();
    let relay_closed = relay.listen();
    c.withdraw_capability("tab", "resource:fetch");
    assert_eq!(art.try_wait(), Ok(()));
    assert_eq!(retired.try_wait(), Ok(()));
    assert_eq!(
        relay_closed.try_wait(),
        Err(std::sync::mpsc::TryRecvError::Empty)
    );
    assert!(both.aborted());
    assert!(!relay.aborted());
    c.retire_window("tab");
    assert_eq!(relay_closed.try_wait(), Ok(()));
    assert!(relay.aborted());
}

#[test]
fn host_revocation_is_visible_before_the_service_can_resume_its_worker() {
    // The host invokes the service before its final window refresh. A worker
    // woken by that callback must already see that the fetch was cancelled.
    struct Artwork {
        fetch: Option<ApprovalSignal>,
        observed: std::sync::mpsc::Sender<bool>,
    }

    impl ServiceHandler for Artwork {
        fn descriptor(&self) -> ServiceDescriptor {
            ServiceDescriptor::new("theme", "1")
        }

        fn on_registered(&mut self, context: ServiceRuntimeContext) {
            self.fetch = Some(
                context
                    .authorize_with_signal("tab", "theme.get", &[artwork()])
                    .unwrap(),
            );
        }

        fn handle_message(&mut self, _: &str, _: &Value, _: &mut dyn FnMut(Value)) {}

        fn on_capability_revoked(&mut self, _: &str, _: Option<&str>) {
            self.observed
                .send(self.fetch.as_ref().unwrap().aborted())
                .unwrap();
        }
    }

    let mut runtime = crate::Runtime::default();
    let source = SessionEntry::new("tab", "reader", "a".repeat(64))
        .with_domains(["theme"])
        .with_manifest_key(format!("nip5d:35129:{}:reader", "b".repeat(64)));
    let who = source.identity();
    let token = runtime.register_session(source);
    let (observed, flags) = std::sync::mpsc::channel();
    runtime.register_service(
        "theme",
        Artwork {
            fetch: None,
            observed,
        },
    );
    assert!(runtime.revoke(&who, "state:read"));
    assert!(!flags.try_recv().unwrap());
    assert!(runtime.revoke(&who, "resource:fetch"));
    assert!(flags.try_recv().unwrap());
    assert!(runtime.is_current(&token));
}

#[test]
fn service_operations_recheck_domain_and_resource_access_across_a_prompt() {
    let policy = Arc::new(Policy {
        revoke: Mutex::default(),
        on_approval: Mutex::default(),
    });
    let c = ServiceRuntimeContext::new(Some(policy.clone()), MessageCapabilities::new(), "theme");
    let (entry, token) = active(&c);
    let exposed = Some(BTreeSet::from(["theme".into()]));
    let caps = BTreeSet::from([CAP_THEME_READ.into(), "resource:fetch".into()]);
    c.update_window(&entry, &token, caps.clone(), exposed.clone());

    let hidden = [PermissionRequirement::interface("resource")];
    let request = [PermissionRequirement::interface("theme"), artwork()];
    assert_eq!(c.authorize_operation("tab", "theme.get", &request), Ok(()));
    let host = c.clone();
    *policy.on_approval.lock().unwrap() = Some(Box::new(move || {
        host.update_window(
            &entry,
            &token,
            BTreeSet::from([CAP_THEME_READ.into()]),
            exposed,
        );
    }));
    // An unexposed interface must never open the prompt in the first place.
    assert_eq!(
        c.authorize_operation("tab", "theme.get", &hidden),
        Err(ApprovalFailure::Denied)
    );
    assert!(policy.on_approval.lock().unwrap().is_some());
    assert_eq!(
        c.authorize_operation("tab", "theme.get", &request),
        Err(ApprovalFailure::Denied)
    );
    assert!(policy.on_approval.lock().unwrap().is_none());
    assert!(c.has_capability("tab", CAP_THEME_READ));
    assert_eq!(
        c.authorize_operation("tab", "theme.get", &request),
        Err(ApprovalFailure::Denied)
    );
    assert_eq!(
        c.authorize_operation("tab", "theme.get", &request[..1]),
        Ok(())
    );
}

#[test]
fn losing_unrelated_grants_preserves_a_subscription_and_its_pending_events() {
    let c = context();
    let (entry, token) = active(&c);
    let read = BTreeSet::from([CAP_THEME_READ.into()]);
    let mut more = read.clone();
    more.insert("storage:write".into());
    c.update_window(&entry, &token, more, None);
    let subscriber = c.endpoint("tab").unwrap();
    assert!(subscriber.push(changed()));
    c.update_window(&entry, &token, read, None);
    assert!(!c.has_capability("tab", "storage:write"));
    assert!(subscriber.is_current());
    assert_eq!(c.drain(), [(token, changed())]);
}

struct Echo;

impl ServiceHandler for Echo {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("echo", "1.0.0")
    }

    fn handle_message(&mut self, _: &str, msg: &Value, send: &mut dyn FnMut(Value)) {
        send(msg.clone());
    }
}

#[test]
fn boxed_services_preserve_hook_defaults_and_callbacks() {
    let mut handler: Box<dyn ServiceHandler> = Box::new(Echo);
    let msg = json!({"type":"echo.echo","id":"t1"});
    let desc = serde_json::to_value(handler.descriptor()).unwrap();
    assert_eq!(desc, json!({"name":"echo","version":"1.0.0"}));
    assert!(handler.message_capabilities().is_empty());
    assert!(handler.push_capabilities().is_empty());
    handler.on_registered(context());
    handler.on_capability_revoked("t", Some("theme:read"));
    handler.on_permission_revoked("t");
    handler.on_permission_denied("t", &msg, "denied", &mut |_| {
        panic!("unexpected denial payload")
    });
    handler.drain_messages(&mut |_, _| panic!("unexpected event"));
    assert!(handler.plan_relay_operation_async("t", &msg).is_none());
    assert!(handler.plan_relay_operation("t", &msg).is_none());
    let mut received = Vec::new();
    handler.handle_message("t", &msg, &mut |v| received.push(v));
    let plan = crate::RelayOperationPlan {
        operation: "query".into(),
        relay_urls: vec![],
        local_only: true,
    };
    let signal = ApprovalSignal::default();
    handler.execute_relay_operation("t", &msg, &plan, &signal, &mut |v| received.push(v));
    signal.cancel();
    handler.execute_relay_operation("t", &msg, &plan, &signal, &mut |v| received.push(v));
    assert_eq!(received, [msg.clone(), msg]);
    handler.on_window_destroyed("t");
    handler.on_unregistered();
}

#[test]
fn default_relay_execution_requires_a_local_plan_and_stops_on_cancellation() {
    struct LocalReader(ApprovalSignal);
    impl ServiceHandler for LocalReader {
        fn descriptor(&self) -> ServiceDescriptor {
            ServiceDescriptor::new("relay", "1")
        }

        fn handle_message(&mut self, _: &str, msg: &Value, send: &mut dyn FnMut(Value)) {
            send(json!({"type":"relay.eose","subId":msg["subId"]}));
            self.0.cancel();
            send(json!({"type":"relay.closed","subId":msg["subId"]}));
        }
    }

    let signal = ApprovalSignal::default();
    let mut service: Box<dyn ServiceHandler> = Box::new(LocalReader(signal.clone()));
    let message = json!({"type":"relay.subscribe","subId":"news","filters":[{"kinds":[1]}]});
    let mut plan = crate::RelayOperationPlan {
        operation: "subscribe".into(),
        relay_urls: vec!["wss://relay.example".into()],
        local_only: false,
    };
    let mut replies = Vec::new();
    service.execute_relay_operation("t", &message, &plan, &signal, &mut |r| replies.push(r));
    assert_eq!(
        replies,
        [json!({
            "type":"relay.closed","subId":"news","reason":"relay service requires explicit planned execution"
        })]
    );
    assert!(!signal.aborted());

    plan.local_only = true;
    plan.relay_urls.clear();
    replies.clear();
    service.execute_relay_operation("t", &message, &plan, &signal, &mut |r| replies.push(r));
    assert_eq!(replies, [json!({"type":"relay.eose","subId":"news"})]);
    assert!(signal.aborted());
    // Retrying the same local plan after cancellation must stay silent.
    service.execute_relay_operation("t", &message, &plan, &signal, &mut |r| replies.push(r));
    assert_eq!(replies.len(), 1);
}

#[test]
fn extension_delivery_needs_the_explicit_domain_and_an_attached_service() {
    let c =
        ServiceRuntimeContext::new(None, BTreeMap::from([("clock.tick".into(), None)]), "clock");
    let (entry, token) = active(&c);
    let response = json!({"type":"clock.read.result","id":"a"});
    let tick = json!({"type":"clock.tick"});
    let before = c.endpoint("tab").unwrap();
    assert!(!before.reply(response.clone()));
    assert!(!before.push(tick.clone()));
    c.update_window(
        &entry,
        &token,
        BTreeSet::new(),
        Some(BTreeSet::from(["clock".into(), "theme".into()])),
    );
    let recipient = c.endpoint("tab").unwrap();
    assert!(!recipient.reply(changed()));
    assert!(recipient.reply(response.clone()));
    assert!(recipient.push(tick.clone()));
    assert_eq!(c.drain(), [(token.clone(), response), (token, tick)]);

    let theme = context();
    active(&theme);
    let theme_tab = theme.endpoint("tab").unwrap();
    assert!(!theme_tab.reply(json!({"type":"theme.get"})));
    assert!(!theme_tab.reply(json!({"type":"theme.nonexistent"})));
}
