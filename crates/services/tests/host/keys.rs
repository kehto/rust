use super::dispatch;
use kehto_runtime::ServiceHandler;
use kehto_services::{
    HostKeyEvent, HostKeysBridge, KeyChord, KeyListener, KeyUnsubscribe, KeysService,
    KeysServiceOptions, create_keys_service,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

fn register(keys: &mut KeysService, window: &str, action: &str, hint: &str) -> Vec<Value> {
    dispatch(
        keys,
        window,
        json!({"type":"keys.registerAction", "id":"req-7", "action":{
            "id":action, "label":"Save","defaultKey":hint
        }}),
    )
}

fn ctrl(key: &str) -> HostKeyEvent {
    HostKeyEvent {
        key: key.into(),
        code: format!("Key{}", key.to_uppercase()),
        ctrl_key: true,
        ..Default::default()
    }
}

fn drain(keys: &mut KeysService) -> Vec<(String, Value)> {
    let mut pushes = Vec::new();
    keys.drain_messages(&mut |window, reply| pushes.push((window.into(), reply)));
    pushes
}

#[test]
fn normalize_aliases_without_breaking_browser_shortcuts() {
    for (raw, canonical) in [
        ("shift+Option+Control+cmd+k", "Alt+Ctrl+Shift+Meta+K"),
        ("win++F2", "Meta+F2"),
        ("super+v", "Meta+V"),
        ("Ctrl+Ctrl+S", "Ctrl+S"),
    ] {
        assert_eq!(raw.parse::<KeyChord>().unwrap().to_string(), canonical);
    }
    for chord in [
        "Tab",
        "Shift+Tab",
        "Escape",
        "Ctrl+w",
        "Command+t",
        "Alt+ArrowLeft",
        "Alt+ArrowRight",
    ] {
        assert!(chord.parse::<KeyChord>().unwrap().is_reserved());
    }
    for invalid in ["", "Ctrl+", "Chrome+Y"] {
        assert!(invalid.parse::<KeyChord>().is_err());
    }
}

#[test]
fn one_owner_even_when_windows_or_actions_share_a_shortcut() {
    // PR 9, f3292a1 supersedes web cce65053 on collisions.
    let mut keys = create_keys_service(KeysServiceOptions::default());
    let input = keys.input();
    assert_eq!(register(&mut keys, "editor", "save", "Ctrl+S").len(), 2);
    assert_eq!(register(&mut keys, "editor", "save", "Ctrl+S").len(), 1);
    for (window, id) in [("reader", "save"), ("editor", "rename")] {
        assert_eq!(
            register(&mut keys, window, id, "control+s"),
            [json!({"type":"keys.registerAction.result","id":"req-7","actionId":id})]
        );
    }
    let mut repeated = ctrl("s");
    repeated.repeat = true;
    assert!(!input.key_down(repeated));
    assert!(input.key_down(ctrl("s")));
    assert_eq!(
        drain(&mut keys),
        [(
            "editor".into(),
            json!({"type":"keys.action","actionId":"save"})
        )]
    );
    assert!(input.key_down(ctrl("s")));
    keys.on_window_destroyed("editor");
    assert_eq!(register(&mut keys, "reader", "save", "Ctrl+S").len(), 2);
    assert!(drain(&mut keys).is_empty());
    keys.on_capability_revoked("reader", Some("state:read"));
    assert!(input.key_down(ctrl("s")));
    keys.on_capability_revoked("reader", Some("keys:bind"));
    assert!(!input.key_down(ctrl("s")));
    assert!(drain(&mut keys).is_empty());
}

#[test]
fn forwarding_is_private_to_the_host_and_reserved_chords_are_host_only() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let output = seen.clone();
    let mut keys = create_keys_service(KeysServiceOptions {
        reserved_chords: vec!["Ctrl+K".parse().unwrap()],
        on_forward: Some(Arc::new(move |event| output.lock().unwrap().push(event))),
        ..Default::default()
    });
    let input = keys.input();
    assert_eq!(register(&mut keys, "editor", "save", "Ctrl+S").len(), 2);
    assert_eq!(register(&mut keys, "reader", "search", "Ctrl+K").len(), 1);
    assert!(input.key_down(ctrl("k")));
    assert!(!input.key_down(ctrl("f")));
    assert!(drain(&mut keys).is_empty());
    let forward = json!({"type":"keys.forward","key":"s","code":"KeyS","ctrl":true,"alt":false,"meta":false,"shift":false});
    for message in [
        forward,
        json!({"type":"keys.forward"}),
        json!({"type":"keys.action","actionId":"save"}),
    ] {
        assert!(dispatch(&mut keys, "reader", message).is_empty());
    }
    assert!(drain(&mut keys).is_empty());
    assert_eq!(*seen.lock().unwrap(), [ctrl("k"), ctrl("s")]);
    let replies = register(&mut keys, "editor", "save", "Ctrl+K");
    assert_eq!(replies[1], json!({"type":"keys.bindings","bindings":[]}));
    keys.on_unregistered();
    assert!(!input.key_down(ctrl("k")));
    assert!(register(&mut keys, "editor", "save", "Ctrl+S").is_empty());
}

#[derive(Clone, Default)]
struct Platform {
    listeners: Arc<Mutex<Vec<KeyListener>>>,
    removed: Arc<Mutex<Vec<String>>>,
}

impl HostKeysBridge for Platform {
    fn subscribe(&mut self, chord: &str, listener: KeyListener) -> Result<KeyUnsubscribe, String> {
        if chord == "Ctrl+Y" {
            return Err("unavailable".into());
        }
        self.listeners.lock().unwrap().push(listener);
        let removed = self.removed.clone();
        let chord = chord.to_string();
        Ok(Box::new(move || removed.lock().unwrap().push(chord)))
    }
}

#[test]
fn rebind_is_atomic_and_stale_bridge_callbacks_are_dropped() {
    let host = Platform::default();
    let mut keys = create_keys_service(KeysServiceOptions {
        host_bridge: Some(Box::new(host.clone())),
        ..Default::default()
    });
    register(&mut keys, "editor", "save", "Ctrl+S");
    assert_eq!(
        register(&mut keys, "editor", "save", "Ctrl+Y")[0]["error"],
        "bridge subscribe failed: unavailable"
    );
    let listener = host.listeners.lock().unwrap()[0].clone();
    listener(ctrl("s"));
    listener(ctrl("x"));
    listener(HostKeyEvent {
        repeat: true,
        ..ctrl("s")
    });
    assert_eq!(drain(&mut keys).len(), 1);
    register(&mut keys, "editor", "save", "Ctrl+P");
    listener(ctrl("s"));
    assert!(drain(&mut keys).is_empty());
    register(&mut keys, "other", "search", "Ctrl+S");
    for _ in 0..300 {
        listener(ctrl("s"));
    }
    let active = host.listeners.lock().unwrap()[2].clone();
    active(ctrl("s"));
    let delivered = drain(&mut keys);
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].0, "other");
    assert_eq!(delivered[0].1["actionId"], "search");
    keys.destroy();
    keys.destroy();
    assert_eq!(
        *host.removed.lock().unwrap(),
        ["Ctrl+S", "Ctrl+P", "Ctrl+S"]
    );
}

#[test]
fn malformed_action_and_missing_default_key() {
    let mut keys = create_keys_service(KeysServiceOptions::default());
    assert!(
        register(&mut keys, "editor", "save", "")[0]
            .get("binding")
            .is_none()
    );
    for (hint, invalid) in [(Some(json!(true)), true), (None, false)] {
        let mut action = json!({"id":"save","label":"Save"});
        if let Some(value) = hint {
            action["defaultKey"] = value;
        }
        let replies = dispatch(
            &mut keys,
            "editor",
            json!({"type":"keys.registerAction","action":action}),
        );
        assert_eq!(replies[0].get("error").is_some(), invalid);
        assert!(replies[0].get("binding").is_none());
    }
}
