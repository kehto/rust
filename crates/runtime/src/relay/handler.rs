use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, Weak};

use serde_json::{Value, json};

use super::buffer::{Key, key};
use super::deferred::{Deferred, PlanKey};
use super::failure::{INVALID_DESTINATION, service_call};
use super::plan::{
    NO_PUBLISH_PLAN, PlanStatus, SERVICE_WARNING, UNPLANNED, approval_error, filters,
};
use super::publish::PendingPublish;
use super::read::Reader;
use super::{
    EventBuffer, RelayEncryption, RelayOptions, RuntimeConfigProvider, SubscriptionEntry,
    is_shell_kind_query, relay_plan_failure_reason,
};
use crate::permissions::{
    ApprovalSignal, OperationBinding, RuntimePermissions, snapshot_approval_envelope,
};
use crate::{RelayOperationPlan, RelayPlanningServiceHandler, ReplayDetector, ServiceHandler};

/// A borrowed registered relay service. Omit it to use the handler's fallback pool.
pub type RelayService<'a> = Option<&'a mut (dyn ServiceHandler + 'static)>;

pub(super) type RelayPlanner<'a> = Option<&'a mut dyn RelayPlanningServiceHandler>;

// Immediate execution keeps the exact planner borrowed during selection.
// A deferred plan must re-check the provider after validating the source.
enum PlanSource<'a> {
    Immediate(RelayPlanner<'a>),
    Deferred(RelayService<'a>),
}

/// Relay state belonging to a single runtime.
///
/// The caller checks source identity, domain grants and the ACL before dispatch,
/// rechecks each queued recipient before delivery, and calls [`Self::destroy_window`]
/// whenever an endpoint is removed or replaced. Browser and native event loops
/// can both drive [`Self::poll`].
pub struct RelayHandler {
    pub(super) options: RelayOptions,
    pub(crate) get_config_overrides: Option<RuntimeConfigProvider>,
    pub(super) buffer: EventBuffer,
    pub(super) reads: BTreeMap<Key, Reader>,
    pub(super) publishes: BTreeMap<Key, PendingPublish>,
    pub(super) replay: ReplayDetector,
    pub(super) warned: BTreeSet<&'static str>,
    pub(super) pubkeys: BTreeMap<String, String>,
    pub(super) outbox: Vec<(String, ApprovalSignal, Value)>,
    pub(super) pending: BTreeMap<PlanKey, Weak<()>>,
    pub(super) deferred: BTreeMap<PlanKey, Deferred>,
}

/// An immutable request snapshot, tied to the source that started planning.
///
/// The token is consumed on completion. Closing the subscription, superseding
/// it or retiring its window invalidates a late planner response.
pub struct PendingRelayPlan {
    pub(super) window_id: String,
    pub(super) message: Value,
    pub(super) operation: &'static str,
    pub(super) encryption: Option<RelayEncryption>,
    pub(super) binding: Option<OperationBinding>,
    token: Arc<()>,
}

impl PendingRelayPlan {
    /// NAP request captured before asynchronous destination selection.
    pub fn message(&self) -> &Value {
        &self.message
    }

    /// The authenticated caller, never read from the applet payload.
    pub fn window_id(&self) -> &str {
        &self.window_id
    }

    pub(super) fn key(&self) -> PlanKey {
        let field = if self.operation == "subscribe" {
            "subId"
        } else {
            "id"
        };
        (
            self.window_id.clone(),
            self.operation,
            text(&self.message, field).into(),
        )
    }
}

pub(super) fn text<'a>(message: &'a Value, field: &str) -> &'a str {
    message[field].as_str().unwrap_or_default()
}

pub(crate) fn missing_relay_executor(message: &Value) -> Value {
    let reason = match text(message, "type") {
        "relay.publish" | "relay.publishEncrypted" => NO_PUBLISH_PLAN,
        _ => UNPLANNED,
    };
    failure(message, reason)
}

pub(super) fn failure(message: &Value, reason: &str) -> Value {
    let id = text(message, "id");
    match text(message, "type") {
        "relay.subscribe" => {
            json!({"type":"relay.closed","subId":text(message,"subId"),"reason":reason})
        }
        "relay.query" => json!({"type":"relay.query.result","id":id,"error":reason}),
        operation => {
            json!({"type":format!("{operation}.result"),"id":id,"ok":false,"error":reason})
        }
    }
}

/// Construct a handler with explicit host I/O policy.
pub fn create_relay_handler(options: RelayOptions) -> RelayHandler {
    RelayHandler::new(options)
}

impl Default for RelayHandler {
    fn default() -> Self {
        Self::new(RelayOptions::default())
    }
}

impl RelayHandler {
    /// Initialize isolated replay, subscription, query and compatibility state.
    pub fn new(options: RelayOptions) -> Self {
        Self {
            buffer: EventBuffer::new(options.ring_buffer_size),
            replay: ReplayDetector::new(options.replay_window_seconds),
            get_config_overrides: None,
            options,
            reads: BTreeMap::new(),
            publishes: BTreeMap::new(),
            warned: BTreeSet::new(),
            pubkeys: BTreeMap::new(),
            outbox: Vec::new(),
            pending: BTreeMap::new(),
            deferred: BTreeMap::new(),
        }
    }

    /// Set the host-authenticated recipient key for local `p`-tag delivery.
    pub fn register_pubkey(&mut self, window_id: &str, pubkey: &str) {
        if pubkey.is_empty() {
            self.pubkeys.remove(window_id);
        } else {
            self.pubkeys.insert(window_id.into(), pubkey.into());
        }
    }

    /// View active window subscriptions, excluding temporary query readers.
    pub fn get_subscriptions(&self) -> &BTreeMap<(String, String), SubscriptionEntry> {
        self.buffer.get_subscriptions()
    }

    /// Read buffered local events in oldest-first order.
    pub fn get_buffered_events(&self) -> &VecDeque<Value> {
        self.buffer.get_buffered_events()
    }

    /// Update the ring limit without replacing live readers.
    pub fn set_buffer_size(&mut self, size: usize) {
        self.options.ring_buffer_size = size;
        self.buffer.set_buffer_size(size);
    }

    pub(super) fn refresh_buffer_size(&mut self) {
        if let Some(read) = &mut self.get_config_overrides {
            let size = read()
                .ring_buffer_size
                .unwrap_or(self.options.ring_buffer_size);
            self.buffer.set_buffer_size(size);
        }
    }

    /// Inject an unsigned, local kind 29000 shell event and return authorized routes.
    /// No event is issued if the host cannot generate a fresh identifier.
    pub fn inject_event(&mut self, topic: &str, payload: Value) -> Vec<(String, Value)> {
        let Some(id) = (self.options.random_id)() else {
            return Vec::new();
        };
        let event = json!({
            "id":format!("{:032x}{:032x}",u128::from_be_bytes(id),0),
            "pubkey":"0".repeat(64), "kind":29000, "created_at":(self.options.now)(),
            "tags":[["t",topic]], "content":payload.to_string(), "sig":"0".repeat(128)
        });
        self.refresh_buffer_size();
        self.buffer.buffer_and_deliver(event, None, |sub, _| {
            self.reads
                .get(&key(&sub.window_id, &sub.sub_id))
                .is_some_and(|r| !r.scoped && !r.signal.aborted())
        })
    }

    /// Handle an ACL-admitted message without operation permissions.
    /// A caller-selected network destination always requires explicit approval.
    pub fn handle_message(
        &mut self,
        window_id: &str,
        message: &Value,
        service: RelayService<'_>,
        send: &mut dyn FnMut(Value),
    ) {
        self.handle_message_with_permissions(window_id, message, service, None, send);
    }

    /// Plan, authorize and execute one operation, or retire a subscription.
    ///
    /// The permissions lock is released before UI, signing, cache access or
    /// transport I/O. Later deliveries use the captured approval signal.
    pub fn handle_message_with_permissions(
        &mut self,
        window_id: &str,
        message: &Value,
        mut service: RelayService<'_>,
        permissions: Option<&Mutex<RuntimePermissions>>,
        send: &mut dyn FnMut(Value),
    ) {
        if message["type"] == "relay.close" {
            let sub_id = text(message, "subId");
            if !sub_id.is_empty() && !self.is_query(window_id, sub_id) {
                let pending_key = (window_id.into(), "subscribe", sub_id.into());
                self.pending.remove(&pending_key);
                self.deferred.remove(&pending_key);
                self.close_read(&key(window_id, sub_id), service);
                send(json!({"type":"relay.closed","subId":sub_id,"message":""}));
            }
            return;
        }
        let Some(request) =
            self.begin_relay_plan_with_permissions(window_id, message, permissions, send)
        else {
            return;
        };
        let operation = request.operation;
        if operation == "query" && is_shell_kind_query(filters(message)) {
            service = None;
        }
        let mut service = match self.planner(&request, service) {
            Ok(planner) => planner,
            Err(error) => {
                self.finish_plan(
                    request,
                    Err(error),
                    PlanSource::Immediate(None),
                    permissions,
                    send,
                );
                return;
            }
        };
        let plan = match service.as_deref_mut() {
            Some(handler) => match service_call(|| {
                handler.plan_relay_operation_async(window_id, request.message())
            }) {
                Ok(Some(poller)) => {
                    self.defer(request, poller);
                    return;
                }
                Ok(None) => self.service_plan(&request, handler),
                Err(reason) => Err(reason),
            },
            None => self.fallback_plan(&request.message, operation),
        };
        self.finish_plan(
            request,
            plan,
            PlanSource::Immediate(service),
            permissions,
            send,
        );
    }

    /// Capture an unscoped request for a planner on another thread or event loop.
    ///
    /// Dispatch `relay.close` through [`Self::handle_message`] even when planning
    /// asynchronously. Unknown and reverse-direction messages are ignored.
    pub fn begin_relay_plan(
        &mut self,
        window_id: &str,
        message: &Value,
        send: &mut dyn FnMut(Value),
    ) -> Option<PendingRelayPlan> {
        self.begin_relay_plan_with_permissions(window_id, message, None, send)
    }

    /// Bind an external plan to the current document and permission generation.
    /// Pass the same authority to [`Self::complete_relay_plan`]. Regranting
    /// withdrawn access cannot revive an earlier plan.
    pub fn begin_relay_plan_with_permissions(
        &mut self,
        window_id: &str,
        message: &Value,
        permissions: Option<&Mutex<RuntimePermissions>>,
        send: &mut dyn FnMut(Value),
    ) -> Option<PendingRelayPlan> {
        let operation = match text(message, "type") {
            "relay.subscribe" => "subscribe",
            "relay.query" => "query",
            "relay.publish" => "publish",
            "relay.publishEncrypted" => "publishEncrypted",
            _ => return None,
        };
        let binding = match permissions
            .map(|manager| OperationBinding::capture(manager, window_id))
            .transpose()
        {
            Ok(binding) => binding,
            Err(error) => {
                send(failure(message, approval_error(error)));
                return None;
            }
        };
        let (message, encryption) = match self.prepare(window_id, message, operation) {
            Ok(prepared) => prepared,
            Err(reason) => {
                send(failure(message, &reason));
                return None;
            }
        };
        let request = PendingRelayPlan {
            window_id: window_id.into(),
            message,
            operation,
            encryption,
            binding,
            token: Arc::new(()),
        };
        self.pending.retain(|_, token| token.strong_count() > 0);
        self.deferred.remove(&request.key());
        self.pending
            .insert(request.key(), Arc::downgrade(&request.token));
        Some(request)
    }

    fn prepare(
        &self,
        window_id: &str,
        message: &Value,
        operation: &str,
    ) -> Result<(Value, Option<RelayEncryption>), String> {
        let invalid = match operation {
            "subscribe" => "invalid relay subscription",
            "query" => "invalid relay query",
            _ => "invalid event template",
        };
        let mut captured = snapshot_approval_envelope(message).ok_or(invalid)?;
        let encryption = if matches!(operation, "query" | "subscribe") {
            let sub_id = text(message, "subId");
            if operation == "subscribe" && (sub_id.is_empty() || self.is_query(window_id, sub_id)) {
                return Err(invalid.into());
            }
            if message
                .get("filters")
                .is_some_and(|values| !values.is_array())
                || filters(message).iter().any(|filter| !filter.is_object())
            {
                return Err(invalid.into());
            }
            if message.get("relay").is_some_and(|value| !value.is_string()) {
                return Err(INVALID_DESTINATION.into());
            }
            None
        } else {
            self.prepare_publish(window_id, &mut captured)?
        };
        Ok((captured, encryption))
    }

    fn planner<'a>(
        &mut self,
        request: &PendingRelayPlan,
        service: RelayService<'a>,
    ) -> Result<RelayPlanner<'a>, &'static str> {
        let Some(service) = service else {
            return Ok(None);
        };
        let Some(planner) = service_call(move || service.relay_planner())? else {
            self.warn_once(SERVICE_WARNING);
            return Err(if request.operation.starts_with("publish") {
                NO_PUBLISH_PLAN
            } else {
                UNPLANNED
            });
        };
        Ok(Some(planner))
    }

    fn service_plan(
        &self,
        request: &PendingRelayPlan,
        service: &mut dyn RelayPlanningServiceHandler,
    ) -> Result<RelayOperationPlan, &'static str> {
        let plan =
            service_call(|| service.plan_relay_operation(&request.window_id, &request.message))?;
        plan.map_err(|reason| match request.operation {
            _ if reason == super::RELAY_SERVICE_UNAVAILABLE => super::RELAY_SERVICE_UNAVAILABLE,
            "subscribe" => INVALID_DESTINATION,
            "query" => relay_plan_failure_reason(&reason),
            _ => NO_PUBLISH_PLAN,
        })
    }

    /// Complete a deferred plan. Only the original handler can redeem the token.
    /// Supply the same manager passed to [`Self::begin_relay_plan_with_permissions`],
    /// or `None` for [`Self::begin_relay_plan`]. A replaced source receives no reply.
    pub fn complete_relay_plan(
        &mut self,
        request: PendingRelayPlan,
        plan: Result<RelayOperationPlan, String>,
        service: RelayService<'_>,
        permissions: Option<&Mutex<RuntimePermissions>>,
        send: &mut dyn FnMut(Value),
    ) {
        self.finish_plan(
            request,
            plan.map_err(|e| relay_plan_failure_reason(&e)),
            PlanSource::Deferred(service),
            permissions,
            send,
        );
    }

    fn finish_plan(
        &mut self,
        request: PendingRelayPlan,
        plan: Result<RelayOperationPlan, &'static str>,
        source: PlanSource<'_>,
        permissions: Option<&Mutex<RuntimePermissions>>,
        send: &mut dyn FnMut(Value),
    ) {
        let key = request.key();
        let current = self
            .pending
            .get(&key)
            .is_some_and(|token| token.ptr_eq(&Arc::downgrade(&request.token)));
        if !current {
            return;
        }
        self.pending.remove(&key);
        let authority = match request.status(permissions) {
            Ok(PlanStatus::Ready(authority)) => Ok(authority),
            Ok(PlanStatus::Replaced) => return,
            Err(error) => Err(approval_error(error)),
        };
        let authorized = authority.and_then(|authority| {
            let mut plan = plan?;
            let service = match source {
                PlanSource::Immediate(planner) => planner,
                PlanSource::Deferred(service) => self.planner(&request, service)?,
            };
            plan.operation = request.operation.into();
            let signal = self.authorize(&request, &mut plan, authority)?;
            Ok((plan, signal, service))
        });
        match authorized {
            Err(error) => {
                if let Some(response) = request.rejection(permissions, error) {
                    send(response);
                }
            }
            Ok((plan, signal, service)) if !signal.aborted() => {
                if request.operation.starts_with("publish") {
                    self.publish(request, plan, signal, service, send);
                } else {
                    self.open_read(request, plan, signal, service, send);
                }
            }
            _ => {}
        }
    }

    pub(super) fn cancel_plans(&mut self, window_id: &str, publishes: bool) -> Vec<PlanKey> {
        let mut removed = Vec::new();
        self.pending.retain(|key, token| {
            if key.0 == window_id && key.1.starts_with("publish") == publishes {
                if token.strong_count() > 0 {
                    removed.push(key.clone());
                }
                false
            } else {
                true
            }
        });
        for key in &removed {
            self.deferred.remove(key);
        }
        removed
    }

    /// Drop every registration, adapter handle, reservation and pending plan.
    /// The host unregisters its services separately.
    pub fn clear(&mut self) {
        self.pending.clear();
        self.deferred.clear();
        self.reads.clear();
        self.publishes.clear();
        self.replay.clear();
        self.buffer = EventBuffer::new(self.options.ring_buffer_size);
        self.pubkeys.clear();
        self.outbox.clear();
    }
}
