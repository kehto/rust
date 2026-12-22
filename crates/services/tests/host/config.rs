use super::dispatch;
use kehto_runtime::{Runtime, ServiceHandler, SessionEntry};
use kehto_services::*;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

fn register(schema: Value) -> Value {
    json!({"type":"config.registerSchema","id":"r1","schema":schema})
}

fn property(value: Value) -> Value {
    json!({"type":"object","properties":{"value":value}})
}

#[test]
fn rejects_remote_references_unsupported_constraints_and_bad_annotations() {
    for (schema, code) in [
        (json!("schema"), "invalid-schema"),
        (json!({"type":"boolean"}), "invalid-schema"),
        (
            json!({"type":"object","$schema":"https://json-schema.org/draft-06/schema#"}),
            "unsupported-draft",
        ),
        (json!({"type":"object","$version":-1}), "invalid-schema"),
        (
            property(json!({"type":"string","$ref":"https://example.com/schema"})),
            "ref-not-allowed",
        ),
        (
            property(json!({"type":"string","pattern":"^a"})),
            "pattern-not-allowed",
        ),
        (
            property(json!({"type":"string","x-napplet-secret":true,"default":"p"})),
            "secret-with-default",
        ),
        (
            json!({"type":"object","properties":{"token":{"type":"string","x-napplet-secret":true}},"default":{"token":"p"}}),
            "secret-with-default",
        ),
    ] {
        assert_eq!(validate_config_schema(&schema).unwrap_err().code, code);
    }
    for field in [
        json!(1),
        json!({}),
        json!({"type":"null"}),
        json!({"type":"string","not":{}}),
        json!({"type":"boolean","$version":2}),
        json!({"type":"integer","multipleOf":2}),
        json!({"type":"boolean","properties":{}}),
        json!({"type":"number","items":{}}),
        json!({"type":"array","items":[]}),
        json!({"type":"array","items":{"type":"object"}}),
        json!({"type":"boolean","default":"yes"}),
        json!({"type":"object","properties":[]}),
        json!({"type":"object","required":["a","a"]}),
        json!({"type":"object","required":[2]}),
        json!({"type":"object","required":["missing"]}),
        json!({"type":"object","additionalProperties":{}}),
        json!({"type":"boolean","minItems":1}),
        json!({"type":"number","minimum":"2"}),
        json!({"type":"number","minimum":2,"maximum":1}),
        json!({"type":"string","maxLength":1.5}),
        json!({"type":"string","enum":[]}),
        json!({"type":"integer","enum":[9007199254740992_u64]}),
        json!({"type":"number","enum":[1,1.0]}),
        json!({"type":"object","enum":[{}]}),
        json!({"type":"integer","title":0}),
        json!({"type":"string","x-napplet-secret":2}),
        json!({"type":"boolean","x-napplet-secret":true}),
        json!({"type":"integer","x-napplet-order":-0.1}),
        json!({"type":"integer","enum":[1],"enumDescriptions":[]}),
    ] {
        assert_eq!(
            validate_config_schema(&property(field.clone()))
                .unwrap_err()
                .code,
            "invalid-schema",
            "{field}"
        );
    }
    let nested = (0..4).fold(json!({"type":"object"}), |child, _| property(child));
    assert!(validate_config_schema(&nested).is_ok());
    assert_eq!(
        validate_config_schema(&property(nested)).unwrap_err().code,
        "schema-too-deep"
    );
}

#[test]
fn default_resolution_obeys_per_property_precedence_and_preserves_explicit_choices() {
    // Draft #14 bed9cb5 prioritizes each property's own default before parent defaults.
    let schema = json!({
        "type":"object","$schema":"http://json-schema.org/draft/2020-12/schema","$version":0,
        "properties":{
            "theme":{"type":"string","enum":["dark","light"],"enumDescriptions":["Black","White"],"default":"light"},
            "site":{"type":"string","format":"uri","maxLength":4,"x-napplet-other":{}},
            "ratio":{"type":"number","enum":[0.5,1.0],"minimum":0.0,"maximum":1.0},
            "nested":{"type":"object","properties":{"active":{"type":"boolean","default":true},"id":{"type":"integer"}}},
            "optional":{"type":"object","properties":{"x":{"type":"string"}}},
            "labels":{"type":"array","items":{"type":"string","minLength":1,"default":"x"},"minItems":1,"maxItems":3},
            "flags":{"type":"array","items":{"type":"boolean"},"default":[false]},
            "token":{"type":"string","x-napplet-secret":true},
            "missing":{"type":"object","required":["key"],"properties":{"key":{"type":"string"}}}
        },
        "default":{"theme":"dark","nested":{"active":false,"id":2}}
    });
    validate_config_schema(&schema).unwrap();
    let input = json!({"ignored":"drop","theme":"blue","site":"no","ratio":1,"labels":["","a"],"flags":[null],"nested":{"other":true},"missing":{}});
    let values = resolve_config_values(&schema, &input);
    assert_eq!(
        values,
        json!({"theme":"light","site":"no","ratio":1,"labels":["x","a"],"flags":[false],"nested":{"active":true,"id":2,"other":true}})
    );
    assert!(config_values_conform(&schema, &values));
    assert!(!config_values_conform(&schema, &input));
    assert!(!config_values_conform(&schema, &json!({"unknown":1})));
    assert!(!config_values_conform(&schema, &json!({"site":"👋👋X"})));
    assert!(!config_values_conform(&schema, &json!({"missing":{}})));
    assert!(!config_values_conform(&json!({"type":"alien"}), &json!({})));
    let input = json!({"theme":"dark","token":"explicit","labels":["a","b","c","d"]});
    let values = resolve_config_values(&schema, &input);
    assert_eq!(values["theme"], "dark");
    assert_eq!(values["token"], "explicit");
    assert!(values.get("labels").is_none());
}

#[test]
fn subscription_open_settings_and_commits_are_host_controlled() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let subscribe = events.clone();
    let unsubscribe = events.clone();
    let remove = events.clone();
    let opened = events.clone();
    let mut handler = create_config_service(ConfigServiceOptions {
        on_subscribe: Some(Box::new(move |window| {
            subscribe.lock().unwrap().push(format!("start {window}"))
        })),
        on_unsubscribe: Some(Box::new(move |window| {
            unsubscribe.lock().unwrap().push(format!("stop {window}"))
        })),
        on_window_destroyed: Some(Box::new(move |window| {
            remove.lock().unwrap().push(format!("close {window}"))
        })),
        open_settings: Some(Box::new(move |window, section, context| {
            opened
                .lock()
                .unwrap()
                .push(format!("open {window} {}", section.unwrap_or_default()));
            assert!(context.schema.is_object());
            assert!(context.values.is_object());
        })),
        register_schema: Some(Box::new(|_, _, version| {
            if version == Some(9) {
                Err(ConfigSchemaError::new(
                    "invalid-schema",
                    "host refused version",
                ))
            } else {
                Ok(())
            }
        })),
        ..Default::default()
    });
    let config = handler.handle();
    let open = json!({"type":"config.openSettings","section":"Colors"});
    assert_eq!(
        dispatch(&mut handler, "chat", open.clone())[0]["code"],
        "no-schema"
    );
    let schema = json!({"type":"object","properties":{"theme":{"type":"string","x-napplet-section":"Colors"}},"required":["theme"]});
    for version in [json!(9), json!(-1)] {
        let mut req = register(schema.clone());
        req["version"] = version;
        assert_eq!(dispatch(&mut handler, "chat", req)[0]["ok"], false);
    }
    assert_eq!(
        dispatch(&mut handler, "chat", register(schema.clone()))[0]["ok"],
        true
    );
    assert_eq!(config.get_schema("chat"), Some(schema.clone()));
    assert_eq!(
        dispatch(&mut handler, "chat", json!({"type":"config.get","id":"g"}))[0]["code"],
        "invalid-schema"
    );
    assert!(
        dispatch(
            &mut handler,
            "chat",
            json!({"type":"config.set","values":{"theme":"forged"}})
        )
        .is_empty()
    );
    assert!(dispatch(&mut handler, "chat", open).is_empty());
    assert!(
        dispatch(
            &mut handler,
            "chat",
            json!({"type":"config.openSettings","section":"colors"})
        )
        .is_empty()
    );
    let dialog = config.settings("chat").unwrap();
    assert!(dialog.commit(&json!({"theme":false})).is_err());
    let dark = json!({"theme":"dark"});
    assert_eq!(dialog.commit(&dark).unwrap(), dark);
    let subscribe = json!({"type":"config.subscribe"});
    assert_eq!(
        dispatch(&mut handler, "chat", subscribe.clone())[0]["values"],
        dark
    );
    assert_eq!(dispatch(&mut handler, "chat", subscribe)[0]["values"], dark);
    let light = json!({"theme":"light"});
    config.publish_values(&json!({}), None);
    config.publish_values(&light, Some("other"));
    handler.drain_messages(&mut |_, _| panic!("misdirected snapshot"));
    config.publish_values(&light, Some("chat"));
    let mut pushes = Vec::new();
    handler.drain_messages(&mut |window, msg| pushes.push((window.to_owned(), msg)));
    assert_eq!(
        pushes,
        [(
            "chat".to_owned(),
            json!({"type":"config.values","values":light})
        )]
    );
    assert_eq!(config.get_values("chat"), Some(dark));
    dialog.commit(&light).unwrap();
    dispatch(&mut handler, "chat", json!({"type":"config.unsubscribe"}));
    handler.drain_messages(&mut |_, _| panic!("subscription already closed"));
    handler.on_capability_revoked("chat", Some("config:read"));
    assert!(dialog.commit(&light).is_err());
    assert_eq!(
        *events.lock().unwrap(),
        [
            "open chat Colors",
            "open chat ",
            "start chat",
            "stop chat",
            "close chat"
        ]
    );
    handler.on_unregistered();
}

#[derive(Clone, Default)]
struct Store {
    entries: Arc<Mutex<HashMap<ConfigScope, StoredConfig>>>,
    fail_write: Arc<Mutex<bool>>,
}

impl ConfigStore for Store {
    fn get_values(&mut self, scope: &ConfigScope) -> Result<Option<StoredConfig>, String> {
        if scope.artifact_hash == "f".repeat(64) {
            return Err("sensitive backend details".into());
        }
        Ok(self.entries.lock().unwrap().get(scope).cloned())
    }
    fn save_values(&mut self, scope: &ConfigScope, record: &StoredConfig) -> Result<(), String> {
        if *self.fail_write.lock().unwrap() {
            return Err("sensitive backend details".into());
        }
        self.entries
            .lock()
            .unwrap()
            .insert(scope.clone(), record.clone());
        Ok(())
    }
}

#[test]
fn durable_config_scopes_are_bound_to_the_verified_endpoint_and_orphans_are_deleted() {
    let store = Store::default();
    let mut service = create_config_service(ConfigServiceOptions {
        store: Some(Box::new(store.clone())),
        ..Default::default()
    });
    let schema = json!({"type":"object","properties":{
        "password":{"type":"string","x-napplet-secret":true},
        "nested":{"type":"object","properties":{"old":{"type":"string","x-napplet-secret":true}}},
        "memo":{"type":"string","default":"example"}
    },"additionalProperties":true});
    assert_eq!(
        dispatch(&mut service, "unverified", register(schema.clone()))[0]["ok"],
        false
    );
    let config = service.handle();
    let mut runtime = Runtime::default();
    runtime.register_service("config", service);
    let key = format!("35128:{}:reader", "a".repeat(64));
    let other = format!("35128:{}:reader", "b".repeat(64));
    for (window, manifest, hash) in [
        ("a", &key, "a"),
        ("b", &key, "a"),
        ("c", &other, "a"),
        ("d", &key, "d"),
        ("err", &key, "f"),
    ] {
        runtime.register_session(
            SessionEntry::new(window, "reader", hash.repeat(64)).with_manifest_key(manifest),
        );
        let result = runtime.handle_message(window, &register(schema.clone()));
        assert_eq!(result[0].message["ok"], window != "err");
        assert!(!result[0].message.to_string().contains("sensitive"));
    }
    let dialog = config.settings("a").unwrap();
    let second = config.settings("b").unwrap();
    runtime.handle_message("b", &json!({"type":"config.subscribe"}));
    let values =
        json!({"password":"explicit","nested":{"old":"remove","extra":3},"optional":"data"});
    let resolved = dialog.commit(&values).unwrap();
    let pushes = runtime.drain_deliveries();
    assert_eq!(pushes.len(), 1);
    assert_eq!(pushes[0].window_id, "b");
    assert_eq!(pushes[0].message["values"], resolved);
    assert_eq!(config.get_values("b"), Some(resolved.clone()));
    for window in ["c", "d"] {
        assert_eq!(config.get_values(window), Some(json!({"memo":"example"})));
    }
    let spoofed = runtime.handle_message(
        "b",
        &json!({"type":"config.get","manifestKey":other,"id":"spoof"}),
    );
    assert_eq!(spoofed[0].message["code"], "invalid-schema");
    *store.fail_write.lock().unwrap() = true;
    assert!(dialog.commit(&json!({})).is_err());
    assert_eq!(config.get_values("a"), Some(resolved));
    *store.fail_write.lock().unwrap() = false;
    // Both endpoints have a pending snapshot containing the old password.
    // Neither may cross the boundary once a new schema is installed.
    runtime.handle_message("a", &json!({"type":"config.subscribe"}));
    dialog.commit(&values).unwrap();
    let replacement = json!({"type":"object","additionalProperties":true,"properties":{
        "nested":{"type":"object"},"memo":{"type":"string","x-napplet-secret":true}
    }});
    let deliveries = runtime.handle_message("a", &register(replacement));
    assert_eq!(deliveries.len(), 2);
    assert!(
        deliveries
            .iter()
            .all(|delivery| !delivery.message.to_string().contains("password"))
    );
    assert!(second.commit(&values).is_err());
    assert_eq!(
        config.get_values("a"),
        Some(json!({"nested":{"extra":3},"optional":"data"}))
    );
    let scope = ConfigScope {
        manifest_key: key,
        artifact_hash: "a".repeat(64),
    };
    let saved = store.entries.lock().unwrap()[&scope].values.clone();
    assert_eq!(saved, json!({"nested":{"extra":3},"optional":"data"}));
    runtime.destroy_window("a");
    assert!(dialog.commit(&values).is_err());
}

#[test]
fn raising_the_scope_version_supersedes_older_dialogs_even_with_an_identical_schema() {
    let store = Store::default();
    let service = create_config_service(ConfigServiceOptions {
        store: Some(Box::new(store.clone())),
        ..Default::default()
    });
    let control = service.handle();
    let mut runtime = Runtime::default();
    runtime.register_service("config", service);
    let scope = ConfigScope {
        manifest_key: format!("35128:{}:reader", "a".repeat(64)),
        artifact_hash: "b".repeat(64),
    };
    let mut request = register(property(json!({"type":"integer"})));
    request["version"] = json!(2);
    for window in ["first", "second"] {
        runtime.register_session(
            SessionEntry::new(window, "reader", &scope.artifact_hash)
                .with_manifest_key(&scope.manifest_key),
        );
        assert_eq!(
            runtime.handle_message(window, &request)[0].message["ok"],
            true
        );
    }
    let older = control.settings("first").unwrap();
    request["version"] = json!(3);
    assert_eq!(
        runtime.handle_message("second", &request)[0].message["ok"],
        true
    );
    let edit = json!({"value":42});
    assert!(older.commit(&edit).is_err());
    control.settings("first").unwrap().commit(&edit).unwrap();
    assert_eq!(store.entries.lock().unwrap()[&scope].version, Some(3));
    request["version"] = json!(2);
    assert_eq!(
        runtime.handle_message("first", &request)[0].message["code"],
        "version-conflict"
    );
}

#[test]
fn retaining_a_settings_view_cannot_keep_a_standalone_handler_alive() {
    let mut handler = create_config_service(ConfigServiceOptions::default());
    let panel = handler.handle();
    dispatch(
        &mut handler,
        "draft",
        register(property(json!({"type":"integer"}))),
    );
    let dialog = panel.settings("draft").unwrap();
    dialog.commit(&json!({"value":1})).unwrap();
    drop(handler);
    assert!(panel.get_values("draft").is_none());
    assert!(dialog.commit(&json!({"value":2})).is_err());
}

#[test]
fn subscriptions_publish_in_commit_order_and_clean_up_stale_dialogs() {
    let mut handler = create_config_service(ConfigServiceOptions::default());
    let control = handler.handle();
    dispatch(&mut handler, "draft", json!({"type":"config.subscribe"}));
    control.publish_values(&json!({"value":12}), None);
    let schema = property(json!({"type":"integer"}));
    dispatch(&mut handler, "draft", register(schema.clone()));
    assert!(dispatch(&mut handler, "draft", json!({"type":"config.openSettings"})).is_empty());
    let settings = control.settings("draft").unwrap();
    settings.commit(&json!({"value":1})).unwrap();
    settings.commit(&json!({"value":2})).unwrap();
    let mut events = vec![];
    handler.drain_messages(&mut |window, reply| {
        events.push((window.to_owned(), reply["values"]["value"].clone()))
    });
    assert_eq!(
        events,
        [("draft".into(), json!(1)), ("draft".into(), json!(2))]
    );
    dispatch(&mut handler, "draft", register(schema));
    assert!(settings.commit(&json!({"value":3})).is_err());
    handler.on_unregistered();
    assert!(control.get_values("draft").is_none());
}
