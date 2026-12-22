//! Approval and notification lifetimes for NAP-BLE, napplet/naps#62.

use super::ble_types::*;
use super::ports::{
    Connection, DeviceClose, DeviceContext, DeviceOpen, DeviceSelector, DeviceWindowCleanup,
    MAX_DEVICE_BYTES, Peripheral, PeripheralService, bytes, parse,
};
use super::session::{DeviceError, DeviceResult};
use kehto_runtime::ServiceRuntimeContext;
use serde_json::{Value, json};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use uuid::Uuid;

/// Host context for a single approved GATT operation.
pub type BleServiceContext = DeviceContext;

pub(super) struct Subscription {
    target: BleAttribute,
    resolved: OnceLock<(Uuid, Uuid)>,
    active: Arc<AtomicBool>,
}

impl DeviceContext {
    /// Emit a value from the approved `subscribe` callback. Use the actual
    /// resolved characteristic UUIDs. A stale or unrelated callback returns false.
    pub fn emit_notification(&self, service: Uuid, characteristic: Uuid, data: &[u8]) -> bool {
        let Some(subscription) = &self.subscription else {
            return false;
        };
        if !self.active()
            || !subscription.active.load(Ordering::Acquire)
            || !subscription.target.matches(service, characteristic)
            || data.len() > MAX_DEVICE_BYTES
            || *subscription
                .resolved
                .get_or_init(|| (service, characteristic))
                != (service, characteristic)
        {
            return false;
        }
        self.events.emit(json!({"type":"notification","target":{ "service":service, "characteristic":characteristic },"data":data}))
    }
}

/// A GATT discovery hook. Return only services covered by the device grant.
pub type BleServices =
    Box<dyn FnMut(&str, &BleServiceContext) -> DeviceResult<Vec<BleService>> + Send>;
/// Read one approved characteristic or descriptor.
pub type BleRead =
    Box<dyn FnMut(&str, &BleAttribute, &BleServiceContext) -> DeviceResult<Vec<u8>> + Send>;
/// Write bytes to one approved characteristic or descriptor.
pub type BleWrite = Box<
    dyn FnMut(
            &str,
            &BleAttribute,
            &[u8],
            Option<BleWriteOptions>,
            &BleServiceContext,
        ) -> DeviceResult<()>
        + Send,
>;
/// Start or stop notifications for a single approved characteristic.
pub type BleSubscription =
    Box<dyn FnMut(&str, &BleAttribute, &BleServiceContext) -> DeviceResult<()> + Send>;

/// Host callbacks for the Bluetooth service. Backend handles stay private.
#[derive(Default)]
pub struct BleServiceOptions {
    /// Choose a private `ble:device:<key>` without connecting.
    pub select: Option<DeviceSelector<BleOpenRequest>>,
    /// Connect only to the approved private scope.
    pub open: Option<DeviceOpen<BleOpenRequest, BleSession>>,
    /// List authorized characteristics.
    pub services: Option<BleServices>,
    /// Read one characteristic or descriptor value.
    pub read: Option<BleRead>,
    /// Write one characteristic or descriptor value.
    pub write: Option<BleWrite>,
    /// Start notifications. Retain the supplied context for subsequent events.
    pub subscribe: Option<BleSubscription>,
    /// Stop notifications for this applet and target.
    pub unsubscribe: Option<BleSubscription>,
    /// Stop all notifications and close the connection.
    pub close: Option<DeviceClose>,
    /// Release remaining window resources.
    pub destroy_window: Option<DeviceWindowCleanup>,
}

/// The runtime handler for Bluetooth LE. [`BleService`] describes a GATT service.
pub type BleServiceHandler = PeripheralService<BleServiceOptions>;

/// Create a Bluetooth LE handler. Each read, write and notification
/// subscription is authorized for the exact target selected at dispatch.
///
/// ```
/// use kehto_services::{BleServiceOptions,create_ble_service};
/// use kehto_runtime::ServiceHandler;
/// let ble = create_ble_service(BleServiceOptions::default());
/// assert_eq!(ble.descriptor().name, "ble");
/// ```
pub fn create_ble_service(options: BleServiceOptions) -> BleServiceHandler {
    PeripheralService::new(options)
}

fn set_notifications(
    hook: &mut BleSubscription,
    live: &mut Connection,
    id: &str,
    target: &BleAttribute,
    mut context: DeviceContext,
    subscribe: bool,
) -> DeviceResult<Value> {
    let scope = target.scope(&context.device_scope);
    let active = Arc::new(AtomicBool::new(subscribe));
    if subscribe {
        context.subscription = Some(Arc::new(Subscription {
            target: target.clone(),
            resolved: OnceLock::new(),
            active: active.clone(),
        }));
    }
    hook(id, target, &context).inspect_err(|_| active.store(false, Ordering::Release))?;
    if let Some(previous) = live.subscriptions.remove(&scope) {
        previous.store(false, Ordering::Release);
    }
    if subscribe {
        live.subscriptions.insert(scope, active);
    }
    Ok(json!({}))
}

impl Peripheral for BleServiceOptions {
    type Request = BleOpenRequest;
    const DOMAIN: &'static str = "ble";
    const EVENT: &'static str = "ble.event";

    fn supported(&self, action: &str) -> Option<bool> {
        Some(match action {
            "open" => self.open.is_some() && self.close.is_some(),
            "services" => self.services.is_some(),
            "read" => self.read.is_some(),
            "write" => self.write.is_some(),
            "subscribe" => self.subscribe.is_some(),
            "unsubscribe" => self.unsubscribe.is_some(),
            "close" => self.close.is_some(),
            _ => return None,
        })
    }

    fn parse(value: &Value) -> DeviceResult<Self::Request> {
        let request: BleOpenRequest = parse(value)?;
        if !request.valid() {
            return Err(DeviceError::INVALID_DATA);
        }
        Ok(request)
    }

    fn select(&mut self) -> Option<&mut DeviceSelector<Self::Request>> {
        self.select.as_mut()
    }

    fn open(
        &mut self,
        request: &Self::Request,
        context: &DeviceContext,
    ) -> DeviceResult<(String, Value)> {
        let session = self.open.as_mut().ok_or(DeviceError::UNSUPPORTED)?(request, context)?;
        let public = json!(session);
        Ok((session.id, public))
    }

    fn operation(
        &mut self,
        message: &Value,
        id: &str,
        live: &mut Connection,
        runtime: &ServiceRuntimeContext,
    ) -> DeviceResult<Value> {
        let op = message["type"].as_str().ok_or(DeviceError::INVALID_DATA)?;
        let scope = &live.context.device_scope;
        if op == "ble.services" {
            let context = live.context.operation(runtime, op, scope)?;
            let services = self.services.as_mut().ok_or(DeviceError::UNSUPPORTED)?(id, &context)?;
            return Ok(json!({"services":services}));
        }
        let target: BleAttribute = parse(&message["target"])?;
        if !target.valid(matches!(op, "ble.subscribe" | "ble.unsubscribe")) {
            return Err(DeviceError::INVALID_DATA);
        }
        let scope = target.scope(scope);
        let authorize = || live.context.operation(runtime, op, &scope);
        match op {
            "ble.read" => {
                let data = self.read.as_mut().ok_or(DeviceError::UNSUPPORTED)?(
                    id,
                    &target,
                    &authorize()?,
                )?;
                if data.len() > MAX_DEVICE_BYTES {
                    return Err(DeviceError::INVALID_DATA);
                }
                Ok(json!({"data":data}))
            }
            "ble.write" => {
                let data = bytes(&message["data"])?;
                let opts = message
                    .get("options")
                    .map(parse::<BleWriteOptions>)
                    .transpose()?;
                self.write.as_mut().ok_or(DeviceError::UNSUPPORTED)?(
                    id,
                    &target,
                    &data,
                    opts,
                    &authorize()?,
                )?;
                Ok(json!({}))
            }
            _ => {
                let subscribe = op == "ble.subscribe";
                let hook = if subscribe {
                    self.subscribe.as_mut()
                } else {
                    self.unsubscribe.as_mut()
                };
                set_notifications(
                    hook.ok_or(DeviceError::UNSUPPORTED)?,
                    live,
                    id,
                    &target,
                    authorize()?,
                    subscribe,
                )
            }
        }
    }

    fn close(&mut self) -> Option<&mut DeviceClose> {
        self.close.as_mut()
    }

    fn cleanup(&mut self) -> Option<&mut DeviceWindowCleanup> {
        self.destroy_window.as_mut()
    }
}
