//! Web hook configuration works with verified sources from a shell bridge.

use super::support::artifact;
use kehto_shell::{
    AclChecker, Identity, IdentityResolver, NapEnforceConfig, NappletMessage, OriginIdentity,
    Runtime, ShellBridge, create_nap_enforce_gate_with, create_shell_bridge,
};
use serde_json::json;

fn reads_theme(bridge: &ShellBridge, window: &str, message: &NappletMessage) -> bool {
    let resolve: IdentityResolver<'_> = Box::new(|slot| {
        let registry = bridge.origin_registry();
        let frame = registry.get_frame_id(slot)?;
        if !bridge.is_bound(frame) {
            return None;
        }
        Some(registry.get_identity(frame)?.identity())
    });
    let check_acl: AclChecker<'_> = Box::new(|_, tag, hash, capability| {
        !hash.is_empty()
            && bridge
                .runtime()
                .check_acl(&Identity::new(tag, hash), capability)
    });
    let mut check = create_nap_enforce_gate_with(NapEnforceConfig {
        resolve_identity_by_window_id: resolve,
        check_acl,
        on_acl_check: None,
    });
    check(window, "theme:read", Some(message)).allowed
}

#[test]
fn standalone_checks_follow_the_bound_slot_and_its_current_grants() {
    let mut bridge = create_shell_bridge(Runtime::default());
    let doc = artifact("theme");
    let id = bridge
        .prepare_napplet("view", &doc, ["theme"])
        .unwrap()
        .frame_id;
    let request = json!({"type":"theme.get", "id":"one", "windowId":"view"});
    assert!(!reads_theme(&bridge, "view", &request));
    assert!(bridge.accept_hello(id));
    assert!(reads_theme(&bridge, "view", &request));
    assert!(!reads_theme(&bridge, "unknown", &request));
    let identity = OriginIdentity::from(&doc).identity();
    assert!(bridge.runtime_mut().revoke(&identity, "theme:read"));
    assert!(!reads_theme(&bridge, "view", &request));
    assert!(bridge.runtime_mut().grant(&identity, "theme:read"));
    assert!(reads_theme(&bridge, "view", &request));
    assert!(bridge.close_frame(id));
    assert!(!reads_theme(&bridge, "view", &request));
}
