//! Exercise real service-side approval contention without sleeping.

use super::support::artifact;
use kehto_runtime::{
    ApprovalAnswer, ApprovalFailure, PermissionAdapter, PermissionLifetime, PermissionRequirement,
    Runtime, RuntimeAdapter, RuntimePermissions, ServiceDescriptor, ServiceHandler,
    ServiceRuntimeContext,
};
use kehto_shell::{ShellBridge, create_shell_bridge};
use serde_json::{Value, json};
use std::sync::mpsc::{Sender, channel};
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
        use std::sync::atomic::{AtomicBool, Ordering};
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
