//! Shared serial and BLE selection, ownership and teardown.
//!
//! First authorize a chooser. Then approve its opaque private scope before
//! the adapter touches a port or connects GATT. The applet cannot nominate
//! the selected device by putting a key into its request.

use super::session::{DeviceError, DeviceResult, Events, authorize, permissions, reply};
use crate::approval::resource;
use kehto_firewall::PermissionRequirement;
use kehto_runtime::{ApprovalSignal, ServiceDescriptor, ServiceHandler, ServiceRuntimeContext};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Maximum bytes in one serial or GATT value, matching kehto/web.
pub const MAX_DEVICE_BYTES: usize = 1024 * 1024;

/// Host-selected session state for a serial or Bluetooth peripheral.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceState {
    /// A peripheral is being opened.
    Opening,
    /// The peripheral is ready.
    #[default]
    Open,
    /// The peripheral has stopped.
    Closed,
}

/// A chooser returns a private scope prefixed with `serial:device:` or
/// `ble:device:`, followed by 1 through 256 ASCII letters, digits, hyphens
/// or underscores. Never open the peripheral in this callback.
pub type DeviceSelector<R> =
    Box<dyn FnMut(&R, &str, &ApprovalSignal) -> DeviceResult<String> + Send>;

/// Open a chosen and approved peripheral.
pub type DeviceOpen<R, S> = Box<dyn FnMut(&R, &DeviceContext) -> DeviceResult<S> + Send>;

/// Close the native handle. The context can already be revoked during cleanup.
pub type DeviceClose =
    Box<dyn FnMut(&str, Option<&str>, &DeviceContext) -> DeviceResult<()> + Send>;

/// Release any remaining host resources tied to this window.
pub type DeviceWindowCleanup = Box<dyn FnMut(&str) + Send>;

/// Runtime-owned context. Retain its clone in a read loop or notification
/// callback. Delivery stops on disconnect, close, revocation or replacement.
#[derive(Clone)]
pub struct DeviceContext {
    /// Trusted window ID supplied by the runtime.
    pub window_id: String,
    /// Approved host-private device key. Never send this value to the applet.
    pub device_scope: String,
    /// Cancellation of the current operation.
    pub signal: ApprovalSignal,
    pub(super) domain: &'static str,
    pub(super) events: Events,
    pub(super) subscription: Option<Arc<super::ble::Subscription>>,
}

impl DeviceContext {
    /// Publish peripheral availability to the owner of the current session.
    pub fn emit_state(&self, state: DeviceState) -> bool {
        self.active() && self.events.emit(json!({"type":"state","state":state}))
    }

    /// Mark a backend disconnect. The first call ends delivery permanently.
    pub fn emit_closed(&self, reason: Option<&str>) -> bool {
        let mut event = json!({"type":"closed"});
        if let Some(reason) = reason {
            event["reason"] = json!(reason);
        }
        self.active() && self.events.emit(event)
    }

    /// Check cancellation before delayed host work.
    pub fn active(&self) -> bool {
        !self.signal.aborted() && self.events.live()
    }

    pub(super) fn operation(
        &self,
        runtime: &ServiceRuntimeContext,
        operation: &str,
        scope: &str,
    ) -> DeviceResult<Self> {
        let requirements = [
            PermissionRequirement::interface(self.domain),
            resource(self.domain, operation, scope),
        ];
        let signal = authorize(runtime, &self.window_id, operation, &requirements)?;
        Ok(Self {
            signal,
            ..self.clone()
        })
    }
}

pub(super) struct Connection {
    pub context: DeviceContext,
    pub subscriptions: BTreeMap<String, ApprovalSignal>,
}

impl Connection {
    fn stop(&self) {
        self.context.events.close();
        for subscription in self.subscriptions.values() {
            subscription.cancel();
        }
    }
}

pub(super) trait Peripheral: Send {
    type Request;
    const DOMAIN: &'static str;
    const DESCRIPTION: &'static str;
    const EVENT: &'static str;

    fn supported(&self, action: &str) -> Option<bool>;
    fn parse(value: &Value) -> DeviceResult<Self::Request>;
    fn select(&mut self) -> Option<&mut DeviceSelector<Self::Request>>;
    fn open(
        &mut self,
        request: &Self::Request,
        context: &DeviceContext,
    ) -> DeviceResult<(String, Value)>;
    fn operation(
        &mut self,
        message: &Value,
        id: &str,
        live: &mut Connection,
        runtime: &ServiceRuntimeContext,
    ) -> DeviceResult<Value>;
    fn close(&mut self) -> Option<&mut DeviceClose>;
    fn disconnect(
        &mut self,
        id: &str,
        reason: Option<&str>,
        ctx: &DeviceContext,
    ) -> DeviceResult<()> {
        self.close().ok_or(DeviceError::UNSUPPORTED)?(id, reason, ctx)
    }
    fn cleanup(&mut self) -> Option<&mut DeviceWindowCleanup>;
}

/// A serial or BLE service registered under its own domain. Construct one
/// with [`super::create_serial_service`] or [`super::create_ble_service`].
pub struct PeripheralService<H> {
    hooks: H,
    runtime: Option<ServiceRuntimeContext>,
    sessions: BTreeMap<String, BTreeMap<String, Connection>>,
}

impl<H> PeripheralService<H> {
    pub(super) fn new(hooks: H) -> Self {
        Self {
            hooks,
            runtime: None,
            sessions: BTreeMap::new(),
        }
    }
}

fn valid_scope(domain: &str, scope: &str) -> bool {
    scope
        .strip_prefix(domain)
        .and_then(|s| s.strip_prefix(":device:"))
        .is_some_and(|id| {
            (1..=256).contains(&id.len())
                && id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        })
}

fn select<H: Peripheral>(
    hooks: &mut H,
    window: &str,
    runtime: &ServiceRuntimeContext,
    request: &H::Request,
) -> DeviceResult<DeviceContext> {
    let domain = H::DOMAIN;
    let select = format!("{domain}.select");
    let open = format!("{domain}.open");
    let endpoint = runtime.endpoint(window).ok_or(DeviceError::POLICY_DENIED)?;
    let choose = [
        PermissionRequirement::interface(domain),
        resource(domain, &select, &format!("{domain}:chooser")),
    ];
    let signal = authorize(
        runtime,
        window,
        if domain == "serial" { &open } else { &select },
        &choose,
    )?;
    let chooser = hooks.select().ok_or(DeviceError::POLICY_DENIED)?;
    let scope = chooser(request, window, &signal)?;
    if !valid_scope(domain, &scope) || signal.aborted() {
        return Err(DeviceError::POLICY_DENIED);
    }
    let mut permissions = vec![resource(domain, &open, &scope)];
    if domain == "ble" {
        permissions.insert(0, PermissionRequirement::interface(domain));
    }
    let signal = authorize(runtime, window, &open, &permissions)?;
    Ok(DeviceContext {
        window_id: window.into(),
        device_scope: scope,
        domain,
        events: Events::new(H::EVENT, endpoint, signal.clone()),
        signal,
        subscription: None,
    })
}

fn open<H: Peripheral>(
    service: &mut PeripheralService<H>,
    window: &str,
    msg: &Value,
    send: &mut dyn FnMut(Value),
) -> DeviceResult<()> {
    let request = H::parse(&msg["request"])?;
    let runtime = permissions(service.runtime.as_ref())?;
    let ctx = select(&mut service.hooks, window, runtime, &request)?;
    let (id, session) = service
        .hooks
        .open(&request, &ctx)
        .inspect_err(|_| ctx.events.close())?;
    let sessions = service.sessions.entry(window.into()).or_default();
    sessions.retain(|previous, entry| {
        let ended = entry.context.events.ended();
        if ended && *previous == id {
            entry.stop();
        }
        !ended
    });
    if id.is_empty() || sessions.contains_key(&id) || ctx.signal.aborted() {
        ctx.events.close();
        let _ = service.hooks.disconnect(&id, Some("policy denied"), &ctx);
        return Err(DeviceError::POLICY_DENIED);
    }
    let closed = session["state"] == "closed";
    ctx.events
        .publish(&id, reply(msg, Ok(json!({"session":session}))), send);
    if closed || ctx.events.ended() {
        ctx.events.close();
    } else {
        sessions.insert(
            id,
            Connection {
                context: ctx,
                subscriptions: BTreeMap::new(),
            },
        );
    }
    Ok(())
}

fn session_action<H: Peripheral>(
    service: &mut PeripheralService<H>,
    window: &str,
    msg: &Value,
    action: &str,
) -> DeviceResult<Value> {
    // Web serial checks byte validity before reporting ownership. Validate
    // missing writes here so that a live write only decodes its frame once.
    let missing = || {
        if H::DOMAIN == "serial" && action == "write" && bytes(&msg["data"]).is_err() {
            DeviceError::INVALID_DATA
        } else {
            DeviceError::SESSION_NOT_FOUND
        }
    };
    let id = msg["sessionId"].as_str().ok_or_else(missing)?;
    let sessions = service.sessions.get_mut(window).ok_or_else(missing)?;
    let live = sessions
        .get_mut(id)
        .filter(|live| live.context.active())
        .ok_or_else(missing)?;
    if action == "close" {
        if msg.get("reason").is_some_and(|v| !v.is_string()) {
            return Err(DeviceError::INVALID_DATA);
        }
        live.stop();
        let result = service
            .hooks
            .disconnect(id, msg["reason"].as_str(), &live.context);
        sessions.remove(id);
        result?;
        return Ok(json!({}));
    }
    service
        .hooks
        .operation(msg, id, live, permissions(service.runtime.as_ref())?)
}

fn retire<H: Peripheral>(service: &mut PeripheralService<H>, window: &str, reason: &str) {
    for (id, live) in service.sessions.remove(window).unwrap_or_default() {
        let ended = live.context.events.ended();
        live.stop();
        if !ended {
            let _ = service.hooks.disconnect(&id, Some(reason), &live.context);
        }
    }
}

impl<H: Peripheral> ServiceHandler for PeripheralService<H> {
    fn descriptor(&self) -> ServiceDescriptor {
        super::descriptor(H::DOMAIN, H::DESCRIPTION)
    }

    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        self.runtime = Some(context);
    }

    fn on_unregistered(&mut self) {
        for window in self.sessions.keys().cloned().collect::<Vec<_>>() {
            self.on_window_destroyed(&window);
        }
        self.runtime = None;
    }

    fn on_permission_revoked(&mut self, window: &str) {
        retire(self, window, "policy denied");
    }

    fn on_capability_revoked(&mut self, window: &str, capability: Option<&str>) {
        if capability.is_none() {
            self.on_permission_revoked(window);
        }
    }

    fn on_window_destroyed(&mut self, window: &str) {
        retire(self, window, "window destroyed");
        if let Some(cleanup) = self.hooks.cleanup() {
            cleanup(window);
        }
    }

    fn handle_message(&mut self, window: &str, msg: &Value, send: &mut dyn FnMut(Value)) {
        let Some((domain, action)) = msg["type"].as_str().and_then(|kind| kind.split_once('.'))
        else {
            return;
        };
        if domain != H::DOMAIN {
            return;
        }
        match self.hooks.supported(action) {
            None => (),
            Some(false) => send(reply(
                msg,
                Ok(json!({"error":format!("{domain}.{action} unavailable")})),
            )),
            Some(true) if action == "open" => {
                if let Err(error) = open(self, window, msg, send) {
                    send(reply(msg, Err(error)));
                }
            }
            Some(true) => send(reply(msg, session_action(self, window, msg, action))),
        }
    }
}

pub(super) fn valid_label(label: &Option<String>) -> bool {
    label
        .as_ref()
        .is_none_or(|value| value.encode_utf16().count() <= 256)
}

pub(super) fn bytes(value: &Value) -> DeviceResult<Vec<u8>> {
    value
        .as_array()
        .filter(|v| v.len() <= MAX_DEVICE_BYTES)
        .ok_or(DeviceError::INVALID_DATA)?
        .iter()
        .map(|v| {
            v.as_u64()
                .and_then(|n| u8::try_from(n).ok())
                .ok_or(DeviceError::INVALID_DATA)
        })
        .collect()
}

pub(super) fn parse<T: serde::de::DeserializeOwned>(value: &Value) -> DeviceResult<T> {
    // All optional NAP-SERIAL/BLE fields may be absent, none admit JSON null.
    fn invalid(value: &Value, depth: usize) -> bool {
        depth > 16
            || match value {
                Value::Null => true,
                Value::Array(values) => values.iter().any(|entry| invalid(entry, depth + 1)),
                Value::Object(object) => object.values().any(|entry| invalid(entry, depth + 1)),
                _ => false,
            }
    }
    if invalid(value, 0) || !value.is_object() {
        return Err(DeviceError::INVALID_DATA);
    }
    serde_json::from_value(value.clone()).map_err(|_| DeviceError::INVALID_DATA)
}
