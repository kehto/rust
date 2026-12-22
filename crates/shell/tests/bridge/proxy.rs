//! Narrow, source-bound equivalents of the five web proxy factories.

use super::support;

use kehto_runtime::Runtime;
use kehto_shell::{
    FrameId, OriginIdentity, ShellBridge, create_identity_proxy, create_keys_proxy,
    create_media_proxy, create_notify_proxy, create_shell_bridge, create_theme_proxy,
};
use serde_json::json;
use support::artifact;

fn bridge() -> (ShellBridge, FrameId) {
    let mut bridge = create_shell_bridge(Runtime::default());
    let id = bridge
        .prepare_napplet(
            "window",
            &artifact("empty"),
            ["identity", "theme", "keys", "media", "notify"],
        )
        .unwrap()
        .frame_id;
    assert!(bridge.accept_hello(id));
    (bridge, id)
}

#[test]
fn proxies_dispatch_to_their_own_request_handlers() {
    let (mut bridge, id) = bridge();
    let identity = json!({"type":"identity.getPublicKey","id":"q1"});
    let theme = json!({"type":"theme.get","id":"t1"});
    assert!(
        create_identity_proxy(&mut bridge)
            .dispatch(id, &theme)
            .is_empty()
    );
    assert!(
        create_theme_proxy(&mut bridge)
            .dispatch(id, &identity)
            .is_empty()
    );
    let reply = create_identity_proxy(&mut bridge).dispatch(id, &identity);
    assert_eq!(
        reply[0].message,
        json!({"type":"identity.getPublicKey.result","id":"q1","pubkey":""})
    );
    assert_eq!(
        create_theme_proxy(&mut bridge).dispatch(id, &theme)[0].message["type"],
        "theme.get.result"
    );
    let keys =
        json!({"type":"keys.registerAction","id":"action","action":{"id":"save","label":"Save"}});
    assert_eq!(
        create_keys_proxy(&mut bridge).dispatch(id, &keys)[0].message["actionId"],
        "save"
    );
    let media = json!({"type":"media.session.create","id":"session","owner":"napplet"});
    assert_eq!(
        create_media_proxy(&mut bridge).dispatch(id, &media)[0].message["type"],
        "media.session.create.result"
    );
    let notify = json!({"type":"notify.permission.request","id":"permissions"});
    assert_eq!(
        create_notify_proxy(&mut bridge).dispatch(id, &notify)[0].message["type"],
        "notify.permission.result"
    );
}

#[test]
fn device_pushes_honor_action_direction_recipient_acl_and_frame_lifetime() {
    let (mut bridge, id) = bridge();
    let keys = json!({"type":"keys.action","actionId":"editor.save"});
    let media = json!({"type":"media.command","sessionId":"song","action":"play"});
    let notify = json!({"type":"notify.clicked","notificationId":"note"});
    assert_eq!(
        create_keys_proxy(&mut bridge)
            .emit(id, &keys)
            .unwrap()
            .message,
        keys
    );
    assert_eq!(
        create_media_proxy(&mut bridge)
            .emit(id, &media)
            .unwrap()
            .message,
        media
    );
    assert_eq!(
        create_notify_proxy(&mut bridge)
            .emit(id, &notify)
            .unwrap()
            .message,
        notify
    );
    for invalid in [
        media,
        notify,
        json!({"type":"keys.forward"}),
        json!({"type":"keys.registerAction.result"}),
        json!({}),
    ] {
        assert!(create_keys_proxy(&mut bridge).emit(id, &invalid).is_none());
    }
    let identity = OriginIdentity::from(&artifact("empty")).identity();
    assert!(bridge.runtime_mut().revoke(&identity, "keys:bind"));
    assert!(create_keys_proxy(&mut bridge).emit(id, &keys).is_none());
    bridge.runtime_mut().grant(&identity, "keys:bind");
    assert!(bridge.close_frame(id));
    assert!(create_keys_proxy(&mut bridge).emit(id, &keys).is_none());
}
