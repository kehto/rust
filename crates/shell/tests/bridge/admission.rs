//! Verified NIP-5D launches with scoped runtime permissions and browser sources.

use super::support;

use kehto_runtime::{
    ApprovalAnswer, ApprovalPrompt, PermissionAdapter, PermissionAdmissionStatus,
    PermissionLifetime, Runtime, RuntimeAdapter, RuntimePermissions, SessionEntry,
};
use kehto_services::{ResourceResponse, ResourceServiceOptions, create_resource_service};
use kehto_shell::{
    BrowserAdmissionOmission, BrowserAdmissionRequest, BrowserLaunchMode, BrowserRemoteSource,
    ProjectionError, ShellBridge, ShellError, admit_browser_document, create_shell_bridge,
};
use serde_json::json;
use std::sync::mpsc::channel;
use support::artifact;

#[test]
fn temporary_block_between_approval_and_hello_requires_fresh_authorization() {
    let doc = artifact("theme");
    let identity = kehto_shell::OriginIdentity::from(&doc).identity();
    let mut bridge = scoped(|_| ApprovalAnswer::Allow(PermissionLifetime::Session));
    let pending = bridge.prepare_napplet("a", &doc, ["theme"]).unwrap();
    bridge.runtime_mut().block(&identity);
    bridge.runtime_mut().unblock(&identity);
    assert!(!bridge.accept_hello(pending.frame_id));
    let new = bridge.prepare_napplet("a", &doc, ["theme"]).unwrap();
    assert!(bridge.accept_hello(new.frame_id));
}

fn scoped(prompt: impl FnMut(&ApprovalPrompt) -> ApprovalAnswer + Send + 'static) -> ShellBridge {
    let permissions = RuntimePermissions::new(PermissionAdapter {
        prompt: Some(Box::new(prompt)),
        ..Default::default()
    })
    .unwrap();
    create_shell_bridge(Runtime::new(RuntimeAdapter {
        permissions: Some(permissions),
        ..Default::default()
    }))
}

fn source() -> BrowserRemoteSource {
    BrowserRemoteSource {
        directive: "img-src".into(),
        origin: "https://images.example".into(),
    }
}

#[test]
fn withdrawing_a_provider_inside_an_approval_prompt_never_returns_executable_html() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let connected = Arc::new(AtomicBool::new(true));
    let provider = connected.clone();
    let permissions = RuntimePermissions::new(PermissionAdapter {
        prompt: Some(Box::new(move |_| {
            connected.store(false, Ordering::Release);
            ApprovalAnswer::Allow(PermissionLifetime::Session)
        })),
        ..Default::default()
    })
    .unwrap();
    let runtime = Runtime::new(RuntimeAdapter {
        permissions: Some(permissions),
        ..Default::default()
    });
    let mut bridge = ShellBridge::with_options(
        runtime,
        kehto_shell::ShellBridgeOptions {
            capabilities: kehto_shell::CapabilityHooks {
                is_available: Some(Box::new(move |domain| {
                    domain != "theme" || provider.load(Ordering::Acquire)
                })),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    assert_eq!(
        bridge
            .prepare_napplet("a", &artifact("theme"), ["theme"])
            .unwrap_err(),
        ShellError::AdmissionUnavailable
    );
    assert!(bridge.origin_registry().get_frame_id("a").is_none());
    assert_eq!(
        bridge
            .runtime_mut()
            .with_permissions(|p| p.is_source_active("a")),
        Some(false)
    );
}

#[test]
fn pending_approvals_die_on_close_and_replacement_must_prompt_again() {
    let (send, seen) = channel();
    let mut bridge = scoped(move |prompt| {
        let domain = prompt.missing[0].domain.clone();
        send.send(domain.clone()).unwrap();
        if domain == "storage" {
            ApprovalAnswer::Deny(PermissionLifetime::Once)
        } else {
            ApprovalAnswer::Allow(PermissionLifetime::Session)
        }
    });
    let doc = artifact("theme");
    let launch =
        || BrowserAdmissionRequest::new("a", &doc, ["theme", "shell", "storage", "identity"]);
    let pending = admit_browser_document(&mut bridge, launch()).unwrap();
    assert_eq!(seen.try_iter().collect::<Vec<_>>(), ["theme", "storage"]);
    assert_eq!(pending.environment.capabilities.domains, ["shell", "theme"]);
    assert!(bridge.close_frame(pending.frame_id));
    let active = bridge
        .runtime_mut()
        .with_permissions(|p| p.is_source_active("a"));
    assert_eq!(active, Some(false));
    let frame = admit_browser_document(&mut bridge, launch())
        .unwrap()
        .frame_id;
    assert_eq!(seen.try_iter().collect::<Vec<_>>(), ["theme", "storage"]);
    assert!(bridge.accept_hello(frame));
    let theme = bridge.handle_message(frame, &json!({"type":"theme.get","id":"x"}));
    assert_eq!(theme[0].message["type"], "theme.get.result");
    assert!(
        bridge
            .handle_message(frame, &json!({"type":"storage.keys","id":"k"}))
            .is_empty()
    );
    assert!(
        bridge
            .handle_message(frame, &json!({"type":"identity.getPublicKey","id":"u"}))
            .is_empty()
    );
    let ready = bridge.handle_message(frame, &json!({"type":"shell.ready"}));
    assert_eq!(
        ready[0].message["capabilities"]["domains"],
        json!(["shell", "theme"])
    );
    assert!(seen.try_recv().is_err());
    bridge.runtime_mut().with_permissions(|p| p.retire("a"));
    assert!(!bridge.is_bound(frame));
    assert!(bridge.drain_deliveries().is_empty());
    assert_eq!(bridge.origin_registry().get_frame_id("a"), None);
}

#[test]
fn denial_unavailability_and_stale_preparation_leave_no_live_registration() {
    let doc = artifact("theme");
    let launch = || BrowserAdmissionRequest::new("a", &doc, ["theme"]);
    let mut direct = create_shell_bridge(Runtime::default());
    assert_eq!(
        admit_browser_document(&mut direct, launch()).unwrap_err(),
        ShellError::AdmissionUnavailable
    );
    let mut denied = scoped(|_| ApprovalAnswer::Deny(PermissionLifetime::Once));
    assert_eq!(
        admit_browser_document(&mut denied, launch()).unwrap_err(),
        ShellError::Admission {
            status: PermissionAdmissionStatus::Denied,
            denied_required: vec!["theme".into()]
        }
    );
    assert!(denied.origin_registry().get_frame_id("a").is_none());
    let mut bridge = scoped(|_| ApprovalAnswer::Allow(PermissionLifetime::Session));
    let id = admit_browser_document(&mut bridge, launch())
        .unwrap()
        .frame_id;
    bridge.runtime_mut().with_permissions(|p| p.retire("a"));
    assert!(!bridge.accept_hello(id));
    assert!(!bridge.runtime().session_registry().is_registered("a"));
    let token = bridge.runtime_mut().register_session(
        SessionEntry::new("a", doc.d_tag(), doc.artifact_hash())
            .with_manifest_key(doc.catalog_id()),
    );
    assert!(bridge.runtime().is_current(&token));
    assert_eq!(
        admit_browser_document(&mut bridge, launch()).unwrap_err(),
        ShellError::AdmissionUnavailable
    );
    assert!(bridge.runtime().is_current(&token));
}

#[test]
fn malformed_markup_and_non_origin_sources_never_trigger_a_prompt() {
    let (send, seen) = channel();
    let mut bridge = scoped(move |_| {
        send.send(()).unwrap();
        ApprovalAnswer::Allow(PermissionLifetime::Session)
    });
    assert_eq!(
        bridge
            .prepare_napplet("a", &artifact("nested"), ["theme"])
            .unwrap_err(),
        ShellError::Projection(ProjectionError::NestedContext)
    );
    let doc = artifact("theme");
    let mut request = BrowserAdmissionRequest::new("a", &doc, ["theme"]);
    let mut invalid = source();
    invalid.origin.push_str("/path");
    request.remote_sources.push(invalid);
    assert_eq!(
        admit_browser_document(&mut bridge, request).unwrap_err(),
        ShellError::Projection(ProjectionError::InvalidOrigin)
    );
    assert!(seen.try_recv().is_err());
    assert!(bridge.origin_registry().get_frame_id("a").is_none());
}

#[test]
fn direct_access_and_resource_are_mutually_exclusive_even_with_an_approved_service() {
    let (send, seen) = channel();
    let mut bridge = scoped(move |prompt| {
        send.send(prompt.missing[0].operation.clone()).unwrap();
        ApprovalAnswer::Allow(PermissionLifetime::Session)
    });
    bridge.runtime_mut().register_service(
        "resource",
        create_resource_service(ResourceServiceOptions::new(|_, _| {
            Ok(ResourceResponse::classified(b"document", "text/plain"))
        })),
    );
    let required = artifact("resource");
    let request = || BrowserAdmissionRequest::new("a", &required, ["resource", "shell"]);
    let mut incompatible = request();
    incompatible.remote_sources.push(source());
    assert_eq!(
        admit_browser_document(&mut bridge, incompatible).unwrap_err(),
        ShellError::Incompatible
    );
    assert!(seen.try_recv().is_err());
    let mediated = admit_browser_document(&mut bridge, request()).unwrap();
    assert_eq!(mediated.mode, BrowserLaunchMode::MediatedResource);
    assert_eq!(mediated.environment.services, ["resource"]);
    assert!(mediated.omitted_optional.is_empty());
    assert!(bridge.accept_hello(mediated.frame_id));
    let init = bridge.handle_message(mediated.frame_id, &json!({"type":"shell.ready"}));
    assert_eq!(init[0].message["services"], json!(["resource"]));
    assert_eq!(seen.try_recv().unwrap(), "access");
    let doc = artifact("optional");
    let mut optional = BrowserAdmissionRequest::new("b", &doc, ["resource", "shell"]);
    optional.remote_sources.push(source());
    let direct = admit_browser_document(&mut bridge, optional).unwrap();
    assert_eq!(direct.mode, BrowserLaunchMode::DirectNetwork);
    assert_eq!(direct.environment.capabilities.domains, ["shell"]);
    assert!(direct.environment.services.is_empty());
    assert_eq!(
        direct.omitted_optional,
        [BrowserAdmissionOmission::DirectNetworkExcludesResource]
    );
    assert!(
        direct
            .srcdoc
            .contains("img-src data: blob: https://images.example")
    );
    assert!(bridge.accept_hello(direct.frame_id));
    assert!(
        bridge
            .handle_message(
                direct.frame_id,
                &json!({"type":"resource.info","id":"info"})
            )
            .is_empty()
    );
    assert_eq!(seen.try_iter().collect::<Vec<_>>(), ["network.img-src"]);
}

#[test]
fn validate_delayed_insertion_and_revoke_pending_documents_during_poll() {
    let doc = artifact("theme");
    let mut bridge = scoped(|_| ApprovalAnswer::Allow(PermissionLifetime::Session));
    let prepare = |b: &mut ShellBridge| b.prepare_napplet("a", &doc, ["theme"]).unwrap().frame_id;
    let pending = prepare(&mut bridge);
    assert!(bridge.can_mount(pending));
    bridge.runtime_mut().with_permissions(|p| p.retire("a"));
    assert!(!bridge.can_mount(pending));
    assert!(!bridge.accept_hello(pending));
    let other = prepare(&mut bridge);
    bridge.runtime_mut().with_permissions(|p| p.retire("a"));
    bridge.drain_deliveries();
    assert!(bridge.origin_registry().get_identity(other).is_none());
    let latest = prepare(&mut bridge);
    assert!(bridge.accept_hello(latest));
    assert!(!bridge.can_mount(latest));
    assert!(bridge.is_bound(latest));
}

#[test]
fn withdrawing_a_required_service_before_mount_retires_its_provisional_grants() {
    let mut bridge = scoped(|_| ApprovalAnswer::Allow(PermissionLifetime::Session));
    bridge.runtime_mut().register_service(
        "resource",
        create_resource_service(ResourceServiceOptions::new(|_, _| {
            Ok(ResourceResponse::classified(b"document", "text/plain"))
        })),
    );
    let doc = artifact("resource");
    let frame = bridge
        .prepare_napplet("a", &doc, ["resource"])
        .unwrap()
        .frame_id;
    bridge.runtime_mut().unregister_service("resource");
    assert!(!bridge.can_mount(frame));
    assert!(!bridge.accept_hello(frame));
    assert_eq!(
        bridge
            .runtime_mut()
            .with_permissions(|p| p.is_source_active("a")),
        Some(false)
    );
}

#[test]
fn losing_a_service_or_its_host_permission_after_projection_cancels_the_handoff() {
    use std::sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    };
    let status = Arc::new(AtomicU8::new(0));
    let available = status.clone();
    let granted = status.clone();
    let mut runtime = Runtime::default();
    runtime.register_service(
        "resource",
        create_resource_service(ResourceServiceOptions::new(|_, _| {
            Ok(ResourceResponse::classified(b"document", "text/plain"))
        })),
    );
    let capabilities = kehto_shell::CapabilityHooks {
        is_available: Some(Box::new(move |d| {
            d != "resource" || available.load(Ordering::Acquire) != 1
        })),
        resolve_environment: Some(Box::new(move |_, env| {
            let mut grants = env.clone();
            if granted.load(Ordering::Acquire) == 2 {
                grants.services.clear();
            }
            grants
        })),
        ..Default::default()
    };
    let mut bridge = ShellBridge::with_options(
        runtime,
        kehto_shell::ShellBridgeOptions {
            capabilities,
            ..Default::default()
        },
    );
    for state in [1, 2] {
        let doc = artifact("resource");
        let frame = bridge
            .prepare_napplet("a", &doc, ["resource"])
            .unwrap()
            .frame_id;
        assert!(bridge.can_mount(frame));
        status.store(state, Ordering::Release);
        assert!(!bridge.accept_hello(frame));
        assert!(bridge.origin_registry().get_frame_id("a").is_none());
        status.store(0, Ordering::Release);
    }
}
