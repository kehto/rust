//! Expected strings from web approval-failure.test.ts, cce65053.

use kehto_runtime::ApprovalFailure::*;
use kehto_services::{LegacyWarning, approval_failure, is_approval_denial, permissions_enabled};
use std::sync::{Arc, Mutex};

#[test]
fn separates_denials_from_host_capacity_and_availability() {
    for (status, wire, denied) in [
        (Denied, "policy denied", true),
        (Cancelled, "policy denied", true),
        (Capacity, "approval capacity reached", false),
        (Busy, "approval busy", false),
        (Unavailable, "approval unavailable", false),
    ] {
        assert_eq!(approval_failure(status, "policy denied"), wire);
        assert_eq!(is_approval_denial(status), denied);
    }
    assert!(!permissions_enabled(None));
}

#[test]
fn diagnostics_are_scoped_to_the_owner_and_silent_until_use() {
    const MESSAGE: &str = "[FW-NOTIFY-LEGACY-001] Attach RuntimeAdapter.permissions for approved notification effects. Warning once per service instance.";
    let calls = Arc::new(Mutex::new(Vec::new()));
    for index in 0..2 {
        let sink = calls.clone();
        let mut warning = LegacyWarning::new().with_sink(move |line| {
            sink.lock().unwrap().push(line.to_owned());
        });
        assert_eq!(calls.lock().unwrap().len(), index);
        warning.warn_once(MESSAGE);
        warning.warn_once(MESSAGE);
    }
    assert_eq!(*calls.lock().unwrap(), [MESSAGE, MESSAGE]);
    LegacyWarning::default().warn_once(MESSAGE);
}

use kehto_firewall::PermissionCategory;
use kehto_runtime::{
    ApprovalAnswer, PermissionAdapter, PermissionAdmissionRequest, PermissionLifetime, Runtime,
    RuntimeAdapter, RuntimePermissions, SessionEntry,
};
use kehto_services::{
    IdentityServiceOptions, KeysServiceOptions, Theme, create_identity_service,
    create_keys_service, create_theme_service,
};
use serde_json::json;

pub(super) fn scoped_runtime(domains: &[&str], allow_effects: bool) -> Runtime {
    let permissions = RuntimePermissions::new(PermissionAdapter {
        prompt: Some(Box::new(move |prompt| {
            if allow_effects
                || prompt
                    .missing
                    .iter()
                    .all(|scope| scope.category == PermissionCategory::Interface)
            {
                ApprovalAnswer::Allow(PermissionLifetime::Session)
            } else {
                ApprovalAnswer::Deny(PermissionLifetime::Once)
            }
        })),
        ..Default::default()
    })
    .unwrap();
    let mut runtime = Runtime::new(RuntimeAdapter {
        permissions: Some(permissions),
        ..Default::default()
    });
    let source = SessionEntry::new("editor", "editor", "a".repeat(64))
        .with_manifest_key(format!("nip5d:15129:{}", "b".repeat(64)))
        .with_domains(domains.iter().copied());
    let domains: Vec<_> = domains.iter().map(|domain| domain.to_string()).collect();
    let admission = runtime
        .prepare_admission_for(
            "editor",
            &source.identity(),
            source.permission_principal.clone().unwrap(),
            &PermissionAdmissionRequest {
                available: domains.clone(),
                required: domains,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(admission.is_admitted(), "{admission:?}");
    runtime
        .register_admitted_session(source, &admission)
        .unwrap();
    runtime
}

#[test]
fn resource_denials_protect_the_active_account_and_global_shortcuts() {
    let mut runtime = scoped_runtime(&["identity", "keys"], false);
    let account = create_identity_service(IdentityServiceOptions::new(|| {
        panic!("no account lookup before approval")
    }));
    runtime.register_service("identity", account);
    runtime.register_service("keys", create_keys_service(KeysServiceOptions::default()));
    let response =
        runtime.handle_message("editor", &json!({"type":"identity.getPublicKey","id":"p"}));
    assert_eq!(
        response[0].message,
        json!({"type":"identity.getPublicKey.result","id":"p","pubkey":""})
    );
    let response =
        runtime.handle_message("editor", &json!({"type":"identity.getProfile","id":"p"}));
    assert_eq!(response[0].message["error"], "policy denied");
    let response=runtime.handle_message("editor",&json!({"type":"keys.registerAction","id":"p","action":{"id":"save","label":"Save","defaultKey":"Ctrl+S"}}));
    assert_eq!(response[0].message["error"], "policy denied");
}

#[test]
fn theme_updates_reach_only_live_eligible_sessions() {
    let mut runtime = Runtime::default();
    let mut theme = create_theme_service(Theme::default());
    runtime.register_service("theme", theme.clone());
    let bound = runtime.register_session(
        SessionEntry::new("chat", "chat", "a".repeat(64)).with_domains(["theme"]),
    );
    runtime.register_session(
        SessionEntry::new("private", "files", "b".repeat(64)).with_domains(["config"]),
    );
    let msg = json!({"type":"theme.get","id":"g"});
    let response = runtime.handle_bound_message(&bound, &msg);
    assert_eq!(response[0].message["theme"], json!(Theme::default()));
    let push = theme.publish_theme(Theme::new("#fff", "#000", "#333"));
    let deliveries = runtime.drain_deliveries();
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].token, bound);
    assert_eq!(deliveries[0].message, push);
    runtime.destroy_window("chat");
    assert_eq!(
        super::dispatch(&mut theme, "chat", msg)[0]["error"],
        "policy denied"
    );
    theme.publish_theme(Theme::default());
    assert!(runtime.drain_deliveries().is_empty());
    runtime.unregister_service("theme");
}
