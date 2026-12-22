use super::super::{access::network, lower_hex};
use super::types::*;
use crate::{LegacyWarning, approval::resource, is_approval_denial, permissions_enabled};
use indexmap::{IndexMap, IndexSet};
use kehto_runtime::{
    ApprovalSignal, ServiceDescriptor, ServiceEndpoint, ServiceHandler, ServiceRuntimeContext,
};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};

const LEGACY: &str = "[FW-DM-LEGACY-001] Configure an approval-aware DM adapter with immutable relay planning. Legacy adapter execution is deprecated. Warning once per service instance.";
const MAX_PENDING: usize = 1024;
const NOT_FOUND: &str = "subscription not found";

/// Transport and host diagnostic hook for the DM service.
pub struct DmServiceOptions {
    /// A host-owned messaging implementation.
    pub adapter: Box<dyn DmAdapter>,
    /// Reports host-only authorization once per service instance.
    pub warning: LegacyWarning,
}

impl DmServiceOptions {
    /// Configure an adapter with the default host diagnostic.
    pub fn new(adapter: impl DmAdapter + 'static) -> Self {
        Self {
            adapter: Box::new(adapter),
            warning: LegacyWarning::new(),
        }
    }
}

struct Access {
    relays: Vec<String>,
    signal: ApprovalSignal,
}

struct Live {
    window: String,
    endpoint: Option<ServiceEndpoint>,
    pending: mpsc::Receiver<DmMessage>,
    notified: Arc<AtomicBool>,
    signal: ApprovalSignal,
}

impl Live {
    fn drain(&self, id: &str, send: &mut dyn FnMut(Value)) {
        self.notified.store(false, Ordering::Release);
        for message in self.pending.try_iter().take(MAX_PENDING) {
            if self.signal.aborted() {
                break;
            }
            let push = json!({"type":"dm.message","subscriptionId":id,"message":message});
            if let Some(endpoint) = &self.endpoint {
                if !endpoint.push(push) {
                    break;
                }
            } else {
                send(push);
            }
        }
    }
}

/// A NAP-DM registration. Every live subscription belongs to one source document.
///
/// Pending notifications are bounded per subscription. The adapter owns history,
/// so a slow reader can resynchronize through `dm.messages`.
pub struct DmService {
    options: DmServiceOptions,
    runtime: Option<ServiceRuntimeContext>,
    live: IndexMap<String, Live>,
    closed: bool,
}

/// Route direct messages through a single host adapter. A runtime drains deferred
/// notifications automatically through `Runtime::drain_deliveries`. Standalone
/// users call [`ServiceHandler::drain_messages`] to forward later notifications.
pub fn create_dm_service(options: DmServiceOptions) -> DmService {
    DmService {
        options,
        runtime: None,
        live: IndexMap::new(),
        closed: false,
    }
}

pub(super) fn check(signal: &ApprovalSignal) -> DmResult<()> {
    signal.check().map_err(|_| "cancelled")
}

impl DmService {
    fn authorize(
        &mut self,
        window: &str,
        op: &str,
        plan: DmRelayOperation,
        resources: &[String],
    ) -> DmResult<Access> {
        let scoped = permissions_enabled(self.runtime.as_ref());
        if !scoped {
            self.options.warning.warn_once(LEGACY);
        }
        let relays = self
            .options
            .adapter
            .plan_relays(plan)
            .into_iter()
            .collect::<IndexSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let mut requirements = vec![];
        if scoped {
            if relays.is_empty() {
                return Err("unavailable");
            }
            requirements.extend(resources.iter().map(|key| resource("dm", op, key)));
            for relay in &relays {
                requirements.push(network("dm", op, relay).ok_or("forbidden")?);
            }
        }
        let signal = if let Some(runtime) = &self.runtime {
            runtime
                .authorize_with_signal(window, op, &requirements)
                .map_err(|status| {
                    if is_approval_denial(status) {
                        "forbidden"
                    } else {
                        "unavailable"
                    }
                })?
        } else {
            ApprovalSignal::default()
        };
        Ok(Access { relays, signal })
    }

    fn subscribe(&mut self, window: &str, request: DmSubscribeRequest) -> DmResult<Value> {
        let access = self.authorize(
            window,
            "dm.subscribe",
            DmRelayOperation::Subscribe,
            request.conversation_id.as_slice(),
        )?;
        let (tx, pending) = mpsc::sync_channel(MAX_PENDING);
        let filter = request.clone();
        let signal = access.signal.clone();
        // The first drain follows the subscribe acknowledgement. A later
        // batch needs one host wake, including when a native provider calls in.
        let notified = Arc::new(AtomicBool::new(true));
        let queued = notified.clone();
        let runtime = self.runtime.clone();
        let listener = Arc::new(move |message: DmMessage| {
            if !signal.aborted()
                && filter.accepts(&message)
                && lower_hex(&message.sender_pubkey)
                && tx.try_send(message).is_ok()
                && !queued.swap(true, Ordering::AcqRel)
                && let Some(runtime) = &runtime
            {
                runtime.wake();
            }
        });
        let result = self.options.adapter.subscribe_with_relays(
            &request,
            listener,
            &access.relays,
            &access.signal,
        )?;
        let id = &result.subscription_id;
        if id.is_empty() || self.live.contains_key(id) {
            // A broken adapter reused an identifier. Stop both routes instead
            // of allowing one document to receive another's notifications.
            if let Some(previous) = self.live.shift_remove(id) {
                previous.signal.cancel();
            }
            access.signal.cancel();
            let _ = self.options.adapter.unsubscribe(id);
            return Err("unavailable");
        }
        if access.signal.aborted() {
            let _ = self.options.adapter.unsubscribe(id);
            return Err("cancelled");
        }
        let endpoint = self
            .runtime
            .as_ref()
            .and_then(|runtime| runtime.endpoint(window));
        self.live.insert(
            id.clone(),
            Live {
                window: window.into(),
                endpoint,
                pending,
                notified,
                signal: access.signal,
            },
        );
        Ok(json!(result))
    }

    fn stop(&mut self, id: &str) -> DmResult<DmOk> {
        let sub = self.live.shift_remove(id).ok_or(NOT_FOUND)?;
        sub.signal.cancel();
        self.options.adapter.unsubscribe(id)
    }

    fn retire(&mut self, window: Option<&str>) {
        let ids = self
            .live
            .iter()
            .filter(|(_, sub)| window.is_none_or(|id| sub.window == id))
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        for id in ids {
            let _ = self.stop(&id);
        }
    }

    /// Stop live subscriptions and close the adapter once. Further requests fail closed.
    pub fn dispose(&mut self) {
        if !self.closed {
            self.closed = true;
            self.retire(None);
            self.options.adapter.close();
        }
    }

    fn execute(&mut self, window: &str, kind: &str, input: &Value) -> DmResult<Value> {
        if self.closed {
            return Err("unavailable");
        }
        match kind {
            "dm.status" => Ok(json!(self.options.adapter.status()?)),
            "dm.conversations" => {
                let query = serde_json::from_value(input.clone()).map_err(|_| "invalid request")?;
                let access = self.authorize(window, kind, DmRelayOperation::History, &[])?;
                let page = self.options.adapter.conversations_with_relays(
                    &query,
                    &access.relays,
                    &access.signal,
                )?;
                check(&access.signal)?;
                Ok(json!(page))
            }
            "dm.messages" => {
                let query: DmMessageQuery =
                    serde_json::from_value(input.clone()).map_err(|_| "invalid request")?;
                let access = self.authorize(
                    window,
                    kind,
                    DmRelayOperation::History,
                    std::slice::from_ref(&query.conversation_id),
                )?;
                let mut page = self.options.adapter.messages_with_relays(
                    &query,
                    &access.relays,
                    &access.signal,
                )?;
                check(&access.signal)?;
                page.messages.retain(|message| {
                    message.conversation_id == query.conversation_id
                        && lower_hex(&message.sender_pubkey)
                });
                Ok(json!(page))
            }
            "dm.send" => {
                let request: DmSendRequest =
                    serde_json::from_value(input.clone()).map_err(|_| "invalid recipient")?;
                request.validate().map_err(|_| "invalid recipient")?;
                let access =
                    self.authorize(window, kind, DmRelayOperation::Send, &request.recipients)?;
                let result = self.options.adapter.send_with_relays(
                    &request,
                    &access.relays,
                    &access.signal,
                )?;
                check(&access.signal)?;
                Ok(json!(result))
            }
            "dm.subscribe" => self.subscribe(
                window,
                serde_json::from_value(input.clone()).map_err(|_| "invalid request")?,
            ),
            _ => {
                let id = input["subscriptionId"].as_str().ok_or(NOT_FOUND)?;
                if !self.live.get(id).is_some_and(|s| s.window == window) {
                    return Err(NOT_FOUND);
                }
                Ok(json!(self.stop(id)?))
            }
        }
    }
}

impl Drop for DmService {
    fn drop(&mut self) {
        self.dispose();
    }
}

impl ServiceHandler for DmService {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("dm", "1.0.0")
    }
    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        self.retire(None);
        self.runtime = Some(context);
    }
    fn on_unregistered(&mut self) {
        self.retire(None);
        self.runtime = None;
    }
    fn on_window_destroyed(&mut self, window: &str) {
        self.retire(Some(window));
    }
    fn on_capability_revoked(&mut self, window: &str, capability: Option<&str>) {
        if capability.is_none_or(|cap| cap == "dm:read") {
            self.retire(Some(window));
        }
    }
    fn handle_message(&mut self, window: &str, input: &Value, send: &mut dyn FnMut(Value)) {
        let kind = input["type"].as_str().unwrap_or_default();
        if !matches!(
            kind,
            "dm.status"
                | "dm.conversations"
                | "dm.messages"
                | "dm.send"
                | "dm.subscribe"
                | "dm.unsubscribe"
        ) {
            return;
        }
        let mut result = self
            .execute(window, kind, input)
            .unwrap_or_else(|error| json!({"error":error}));
        result["id"] = input["id"].as_str().unwrap_or_default().into();
        result["type"] = format!("{kind}.result").into();
        let started = result["subscriptionId"].as_str().map(str::to_owned);
        send(result);
        if let Some(id) = started
            && let Some(live) = self.live.get(&id)
        {
            live.drain(&id, send);
        }
    }

    fn drain_messages(&mut self, send: &mut dyn FnMut(&str, Value)) {
        for (id, live) in &self.live {
            live.drain(id, &mut |message| send(&live.window, message));
        }
    }
}
