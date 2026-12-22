//! NAP-KEYS with global chord exclusion and per-window action ownership.
//!
//! The shell supplies events through [`KeysInput`] or a [`HostKeysBridge`].
//! Events forwarded by an applet go to the host only.

mod chord;
pub use chord::{HostKeyEvent, KeyChord};

use crate::approval::{approval_failure, resource};
use indexmap::IndexMap;
use kehto_firewall::PermissionRequirement;
use kehto_runtime::{ServiceDescriptor, ServiceHandler, ServiceRuntimeContext};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

const REGISTER: &str = "keys.registerAction";

/// Undo one successful platform key subscription.
pub type KeyUnsubscribe = Box<dyn FnOnce() + Send>;

/// Callback retained by a native window, webview or global hotkey service.
pub type KeyListener = Arc<dyn Fn(HostKeyEvent) + Send + Sync>;

/// A native or browser key listener. A failed subscription must leave any
/// existing registration in place.
pub trait HostKeysBridge: Send {
    /// Subscribe to a normalized chord. Error text must be safe to share with the caller.
    fn subscribe(&mut self, chord: &str, listener: KeyListener) -> Result<KeyUnsubscribe, String>;
}

/// Host configuration for the keys handler.
#[derive(Default)]
pub struct KeysServiceOptions {
    /// Receive forwarded keys and matched host shortcuts.
    pub on_forward: Option<KeyListener>,
    /// Optional per-chord platform listener.
    pub host_bridge: Option<Box<dyn HostKeysBridge>>,
    /// Additional shortcuts owned by the shell.
    pub reserved_chords: Vec<KeyChord>,
}

struct Binding {
    window: String,
    action: String,
    unsubscribe: Option<KeyUnsubscribe>,
}

impl Drop for Binding {
    fn drop(&mut self) {
        if let Some(close) = self.unsubscribe.take() {
            close();
        }
    }
}

struct Press {
    lease: Arc<()>,
    event: HostKeyEvent,
}

/// A cloneable input handle. Capture one before giving the service to a runtime.
/// A queued press belongs to the exact binding active when the key was pressed.
#[derive(Clone)]
pub struct KeysInput {
    routes: Arc<Mutex<HashMap<KeyChord, Arc<()>>>>,
    tx: SyncSender<Press>,
    wake: crate::wake::EventWake,
}

impl KeysInput {
    fn routes(&self) -> MutexGuard<'_, HashMap<KeyChord, Arc<()>>> {
        self.routes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Enqueue a non-repeating key from the shell. Returns false if unmatched
    /// or if the host has not been draining events quickly enough.
    pub fn key_down(&self, event: HostKeyEvent) -> bool {
        self.enqueue(event, None)
    }

    fn enqueue(&self, event: HostKeyEvent, expected: Option<&Arc<()>>) -> bool {
        let Some(lease) = self.routes().get(&event.chord()).cloned() else {
            return false;
        };
        // A platform listener may still fire after unsubscribe. Check here
        // as well as at delivery so stale callbacks cannot fill the queue.
        let accepted = !event.repeat
            && expected.is_none_or(|old| Arc::ptr_eq(old, &lease))
            && self.tx.try_send(Press { lease, event }).is_ok();
        if accepted {
            self.wake.notify();
        }
        accepted
    }
}

/// Per-window action registry. NAP-KEYS #9 at f3292a1 leaves the second
/// registration for a chord unbound, including across windows. This differs
/// from the older shared-chord behavior in kehto/web at cce65053.
pub struct KeysService {
    runtime: Option<ServiceRuntimeContext>,
    options: KeysServiceOptions,
    reserved: HashSet<KeyChord>,
    bindings: IndexMap<KeyChord, Binding>,
    input: KeysInput,
    rx: Receiver<Press>,
    closed: bool,
}

/// Create a keys service. Applet-supplied window identifiers are ignored.
///
/// ```
/// use kehto_services::{KeysServiceOptions, create_keys_service};
/// let service = create_keys_service(KeysServiceOptions {
///     reserved_chords: vec!["Ctrl+K".parse().unwrap()],
///     ..Default::default()
/// });
/// let input = service.input();
/// ```
pub fn create_keys_service(mut options: KeysServiceOptions) -> KeysService {
    let (tx, rx) = sync_channel(256);
    let reserved: HashSet<_> = options.reserved_chords.drain(..).collect();
    let routes = reserved
        .iter()
        .cloned()
        .map(|key| (key, Arc::new(())))
        .collect();
    KeysService {
        runtime: None,
        options,
        reserved,
        bindings: IndexMap::new(),
        input: KeysInput {
            tx,
            wake: Default::default(),
            routes: Arc::new(Mutex::new(routes)),
        },
        rx,
        closed: false,
    }
}

impl KeysService {
    /// Get a handle for host key events.
    pub fn input(&self) -> KeysInput {
        self.input.clone()
    }

    /// Unsubscribe every action, rejecting outstanding and future key events.
    pub fn destroy(&mut self) {
        self.closed = true;
        self.input.wake.attach(None);
        self.input.routes().clear();
        self.bindings.clear();
        self.runtime = None;
    }

    fn forward(&self, event: HostKeyEvent) {
        if let Some(forward) = &self.options.on_forward {
            forward(event);
        }
    }

    fn bindings_for(&self, window: &str) -> Value {
        let bindings: Vec<_> = self
            .bindings
            .iter()
            .filter(|(_, binding)| binding.window == window)
            .map(|(key, binding)| json!({"actionId": binding.action, "key":key.to_string()}))
            .collect();
        json!({"type":"keys.bindings","bindings":bindings})
    }

    fn find(&self, window: &str, action: &str) -> Option<KeyChord> {
        self.bindings
            .iter()
            .find(|(_, owner)| owner.window == window && owner.action == action)
            .map(|(chord, _)| chord.clone())
    }

    fn remove(&mut self, key: &KeyChord) {
        self.input.routes().remove(key);
        self.bindings.shift_remove(key);
    }

    fn register(
        &mut self,
        window: &str,
        action: &Value,
        id: &str,
    ) -> Result<(Option<String>, bool), String> {
        if id.is_empty() || id.encode_utf16().count() > 256 || !action["label"].is_string() {
            return Err("invalid action".into());
        }
        let chord = match action.get("defaultKey") {
            Some(Value::String(key)) if key.is_empty() => None,
            Some(Value::String(key)) => Some(
                key.parse::<KeyChord>()
                    .map_err(|why| format!("invalid chord: {why}"))?,
            ),
            Some(_) => return Err("invalid action".into()),
            None => None,
        };
        if let Some(runtime) = &self.runtime {
            let mut required = vec![
                PermissionRequirement::interface("keys"),
                resource("keys", REGISTER, &format!("keys:action:{id}")),
            ];
            if let Some(key) = &chord {
                required.push(resource("keys", REGISTER, &format!("keys:chord:{key}")));
            }
            runtime
                .authorize_operation(window, REGISTER, &required)
                .map_err(|status| approval_failure(status, "policy denied").to_owned())?;
        }
        let Some(key) = chord else {
            return Ok((None, false));
        };
        let old = self.find(window, id);
        if old.as_ref() == Some(&key) {
            return Ok((Some(key.to_string()), false));
        }
        let unavailable =
            self.bindings.contains_key(&key) || key.is_reserved() || self.reserved.contains(&key);
        if unavailable {
            if let Some(prior) = &old {
                self.remove(prior);
            }
            return Ok((None, old.is_some()));
        }
        let lease = Arc::new(());
        let normalized = key.to_string();
        let unsubscribe = if let Some(bridge) = &mut self.options.host_bridge {
            let route = lease.clone();
            let input = self.input.clone();
            let listener = Arc::new(move |event: HostKeyEvent| {
                input.enqueue(event, Some(&route));
            });
            Some(
                bridge
                    .subscribe(&normalized, listener)
                    .map_err(|error| format!("bridge subscribe failed: {error}"))?,
            )
        } else {
            None
        };
        if let Some(old) = &old {
            self.remove(old);
        }
        self.input.routes().insert(key.clone(), lease);
        self.bindings.insert(
            key,
            Binding {
                window: window.into(),
                action: id.into(),
                unsubscribe,
            },
        );
        Ok((Some(normalized), true))
    }

    fn register_action(&mut self, window: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        let action = &message["action"];
        let id = action["id"].as_str().unwrap_or_default();
        let mut result = json!({
            "type":"keys.registerAction.result","actionId":id,
            "id":message["id"].as_str().unwrap_or_default()
        });
        let changed = match self.register(window, action, id) {
            Ok((binding, changed)) => {
                if let Some(combo) = binding {
                    result["binding"] = combo.into();
                }
                changed
            }
            Err(error) => {
                result["error"] = error.into();
                false
            }
        };
        send(result);
        if changed {
            send(self.bindings_for(window));
        }
    }
}

impl ServiceHandler for KeysService {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("keys", "1.3.0")
    }

    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        self.input.wake.attach(Some(&context));
        self.runtime = Some(context);
    }

    fn handle_message(&mut self, window_id: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        if self.closed {
            return;
        }
        match message["type"].as_str() {
            Some("keys.forward") => {
                if let Some(event) = HostKeyEvent::forwarded(message) {
                    self.forward(event);
                }
            }
            Some(REGISTER) => self.register_action(window_id, message, send),
            Some("keys.unregisterAction") => {
                if let Some(id) = message["actionId"].as_str()
                    && let Some(chord) = self.find(window_id, id)
                {
                    self.remove(&chord);
                    send(self.bindings_for(window_id));
                }
            }
            _ => {}
        }
    }

    fn drain_messages(&mut self, send: &mut dyn FnMut(&str, Value)) {
        self.input.wake.begin_drain();
        while let Ok(press) = self.rx.try_recv() {
            let chord = press.event.chord();
            if !self
                .input
                .routes()
                .get(&chord)
                .is_some_and(|lease| Arc::ptr_eq(lease, &press.lease))
            {
                continue;
            }
            self.forward(press.event);
            if let Some(binding) = self.bindings.get(&chord) {
                send(
                    &binding.window,
                    json!({"type":"keys.action","actionId":binding.action}),
                );
            }
        }
    }

    fn on_window_destroyed(&mut self, window: &str) {
        let keys: Vec<_> = self
            .bindings
            .iter()
            .filter(|(_, b)| b.window == window)
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            self.remove(&key);
        }
    }

    fn on_capability_revoked(&mut self, window: &str, capability: Option<&str>) {
        if capability.is_none() || capability == Some("keys:bind") {
            self.on_window_destroyed(window);
        }
    }

    fn on_unregistered(&mut self) {
        self.destroy();
    }
}

impl Drop for KeysService {
    fn drop(&mut self) {
        self.destroy();
    }
}
