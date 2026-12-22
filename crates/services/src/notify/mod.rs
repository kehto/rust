//! NAP-NOTIFY. Wire action names follow the protocol table in draft #11
//! (67877ef) where it differs from the SDK method names.

mod types;
pub use types::*;

use crate::approval::{approval_failure, permissions_enabled, resource};
use kehto_runtime::{
    ApprovalFailure, ApprovalSignal, ServiceDescriptor, ServiceEndpoint, ServiceHandler,
    ServiceRuntimeContext,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use types::{Interaction, Receipt, bounded};

const LEGACY: &str = "[FW-NOTIFY-LEGACY-001] Attach RuntimeAdapter.permissions for approved notification effects. Host-only delivery is deprecated. Warning once per service instance.";
const MAX_PENDING: usize = 64;

struct PendingPermission {
    window: String,
    id: String,
    signal: ApprovalSignal,
    answer: Arc<AtomicU8>,
    endpoint: Option<ServiceEndpoint>,
}

impl PendingPermission {
    fn result(&self) -> Option<Value> {
        let answer = self.answer.load(Ordering::Acquire);
        (answer != 0).then(|| permission_result(&self.id, answer == 2))
    }
}

fn permission_result(id: &str, granted: bool) -> Value {
    json!({"type":"notify.permission.result","id":id,"granted":granted})
}

fn send_error(id: &str, reason: &str) -> Value {
    json!({"type":"notify.send.result","id":id,"error":reason})
}

fn channel_scope(channel: Option<&str>) -> String {
    format!("channel:{}", channel.unwrap_or("*"))
}

/// Presentation registry and asynchronous system permission dispatcher.
pub struct NotifyService {
    options: NotifyServiceOptions,
    runtime: Option<ServiceRuntimeContext>,
    counter: u64,
    active: BTreeMap<(String, String), Arc<Receipt>>,
    windows: BTreeSet<String>,
    permissions: Vec<PendingPermission>,
    tx: SyncSender<Interaction>,
    rx: Receiver<Interaction>,
    wake: crate::wake::EventWake,
}

/// Create a notification handler with independent OS and UI hooks.
///
/// ```
/// use kehto_services::{NotifyServiceOptions,create_notify_service,NotifyControl};
/// let service = create_notify_service(NotifyServiceOptions {
///     controls: Some(vec![NotifyControl::Badges]),
///     request_permission: Some(Box::new(|request| { request.resolve(false); })),
///     ..Default::default()
/// });
/// ```
pub fn create_notify_service(options: NotifyServiceOptions) -> NotifyService {
    let (tx, rx) = sync_channel(256);
    NotifyService {
        options,
        runtime: None,
        counter: 0,
        active: BTreeMap::new(),
        windows: BTreeSet::new(),
        permissions: Vec::new(),
        wake: Default::default(),
        tx,
        rx,
    }
}

impl NotifyService {
    fn authorize(
        &mut self,
        window: &str,
        operation: &str,
        scope: &str,
    ) -> Result<ApprovalSignal, ApprovalFailure> {
        let signal = match &self.runtime {
            Some(context) => context.authorize_with_signal(
                window,
                operation,
                &[resource("notify", operation, scope)],
            )?,
            None => ApprovalSignal::default(),
        };
        if !permissions_enabled(self.runtime.as_ref()) {
            self.options.legacy_warning.warn_once(LEGACY);
        }
        Ok(signal)
    }

    fn send_notification(&mut self, window: &str, message: &Value) -> Value {
        let Some(request) = NotifySendMessage::snapshot(message) else {
            return send_error(
                message["id"].as_str().unwrap_or_default(),
                "invalid notification",
            );
        };
        if self.options.present.is_none() {
            return send_error(&request.id, "notification presentation unavailable");
        }
        let signal = match self.authorize(
            window,
            "notify.send",
            &channel_scope(request.channel.as_deref()),
        ) {
            Ok(signal) => signal,
            Err(status) => {
                let reason = match status {
                    ApprovalFailure::Busy => "rate limited",
                    _ => approval_failure(status, "permission denied"),
                };
                return send_error(&request.id, reason);
            }
        };
        let id = match &mut self.options.generate_id {
            Some(generate) => generate(),
            None => {
                self.counter += 1;
                format!("shell-{}", self.counter)
            }
        };
        let key = (window.to_owned(), id.clone());
        if id.is_empty() || self.active.contains_key(&key) {
            return send_error(&request.id, "invalid notification ID");
        }
        let request = Arc::new(request);
        let receipt = Arc::new(Receipt {
            window: window.into(),
            id: id.clone(),
            signal,
        });
        self.active.insert(key.clone(), receipt.clone());
        let presentation = NotifyPresentation {
            message: request.clone(),
            receipt,
            wake: self.wake.clone(),
            tx: self.tx.clone(),
        };
        if let Some(present) = &mut self.options.present
            && let Err(error) = present(presentation)
        {
            self.close(&key);
            return send_error(&request.id, &error);
        }
        json!({"type":"notify.send.result","id":request.id,"notificationId":id})
    }

    fn report(&mut self, result: Result<(), String>) {
        if let Err(message) = result
            && let Some(sink) = &mut self.options.on_error
        {
            sink(message);
        }
    }

    fn close(&mut self, key: &(String, String)) {
        if let Some(receipt) = self.active.remove(key) {
            receipt.signal.cancel();
            if let Some(dismiss) = &mut self.options.dismiss {
                let result = dismiss(&key.0, &key.1);
                self.report(result);
            }
        }
    }

    fn badge(&mut self, window: &str, message: &Value) {
        let Some(count) = message["count"]
            .as_f64()
            .filter(|n| n.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(n))
        else {
            return;
        };
        if self.options.set_badge.is_some()
            && self.authorize(window, "notify.badge", "badge").is_ok()
            && let Some(set) = &mut self.options.set_badge
        {
            let result = set(window, count.min(9999.0) as u16);
            self.report(result);
        }
    }

    fn channel(&mut self, window: &str, message: &Value) {
        let Some(channel) = NotificationChannel::snapshot(message) else {
            return;
        };
        if self.options.register_channel.is_some()
            && self
                .authorize(
                    window,
                    "notify.channel.register",
                    &channel_scope(Some(&channel.channel_id)),
                )
                .is_ok()
            && let Some(register) = &mut self.options.register_channel
        {
            let result = register(window, channel);
            self.report(result);
        }
    }

    fn request_permission(&mut self, window: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        let id = message["id"].as_str().unwrap_or_default();
        let channel = message["channel"].as_str();
        if self.options.request_permission.is_none()
            || (message.get("channel").is_some() && !channel.is_some_and(|s| bounded(s, 128)))
            || self
                .permissions
                .iter()
                .filter(|entry| entry.window == window)
                .count()
                >= MAX_PENDING
        {
            send(permission_result(id, false));
            return;
        }
        let Ok(signal) =
            self.authorize(window, "notify.permission.request", &channel_scope(channel))
        else {
            send(permission_result(id, false));
            return;
        };
        let pending = PendingPermission {
            window: window.to_owned(),
            id: id.into(),
            signal: signal.clone(),
            endpoint: self
                .runtime
                .as_ref()
                .and_then(|runtime| runtime.endpoint(window)),
            answer: Arc::new(AtomicU8::new(0)),
        };
        if let Some(prompt) = &mut self.options.request_permission {
            prompt(NotifyPermissionRequest {
                window_id: window.into(),
                channel: channel.map(str::to_owned),
                signal,
                answer: pending.answer.clone(),
                wake: self.wake.clone(),
            });
        }
        if let Some(result) = pending.result() {
            send(result);
        } else {
            self.permissions.push(pending);
        }
    }

    fn drain_interactions(&mut self, send: &mut dyn FnMut(&str, Value)) {
        while let Ok((receipt, event)) = self.rx.try_recv() {
            if receipt.signal.aborted() {
                continue;
            }
            let mut message = json!({"notificationId":receipt.id});
            match event {
                NotifyInteraction::Clicked => message["type"] = "notify.clicked".into(),
                NotifyInteraction::Action(id) => {
                    message["type"] = "notify.action".into();
                    message["actionId"] = id.into();
                }
                NotifyInteraction::Dismissed(reason) => {
                    message["type"] = "notify.dismissed".into();
                    if let Some(reason) = reason {
                        message["reason"] = json!(reason);
                    }
                    self.active
                        .remove(&(receipt.window.clone(), receipt.id.clone()));
                    receipt.signal.cancel();
                }
            }
            send(&receipt.window, message);
        }
    }

    fn cancel_permissions(&mut self, window: &str) {
        self.permissions.retain(|p| {
            if p.window == window {
                p.signal.cancel();
                return false;
            }
            true
        });
    }
}

impl ServiceHandler for NotifyService {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("notify", "1.0.0")
    }

    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        self.wake.attach(Some(&context));
        self.runtime = Some(context);
    }

    fn handle_message(&mut self, window: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        let operation = message["type"].as_str().unwrap_or_default();
        if !matches!(
            operation,
            "notify.send"
                | "notify.dismiss"
                | "notify.badge"
                | "notify.channel.register"
                | "notify.permission.request"
        ) {
            return;
        }
        if self.windows.insert(window.into())
            && let Some(controls) = &self.options.controls
        {
            send(json!({"type":"notify.controls","controls":controls}));
        }
        match operation {
            "notify.send" => send(self.send_notification(window, message)),
            "notify.dismiss" => {
                if let Some(id) = message["notificationId"].as_str() {
                    self.close(&(window.into(), id.into()));
                }
            }
            "notify.badge" => self.badge(window, message),
            "notify.channel.register" => self.channel(window, message),
            _ => self.request_permission(window, message, send),
        }
    }

    fn drain_messages(&mut self, send: &mut dyn FnMut(&str, Value)) {
        self.wake.begin_drain();
        self.permissions.retain(|pending| {
            if pending.signal.aborted() {
                return false;
            }
            let Some(result) = pending.result() else {
                return true;
            };
            match &pending.endpoint {
                Some(endpoint) => {
                    endpoint.reply(result);
                }
                None => send(&pending.window, result),
            }
            false
        });
        self.drain_interactions(send);
    }

    fn on_window_destroyed(&mut self, window: &str) {
        if !self.windows.remove(window) {
            return;
        }
        self.cancel_permissions(window);
        let active: Vec<_> = self
            .active
            .keys()
            .filter(|(id, _)| id == window)
            .cloned()
            .collect();
        for key in active {
            self.close(&key);
        }
        if let Some(destroy) = &mut self.options.destroy_window {
            let result = destroy(window);
            self.report(result);
        }
    }

    fn on_capability_revoked(&mut self, window: &str, capability: Option<&str>) {
        match capability {
            None | Some("notify:send") => self.on_window_destroyed(window),
            Some("notify:channel") => self.cancel_permissions(window),
            _ => {}
        }
    }

    fn on_unregistered(&mut self) {
        self.wake.attach(None);
        for window in self.windows.clone() {
            self.on_window_destroyed(&window);
        }
        self.runtime = None;
    }
}

impl Drop for NotifyService {
    fn drop(&mut self) {
        self.on_unregistered();
    }
}
