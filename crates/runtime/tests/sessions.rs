//! Registration identity, pending updates and replacement boundaries.

use kehto_runtime::{
    Identity, PendingUpdate, PermissionPrincipal, SessionEntry, create_session_registry,
};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

#[test]
fn the_same_window_never_reuses_a_registration_token() {
    let mut registry = create_session_registry();
    let mut other = create_session_registry();
    let entry = SessionEntry::new("one", "chat", "bytes")
        .with_domains(["storage", "theme"])
        .with_manifest_key("nip5d:35129:publisher:chat")
        .with_instance_id("slot");
    assert_eq!(entry.identity(), Identity::new("chat", "bytes"));
    assert_eq!(
        entry.permission_principal,
        Some(PermissionPrincipal::Verified {
            manifest_key: "nip5d:35129:publisher:chat".into(),
            artifact_hash: "bytes".into()
        })
    );
    assert!(entry.allows_domain("theme"));
    assert!(!entry.allows_domain("relay"));
    let first = registry.register(entry.clone());
    let remote = other.register(entry.clone());
    let second = registry.register(entry);
    assert_eq!(
        HashSet::from([first.clone(), remote.clone(), second.clone()]).len(),
        3
    );
    assert!(!registry.is_current(&first));
    assert!(!registry.is_current(&remote));
    assert_eq!(registry.token("one"), Some(second.clone()));
    assert_eq!(registry.get_instance_id("one"), Some("slot"));
    assert_eq!(registry.get_pubkey("one"), Some(""));
    assert_eq!(registry.get_entry("").unwrap().window_id, "one");
    registry.clear();
    assert!(!registry.is_registered("one"));
    assert!(!registry.is_current(&second));
}

#[test]
fn reverse_index_preserves_another_sessions_mapping_and_rejects_ambiguous_names() {
    let mut registry = create_session_registry();
    registry.register(SessionEntry::new("one", "feed", "before"));
    registry.register(SessionEntry::new("two", "feed", "after"));
    assert_eq!(registry.get_window_id_by_d_tag("feed"), None);
    assert_eq!(registry.get_window_id_by_d_tag("one"), None);
    assert_eq!(registry.get_all_entries()[0].window_id, "one");
    registry.unregister("one");
    assert_eq!(registry.get_window_id_by_d_tag("feed"), Some("two"));
    assert_eq!(registry.get_window_id(""), Some("two"));
    let mut replacement = SessionEntry::new("two", "news", "latest");
    replacement.pubkey = "host-tag".into();
    registry.register(replacement);
    assert_eq!(registry.get_entry(""), None);
    assert_eq!(registry.get_pubkey("two"), Some("host-tag"));
    registry.unregister("two");
    assert_eq!(registry.get_window_id("host-tag"), None);
}

#[test]
fn replacement_clears_a_pending_update_without_replaying_its_notification() {
    let notifications = Arc::new(Mutex::new(Vec::new()));
    let log = notifications.clone();
    let mut registry = create_session_registry();
    registry.set_notifier(Box::new(move |id| log.lock().unwrap().push(id.to_owned())));
    let update = PendingUpdate::new(&SessionEntry::new("one", "feed", "a"), "b");
    registry.register(SessionEntry::new("one", "feed", "a"));
    registry.set_pending_update(update.clone());
    assert_eq!(registry.get_pending_update("one"), Some(&update));
    registry.clear_pending_update("one");
    registry.set_pending_update(update);
    registry.register(SessionEntry::new("one", "feed", "b"));
    assert!(registry.get_pending_update("one").is_none());
    assert_eq!(*notifications.lock().unwrap(), ["one", "one", "one"]);
}

#[test]
fn pending_updates_belong_to_one_verified_build_and_source_token() {
    use kehto_runtime::{Runtime, RuntimeAdapter};
    let notices = Arc::new(Mutex::new(Vec::new()));
    let record = notices.clone();
    let mut runtime = Runtime::new(RuntimeAdapter {
        on_pending_update: Some(Box::new(move |window| {
            record.lock().unwrap().push(window.to_string())
        })),
        ..Default::default()
    });
    let old = runtime.register_session(SessionEntry::new("one", "feed", "a"));
    let update = PendingUpdate::new(&SessionEntry::new("one", "feed", "a"), "b");
    assert!(runtime.set_pending_update(&old, update.clone()));
    assert_eq!(
        runtime.session_registry().get_pending_update("one"),
        Some(&update)
    );
    assert!(runtime.clear_pending_update(&old));
    assert!(
        runtime
            .session_registry()
            .get_pending_update("one")
            .is_none()
    );
    let current = runtime.register_session(SessionEntry::new("one", "feed", "b"));
    assert!(!runtime.set_pending_update(&current, update.clone()));
    assert!(!runtime.set_pending_update(&old, update));
    let next = PendingUpdate::new(&SessionEntry::new("one", "feed", "b"), "c");
    assert!(runtime.set_pending_update(&current, next.clone()));
    assert!(!runtime.clear_pending_update(&old));
    assert_eq!(
        runtime.session_registry().get_pending_update("one"),
        Some(&next)
    );
    assert_eq!(*notices.lock().unwrap(), ["one", "one", "one"]);
}

#[test]
fn a_service_on_another_thread_wakes_the_event_loop_without_entering_the_runtime() {
    use kehto_runtime::{
        Runtime, RuntimeAdapter, ServiceDescriptor, ServiceHandler, ServiceRuntimeContext,
    };
    use serde_json::{Value, json};
    use std::{sync::mpsc, thread};
    struct Provider(mpsc::Sender<ServiceRuntimeContext>);
    impl ServiceHandler for Provider {
        fn descriptor(&self) -> ServiceDescriptor {
            ServiceDescriptor::new("theme", "1")
        }
        fn on_registered(&mut self, c: ServiceRuntimeContext) {
            self.0.send(c).unwrap();
        }
        fn handle_message(&mut self, _: &str, _: &Value, _: &mut dyn FnMut(Value)) {}
    }
    let (wake, events) = mpsc::channel();
    let (attach, contexts) = mpsc::channel();
    let mut runtime = Runtime::new(RuntimeAdapter {
        on_deliveries_pending: Some(Arc::new(move || wake.send(thread::current().id()).unwrap())),
        ..Default::default()
    });
    runtime.register_service("theme", Provider(attach));
    let owner =
        runtime.register_session(SessionEntry::new("one", "feed", "a").with_domains(["theme"]));
    let context = contexts.recv().unwrap();
    assert!(Arc::ptr_eq(
        &context.delivery_waker().unwrap(),
        &runtime.delivery_waker().unwrap()
    ));
    let endpoint = context.endpoint("one").unwrap();
    let producer = thread::spawn(move || {
        assert!(endpoint.push(json!({"type":"theme.changed","theme":{"colors":{}}})));
        thread::current().id()
    });
    let external = producer.join().unwrap();
    assert_ne!(thread::current().id(), external);
    assert_eq!(events.try_recv().unwrap(), external);
    let deliveries = runtime.poll();
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].token, owner);
    assert!(runtime.poll().is_empty());
    runtime.destroy();
    assert!(runtime.delivery_waker().is_none());
}

#[test]
fn an_update_callback_requires_a_live_proposal_and_can_run_once_on_another_thread() {
    use kehto_runtime::{PendingUpdateAction, Runtime};
    use std::sync::mpsc;
    for action in [PendingUpdateAction::Accept, PendingUpdateAction::Block] {
        let (tx, rx) = mpsc::channel();
        let mut source = SessionEntry::new("one", "feed", "a");
        source.pubkey = "owner".into();
        let mut runtime = Runtime::default();
        let token = runtime.register_session(source.clone());
        let update = PendingUpdate::new(&source, "b")
            .with_resolver(move |decision| tx.send(decision).unwrap());
        assert!(!update.resolve(action));
        let mut foreign = update.clone();
        foreign.pubkey.clear();
        assert!(!runtime.set_pending_update(&token, foreign));
        assert!(runtime.set_pending_update(&token, update.clone()));
        assert!(!create_session_registry().set_pending_update(update.clone()));
        let prompt = runtime
            .session_registry()
            .get_pending_update("one")
            .unwrap()
            .clone();
        assert_eq!(prompt, update);
        assert!(format!("{prompt:?}").contains("UpdateResolver"));
        assert!(
            std::thread::spawn(move || prompt.resolve(action))
                .join()
                .unwrap()
        );
        assert_eq!(rx.recv().unwrap(), action);
        assert!(!update.resolve(action));
        assert!(rx.try_recv().is_err());
        // Decisions never implicitly launch, grant, or block a registration.
        assert!(runtime.is_current(&token));
        assert!(runtime.clear_pending_update(&token));
        assert!(!runtime.set_pending_update(&token, update));
    }
}

#[test]
fn obsolete_update_dialogs_cannot_run_their_continuations() {
    use kehto_runtime::{PendingUpdateAction, Runtime};
    let source = SessionEntry::new("one", "feed", "a");
    let candidate = || PendingUpdate::new(&source, "b").with_resolver(|_| panic!("late answer"));
    let mut runtime = Runtime::default();
    let token = runtime.register_session(source.clone());
    let first = candidate();
    let second = candidate();
    assert!(runtime.set_pending_update(&token, first.clone()));
    assert!(runtime.set_pending_update(&token, second.clone()));
    assert!(!first.resolve(PendingUpdateAction::Accept));
    runtime.block(&source.identity());
    runtime.unblock(&source.identity());
    assert!(!second.resolve(PendingUpdateAction::Accept));
    let third = candidate();
    assert!(runtime.set_pending_update(&token, third.clone()));
    runtime.register_session(source.clone());
    assert!(!third.resolve(PendingUpdateAction::Block));
    let last = candidate();
    let mut registry = create_session_registry();
    registry.register(source);
    assert!(registry.set_pending_update(last.clone()));
    drop(registry);
    assert!(!last.resolve(PendingUpdateAction::Block));
}
