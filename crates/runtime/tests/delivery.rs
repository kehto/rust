//! Delayed transport handoff after capability and provider changes.

use kehto_runtime::{
    DeliveryLease, PermissionAdapter, PermissionRuleAction, Runtime, RuntimeAdapter,
    RuntimePermissions, ServiceDescriptor, ServiceHandler, SessionEntry,
};
use serde_json::{Value, json};

fn source(window: &str) -> SessionEntry {
    SessionEntry::new(window, window, "b".repeat(64))
        .with_domains(["storage", "theme", "keys", "inc", "probe"])
        .with_manifest_key(format!("nip5d:35129:{}:{window}", "a".repeat(64)))
}

#[test]
fn revocation_follows_each_capability_even_after_regrant() {
    let mut runtime = Runtime::default();
    let entry = source("tab");
    let who = entry.identity();
    let token = runtime.register_session(entry.clone());
    let set = json!({"type":"storage.set","key":"pref","value":"dark","id":"write"});
    let get = json!({"type":"storage.get","key":"pref","id":"read"});
    let saved = runtime.handle_bound_message(&token, &set).remove(0);
    let value = runtime.handle_bound_message(&token, &get).remove(0);
    let lease: DeliveryLease = value.lease();
    assert_eq!(lease, value.lease());
    assert_ne!(lease, saved.lease());
    assert!(!value.is_revoked());
    assert!(runtime.revoke(&who, "state:read"));
    assert!(!saved.is_revoked());
    assert!(value.is_revoked());
    let denial = runtime.handle_bound_message(&token, &get).remove(0);
    assert_eq!(denial.message["error"], "denied: state:read");
    assert!(!denial.is_revoked());
    runtime.grant(&who, "state:read");
    assert!(lease.is_revoked());

    let action = runtime
        .send_to_eligible_napplet(
            "tab",
            &json!({
                "type":"keys.action","actionId":"play"
            }),
        )
        .unwrap();
    let monitor = action.lease();
    runtime.revoke(&who, "keys:bind");
    assert!(
        std::thread::spawn(move || monitor.is_revoked())
            .join()
            .unwrap()
    );
    assert!(!saved.is_revoked());
    runtime.register_session(entry);
    assert!(saved.is_revoked());
}

struct Provider;
impl ServiceHandler for Provider {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("probe", "1")
    }

    fn handle_message(&mut self, _: &str, _: &Value, _: &mut dyn FnMut(Value)) {}

    fn push_capabilities(&self) -> kehto_runtime::MessageCapabilities {
        [("probe.changed".into(), Some("theme:read".into()))].into()
    }
}

#[test]
fn extension_withdrawal_and_provider_replacement_revoke_only_their_own_pushes() {
    let mut runtime = Runtime::default();
    let first = source("one");
    let who = first.identity();
    runtime.register_session(first);
    runtime.register_session(source("two"));
    runtime.register_service("probe", Provider);
    let push = json!({"type":"probe.changed"});
    let first = runtime.send_to_eligible_napplet("one", &push).unwrap();
    let second = runtime.send_to_eligible_napplet("two", &push).unwrap();
    runtime.revoke(&who, "theme:read");
    assert!(first.is_revoked());
    assert!(!second.is_revoked());
    runtime.register_service("probe", Provider);
    assert!(second.is_revoked());
    let current = runtime.send_to_eligible_napplet("two", &push).unwrap();
    runtime.block(&source("two").identity());
    assert!(current.is_revoked());
}

#[test]
fn scoped_invalidation_cancels_already_drained_responses() {
    let policy = RuntimePermissions::new(PermissionAdapter {
        default_decision: Some(Box::new(|_, _| PermissionRuleAction::Allow)),
        ..Default::default()
    })
    .unwrap();
    let mut runtime = Runtime::new(RuntimeAdapter {
        permissions: Some(policy),
        ..Default::default()
    });
    let token = runtime.register_session(source("tab"));
    let request = json!({"type":"theme.get","id":"theme"});
    let reply = runtime.handle_bound_message(&token, &request).remove(0);
    assert!(!reply.is_revoked());
    runtime.with_permissions(|p| p.clear()).unwrap();
    assert!(reply.is_revoked());
    let current = runtime.handle_bound_message(&token, &request).remove(0);
    assert!(!current.is_revoked());
    runtime.destroy();
    assert!(current.is_revoked());
}

#[test]
fn channel_lifecycle_notices_survive_acl_withdrawal_and_end_with_the_port() {
    let mut runtime = Runtime::default();
    let sender = runtime.register_session(source("one"));
    let peer = source("two");
    let who = peer.identity();
    let receiver = runtime.register_session(peer);
    let endpoint = runtime.get_inc_endpoint_id("two").unwrap();
    let open = json!({"type":"inc.channel.open","id":"x","target":endpoint});
    let delivery = runtime.handle_bound_message(&sender, &open);
    assert_eq!(delivery[0].message["type"], "inc.channel.opened");
    assert_eq!(delivery[1].message["type"], "inc.channel.open.result");
    assert_eq!(delivery[1].message["id"], "x");
    assert_eq!(
        delivery[1].message["channelId"],
        delivery[0].message["channelId"]
    );
    assert!(runtime.revoke(&source("one").identity(), "relay:read"));
    assert!(runtime.revoke(&who, "relay:read"));
    let terminal = runtime.poll();
    assert_eq!(terminal.len(), 2);
    let close = terminal
        .iter()
        .find(|notice| notice.token == receiver)
        .unwrap();
    assert_eq!(close.message["type"], "inc.channel.closed");
    assert!(!delivery[0].is_revoked());
    assert!(!delivery[1].is_revoked());
    assert!(terminal.iter().all(|notice| !notice.is_revoked()));
    assert!(
        terminal
            .iter()
            .all(|notice| notice.message["channelId"] == delivery[1].message["channelId"])
    );
    runtime.destroy_bound_window(&sender);
    assert!(delivery[1].is_revoked());
    runtime.grant(&who, "relay:read");
    runtime.revoke(&who, "relay:read");
    assert!(!close.is_revoked());
    runtime.destroy_bound_window(&receiver);
    assert!(close.is_revoked());
}

#[test]
fn legacy_limits_apply_on_channel_open_and_never_delay_traffic_or_close() {
    use kehto_rate_limit::legacy::{NappletPolicy, create_firewall_state};
    let mut firewall = create_firewall_state(None);
    firewall.set_policy("one", NappletPolicy::Allow);
    let mut runtime = Runtime::new(RuntimeAdapter {
        legacy_firewall: Some(Box::new(firewall)),
        ..Default::default()
    });
    let sender = runtime.register_session(source("one"));
    let receiver = runtime.register_session(source("two"));
    let endpoint = runtime.get_inc_endpoint_id("two").unwrap();
    let open = json!({"type":"inc.channel.open","id":"x","target":endpoint});
    let channel = runtime.handle_bound_message(&sender, &open)[0].message["channelId"].clone();
    runtime
        .legacy_firewall()
        .unwrap()
        .set_policy("one", NappletPolicy::Deny);
    assert!(runtime.handle_bound_message(&sender, &open)[0].message["error"].is_string());
    for kind in ["inc.channel.emit", "inc.channel.broadcast"] {
        let event = json!({"type":kind,"channelId":channel,"payload":{"command":"play"}});
        let delivered = runtime.handle_bound_message(&sender, &event);
        assert_eq!(delivered.len(), 1);
        assert_eq!(delivered[0].token, receiver);
        assert_eq!(delivered[0].message["type"], "inc.channel.event");
    }
    let close = json!({"type":"inc.channel.close","channelId":channel});
    let terminal = runtime.handle_bound_message(&sender, &close);
    assert_eq!(terminal.len(), 2);
    assert!(
        terminal
            .iter()
            .all(|delivery| delivery.message["type"] == "inc.channel.closed")
    );
    assert!(runtime.handle_bound_message(&sender, &close).is_empty());
}
