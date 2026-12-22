//! Exercise real service-side approval contention without sleeping.

use super::support::artifact;
use kehto_runtime::{
    ApprovalAnswer, ApprovalFailure, PermissionAdapter, PermissionLifetime, PermissionRequirement,
    Runtime, RuntimeAdapter, RuntimePermissions, ServiceDescriptor, ServiceHandler,
    ServiceRuntimeContext,
};
use kehto_shell::{
    CapabilityHooks, NappletMessageDecision, OriginIdentity, ShellBridge, ShellBridgeOptions,
    create_shell_bridge,
};
use serde_json::{Value, json};
use std::sync::mpsc::{Sender, channel};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::Duration;

struct Device(Sender<ServiceRuntimeContext>);

impl ServiceHandler for Device {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("theme", "1")
    }

    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        self.0.send(context).unwrap();
    }

    fn handle_message(&mut self, _: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        send(
            json!({"type":"theme.get.result","id":message["id"],"theme":{"colors":{
                "primary":"#6c3ce0","text":"#e0e0e0","background":"#1a1a2e"
            }}}),
        );
    }
}

fn while_prompting(
    block_policy: bool,
    test: impl FnOnce(&mut ShellBridge, kehto_shell::FrameId, kehto_shell::FrameId),
) {
    let (begin, waiting) = channel();
    let (release, proceed) = channel();
    let (registered, context) = channel();
    let pause = move || {
        begin.send(()).unwrap();
        proceed.recv_timeout(Duration::from_secs(8)).unwrap();
    };
    let mut adapter = PermissionAdapter::default();
    if block_policy {
        let held = AtomicBool::new(false);
        adapter.allowed = Some(Box::new(move |id, _, phase| {
            if id == "source"
                && phase == kehto_runtime::PermissionPhase::Operation
                && !held.swap(true, Ordering::Relaxed)
            {
                pause();
            }
            true
        }));
        adapter.prompt = Some(Box::new(|_| {
            ApprovalAnswer::Allow(PermissionLifetime::Session)
        }));
    } else {
        adapter.prompt = Some(Box::new(move |prompt| {
            if prompt.allow_lifetimes.contains(&PermissionLifetime::Once) {
                pause();
            }
            ApprovalAnswer::Allow(PermissionLifetime::Session)
        }));
    }
    let permissions = RuntimePermissions::new(adapter).unwrap();
    let mut runtime = Runtime::new(RuntimeAdapter {
        permissions: Some(permissions),
        ..Default::default()
    });
    runtime.register_service("theme", Device(registered));
    let context = context.try_recv().unwrap();
    let mut host = create_shell_bridge(runtime);
    let doc = artifact("theme");
    let source = host.prepare_napplet("source", &doc, ["theme"]).unwrap();
    let active = host
        .prepare_napplet("active", &doc, ["shell", "theme"])
        .unwrap()
        .frame_id;
    let pending = host
        .prepare_napplet("pending", &doc, ["theme"])
        .unwrap()
        .frame_id;
    assert!(host.accept_hello(source.frame_id));
    assert!(host.accept_hello(active));
    let work = thread::spawn(move || {
        context.authorize_operation(
            "source",
            "theme.get",
            &[
                PermissionRequirement::interface("theme"),
                PermissionRequirement {
                    category: kehto_runtime::PermissionCategory::Network,
                    domain: "theme".into(),
                    operation: "theme.get".into(),
                    scope: kehto_runtime::PermissionScope::origin("https://theme.example"),
                },
            ],
        )
    });
    waiting.recv_timeout(Duration::from_secs(5)).unwrap();
    test(&mut host, active, pending);
    release.send(()).unwrap();
    work.join().unwrap().unwrap();

    assert!(host.is_bound(active));
    assert!(host.can_mount(pending));
    assert!(host.accept_hello(pending));
    let replies = host.drain_deliveries();
    if block_policy {
        assert_eq!(replies.len(), 3);
        assert_eq!(replies[0].message["id"], "a");
        assert_eq!(replies[1].message["type"], "shell.init");
        assert_eq!(replies[2].message["id"], "b");
    } else {
        assert!(replies.is_empty());
    }
    assert!(host.drain_deliveries().is_empty());
}

#[test]
fn temporary_contention_delays_traffic_without_granting_or_revoking_the_other_window() {
    while_prompting(true, |host, active, pending| {
        assert!(!host.is_bound(active));
        assert!(host.is_live(active));
        assert_eq!(host.check_mount(pending), Err(ApprovalFailure::Busy));
        for message in [
            json!({"type":"theme.get","id":"a"}),
            json!({"type":"shell.ready"}),
            json!({"type":"theme.get","id":"b"}),
        ] {
            assert!(host.handle_message(active, &message).is_empty());
        }
        assert!(host.drain_deliveries().is_empty());
        assert!(host.is_live(active));
    });
}

#[test]
fn a_user_prompt_releases_the_policy_lock_and_unrelated_traffic_keeps_flowing() {
    while_prompting(false, |host, active, pending| {
        assert!(host.is_bound(active));
        assert!(host.can_mount(pending));
        let result = host.handle_message(active, &json!({"type":"theme.get","id":"a"}));
        assert_eq!(result[0].message["id"], "a");
    });
}

#[test]
fn contention_after_dispatch_keeps_a_channel_event_ahead_of_its_terminal_notice() {
    race_channel_send(PolicyRace::OnDelivery);
}

#[test]
fn contention_inside_the_filter_retries_once_without_repeating_hooks() {
    race_channel_send(PolicyRace::InFilter);
}

#[test]
fn releasing_a_deferred_channel_send_during_policy_contention_preserves_it() {
    race_channel_send(PolicyRace::OnRelease);
}

#[derive(Clone, Copy, PartialEq)]
enum PolicyRace {
    InFilter,
    OnRelease,
    OnDelivery,
}

fn race_channel_send(phase: PolicyRace) {
    // Park a real background policy check at a controlled point on the
    // request or delivery path. No timing assumptions or sleeps.
    let (begin, start) = channel();
    let (holding, wait) = channel();
    let (release, proceed) = channel();
    let (registered, context) = channel();
    let first = AtomicBool::new(true);
    let permissions = RuntimePermissions::new(PermissionAdapter {
        allowed: Some(Box::new(move |id, _, phase| {
            if id == "source"
                && phase == kehto_runtime::PermissionPhase::Operation
                && first.swap(false, Ordering::AcqRel)
            {
                holding.send(()).unwrap();
                proceed.recv_timeout(Duration::from_secs(8)).unwrap();
            }
            true
        })),
        prompt: Some(Box::new(|_| {
            ApprovalAnswer::Allow(PermissionLifetime::Session)
        })),
        ..Default::default()
    })
    .unwrap();
    let mut runtime = Runtime::new(RuntimeAdapter {
        permissions: Some(permissions),
        ..Default::default()
    });
    runtime.register_service("theme", Device(registered));
    let context = context.try_recv().unwrap();
    let work = thread::spawn(move || {
        start.recv_timeout(Duration::from_secs(8)).unwrap();
        context.authorize_operation(
            "source",
            "theme.get",
            &[PermissionRequirement::interface("theme")],
        )
    });
    let armed = Arc::new(AtomicBool::new(false));
    let probe = armed.clone();
    let mut pause = Some(move || {
        begin.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
    });
    let pause_filter = if phase == PolicyRace::OnDelivery {
        None
    } else {
        pause.take()
    };
    let (observed, observations) = channel();
    let (sent, handoffs) = channel();
    let (filtered, filters) = channel();
    let mut host = ShellBridge::with_options(
        runtime,
        ShellBridgeOptions {
            on_napplet_message: Some(Box::new(move |_, message| {
                if message["type"] == "inc.channel.emit" {
                    observed.send(()).unwrap();
                }
            })),
            on_send_to_napplet: Some(Box::new(move |window, message| {
                if message["type"] == "inc.channel.event" {
                    sent.send((window.to_owned(), message.clone())).unwrap();
                }
            })),
            filter_napplet_message: Some(Box::new(move |_, message| {
                if message["type"] == "inc.channel.emit" {
                    filtered.send(()).unwrap();
                    if let Some(start) = &pause_filter {
                        start();
                    } else {
                        armed.store(true, Ordering::Release);
                    }
                    if phase == PolicyRace::OnRelease {
                        return NappletMessageDecision::Defer;
                    }
                }
                NappletMessageDecision::Dispatch
            })),
            capabilities: CapabilityHooks {
                is_available: Some(Box::new(move |_| {
                    if probe.swap(false, Ordering::AcqRel) {
                        pause.as_ref().unwrap()();
                    }
                    true
                })),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let source = host
        .prepare_napplet("source", &artifact("theme"), ["theme"])
        .unwrap();
    assert!(host.accept_hello(source.frame_id));
    let doc = artifact("peer");
    let a = host.prepare_napplet("a", &doc, ["inc"]).unwrap().frame_id;
    let b = host.prepare_napplet("b", &doc, ["inc"]).unwrap().frame_id;
    assert!(host.accept_hello(a));
    assert!(host.accept_hello(b));
    let target = host.runtime_mut().get_inc_endpoint_id("b").unwrap();
    let open = host.handle_message(
        a,
        &json!({"type":"inc.channel.open","id":"hello","target":target}),
    );
    let channel = &open[0].message["channelId"];
    let emit = json!({"type":"inc.channel.emit","channelId":channel,"payload":"first"});
    assert!(host.handle_message(a, &emit).is_empty());
    if phase == PolicyRace::OnRelease {
        let release = host.release_deferred(a);
        assert_eq!(release.released, 1);
        assert!(release.deliveries.is_empty());
    }
    assert!(host.is_live(b));
    assert!(!host.is_bound(b));
    assert!(host.drain_deliveries().is_empty());
    assert!(handoffs.try_recv().is_err());
    release.send(()).unwrap();
    work.join().unwrap().unwrap();
    let mut replies = Vec::new();
    if phase != PolicyRace::OnDelivery {
        replies = host.drain_deliveries();
        assert_eq!(replies.len(), 1);
    }
    let close = json!({"type":"inc.channel.close","channelId":channel});
    let immediate = host.handle_message(a, &close);
    assert_eq!(immediate.iter().filter(|r| r.frame_id == a).count(), 1);
    if phase == PolicyRace::OnDelivery {
        assert_eq!(immediate.len(), 1);
    }
    replies.extend(immediate.into_iter().filter(|r| r.frame_id == b));
    replies.extend(host.drain_deliveries());
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0].message["type"], "inc.channel.event");
    assert_eq!(replies[0].message["payload"], "first");
    assert_eq!(
        handoffs.try_recv().unwrap(),
        ("b".into(), replies[0].message.clone())
    );
    assert_eq!(replies[1].message["type"], "inc.channel.closed");
    assert!(
        replies
            .iter()
            .all(|d| d.frame_id == b && host.can_deliver(d))
    );
    assert!(host.drain_deliveries().is_empty());
    assert_eq!(observations.try_iter().count(), 1);
    assert_eq!(filters.try_iter().count(), 1);
    assert!(handoffs.try_recv().is_err());
}

#[test]
fn delayed_events_never_follow_a_regrant_or_retargeted_frame_handle() {
    let mut host = create_shell_bridge(Runtime::default());
    let doc = artifact("theme");
    let first = host.prepare_napplet("a", &doc, ["theme"]).unwrap().frame_id;
    let second = host.prepare_napplet("b", &doc, ["theme"]).unwrap().frame_id;
    assert!(host.accept_hello(first));
    assert!(host.accept_hello(second));
    let mut response = host
        .handle_message(first, &json!({"type":"theme.get","id":"test"}))
        .remove(0);
    assert!(host.can_deliver(&response));
    response.frame_id = second;
    assert!(!host.can_deliver(&response));
    response.frame_id = first;
    let identity = OriginIdentity::from(&doc).identity();
    host.runtime_mut().revoke(&identity, "theme:read");
    host.runtime_mut().grant(&identity, "theme:read");
    assert!(host.is_bound(first));
    assert!(response.is_revoked());
    assert!(!host.can_deliver(&response));
    let fresh = host.handle_message(first, &json!({"type":"theme.get","id":"new"}));
    assert!(host.can_deliver(&fresh[0]));
}

#[test]
fn provider_withdrawal_during_a_request_does_not_queue_for_a_dead_frame() {
    let live = Arc::new(AtomicBool::new(true));
    let probe = live.clone();
    let mut host = ShellBridge::with_options(
        Runtime::default(),
        ShellBridgeOptions {
            filter_napplet_message: Some(Box::new(move |_, _| {
                live.store(false, Ordering::Release);
                NappletMessageDecision::Dispatch
            })),
            capabilities: CapabilityHooks {
                is_available: Some(Box::new(move |_| probe.load(Ordering::Acquire))),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let id = host
        .prepare_napplet("a", &artifact("theme"), ["theme"])
        .unwrap()
        .frame_id;
    assert!(host.accept_hello(id));
    assert!(
        host.handle_message(id, &json!({"type":"theme.get","id":"stale"}))
            .is_empty()
    );
    assert!(!host.is_live(id));
    assert!(host.drain_deliveries().is_empty());
}
