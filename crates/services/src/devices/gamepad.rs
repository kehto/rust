//! NAP-GAMEPAD at napplet/naps#130, 0b28f77e.
//!
//! The native reader and focus resolver stay in the host. A browser host must
//! also deny the iframe the native `gamepad` feature via Permissions Policy.

use crate::approval::resource;
use kehto_runtime::{
    ApprovalFailure, ApprovalSignal, ServiceDescriptor, ServiceEndpoint, ServiceHandler,
    ServiceRuntimeContext,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

/// Button state from the host's native gamepad reader.
#[derive(Clone, Debug, Default)]
pub struct GamepadButtonSample {
    /// Analog travel, clamped to 0 through 1.
    pub value: f64,
    /// The device's digital press indication.
    pub pressed: bool,
    /// Omit when the device has no touch sensing.
    pub touched: Option<bool>,
}

/// One occupied native controller slot. Disconnected slots become JSON null.
#[derive(Clone, Debug, Default)]
pub struct GamepadPadSample {
    /// Stable slot assigned by the host.
    pub index: usize,
    /// A display label that conveys no authority.
    pub id: String,
    /// Layout name, such as `standard`.
    pub mapping: String,
    /// Whether this slot still has a controller.
    pub connected: bool,
    /// Host timestamp in milliseconds.
    pub timestamp: f64,
    /// Axis positions in mapping order.
    pub axes: Vec<f64>,
    /// Buttons in mapping order.
    pub buttons: Vec<GamepadButtonSample>,
}

/// Why the host cannot read native controllers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GamepadUnavailableReason {
    /// The user or host policy denied input.
    Blocked,
    /// No native reader or no functioning approval service.
    Unavailable,
}

impl GamepadUnavailableReason {
    fn message(self) -> Value {
        let reason = match self {
            Self::Blocked => "blocked",
            Self::Unavailable => "unavailable",
        };
        json!({"type":"gamepad.state","available":false,"focused":false,"reason":reason,"pads":[]})
    }
}

/// A complete set of native slots, including gaps.
pub type GamepadSample = Result<Vec<Option<GamepadPadSample>>, GamepadUnavailableReason>;

/// Host callbacks. Supply a trusted focus resolver and deny the native
/// controller API to the embedded document.
pub struct GamepadServiceOptions {
    /// Called once per refresh, even when several windows subscribe.
    pub read_gamepads: Box<dyn Fn() -> GamepadSample + Send + Sync>,
    /// Internal window ID of the current input owner.
    pub get_focused_window: Box<dyn Fn() -> Option<String> + Send + Sync>,
    /// True only when the embedding surface is visible and focused.
    pub is_host_active: Box<dyn Fn() -> bool + Send + Sync>,
    /// Monotonic milliseconds, used for subscription throttling.
    pub now: Box<dyn Fn() -> u64 + Send + Sync>,
}

impl Default for GamepadServiceOptions {
    fn default() -> Self {
        let start = OnceLock::new();
        Self {
            read_gamepads: Box::new(|| Err(GamepadUnavailableReason::Unavailable)),
            get_focused_window: Box::new(|| None),
            is_host_active: Box::new(|| false),
            now: Box::new(move || start.get_or_init(Instant::now).elapsed().as_millis() as u64),
        }
    }
}

fn number(n: f64) -> Value {
    // Match JSON.stringify for whole values such as 0 and -1.
    if !n.is_finite() {
        json!(0)
    } else if (n as i64) as f64 == n {
        json!(n as i64)
    } else {
        json!(n)
    }
}

fn analog(n: f64, min: f64) -> Value {
    number(if n.is_finite() {
        n.clamp(min, 1.0)
    } else {
        0.0
    })
}

impl GamepadPadSample {
    fn snapshot(&self, focused: bool) -> Value {
        if !self.connected {
            return Value::Null;
        }
        let axes: Vec<_> = self
            .axes
            .iter()
            .map(|&axis| analog(if focused { axis } else { 0.0 }, -1.0))
            .collect();
        let buttons: Vec<_> = self
            .buttons
            .iter()
            .map(|b| {
                json!({
                    "value": analog(if focused { b.value } else { 0.0 }, 0.0),
                    "pressed": focused && b.pressed,
                    "touched": focused && b.touched.unwrap_or(b.pressed),
                })
            })
            .collect();
        json!({"index":self.index,"id":self.id,"mapping":self.mapping,"connected":true,
            "timestamp": number(if focused { self.timestamp } else { 0.0 }), "axes":axes, "buttons":buttons})
    }
}

struct Sample {
    slots: GamepadSample,
    owner: Option<String>,
}

impl Sample {
    fn read(options: &GamepadServiceOptions) -> Self {
        let slots = (options.read_gamepads)();
        let owner = if slots.is_ok() && (options.is_host_active)() {
            (options.get_focused_window)()
        } else {
            None
        };
        Self { slots, owner }
    }

    fn snapshot(&self, window: &str) -> Value {
        let pads = match &self.slots {
            Ok(pads) => pads,
            Err(reason) => return reason.message(),
        };
        let focused = self.owner.as_deref() == Some(window);
        let pads: Vec<_> = pads
            .iter()
            .map(|pad| pad.as_ref().map(|pad| pad.snapshot(focused)))
            .collect();
        json!({"type":"gamepad.state","available":true,"focused":focused,"pads":pads})
    }
}

struct Recipient {
    endpoint: ServiceEndpoint,
    signal: ApprovalSignal,
    previous: Value,
    pending: Option<Value>,
}

#[derive(Default)]
struct Readers {
    recipients: BTreeMap<String, Recipient>,
    revision: u64,
    available: bool,
}

/// A host-side handle that survives moving the handler into a runtime.
/// A detached handle cannot start reading input again on its own.
#[derive(Clone)]
pub struct GamepadRefresh {
    options: Arc<GamepadServiceOptions>,
    readers: Arc<Mutex<Readers>>,
}

impl GamepadRefresh {
    fn readers(&self) -> MutexGuard<'_, Readers> {
        self.readers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether the host should sample controllers on the next display frame.
    /// Always refresh on focus, visibility or connection changes.
    pub fn should_poll(&self) -> bool {
        let readers = self.readers();
        readers.available && !readers.recipients.is_empty()
    }

    /// Read once and stage each changed view for the next runtime drain.
    /// A more recent snapshot supersedes an undelivered one.
    pub fn refresh(&self) {
        let revision = {
            let mut readers = self.readers();
            readers
                .recipients
                .retain(|_, reader| !reader.signal.aborted() && reader.endpoint.is_current());
            if readers.recipients.is_empty() {
                return;
            }
            readers.revision = readers.revision.wrapping_add(1);
            readers.revision
        };
        // Do not call native host APIs while holding the subscription lock.
        let sample = Sample::read(&self.options);
        let mut readers = self.readers();
        if readers.revision != revision {
            return;
        }
        readers.available = sample.slots.is_ok();
        for (window, reader) in &mut readers.recipients {
            let view = sample.snapshot(window);
            reader.pending = (view != reader.previous).then_some(view);
        }
    }
}

/// One gamepad service per runtime, with a single native reader.
pub struct GamepadService {
    control: GamepadRefresh,
    runtime: Option<ServiceRuntimeContext>,
    changes: BTreeMap<String, (u64, u8)>,
    detached: bool,
}

/// Create a controller broker. Native reads require a scoped grant for
/// `gamepad:input`. The host drives refresh from its own event loop.
///
/// ```
/// use kehto_services::{GamepadServiceOptions, create_gamepad_service};
/// let service = create_gamepad_service(GamepadServiceOptions::default());
/// let refresh = service.refresh_handle();
/// assert!(!refresh.should_poll());
/// ```
pub fn create_gamepad_service(options: GamepadServiceOptions) -> GamepadService {
    GamepadService {
        control: GamepadRefresh {
            options: Arc::new(options),
            readers: Arc::default(),
        },
        runtime: None,
        changes: BTreeMap::new(),
        detached: false,
    }
}

impl GamepadService {
    /// Obtain a handle before registering this service.
    pub fn refresh_handle(&self) -> GamepadRefresh {
        self.control.clone()
    }

    /// Refresh immediately on a host focus or controller change.
    pub fn refresh(&self) {
        self.control.refresh();
    }

    fn allow_subscribe(&mut self, window: &str) -> bool {
        let now = (self.control.options.now)();
        let bucket = self.changes.entry(window.into()).or_insert((now, 0));
        if now < bucket.0 || now - bucket.0 >= 1_000 {
            *bucket = (now, 0);
        }
        bucket.1 = bucket.1.saturating_add(1);
        bucket.1 <= 32
    }

    fn unsubscribe(&mut self, window: &str) {
        let mut readers = self.control.readers();
        readers.revision = readers.revision.wrapping_add(1);
        readers.recipients.remove(window);
    }

    fn subscribe(&mut self, window: &str) -> Result<Value, ApprovalFailure> {
        let runtime = self
            .runtime
            .as_ref()
            .filter(|runtime| runtime.max_permission_requirements().is_some())
            .ok_or(ApprovalFailure::Unavailable)?;
        let endpoint = runtime.endpoint(window).ok_or(ApprovalFailure::Cancelled)?;
        let requirement = resource("gamepad", "gamepad.subscribe", "gamepad:input");
        let signal = runtime.authorize_with_signal(window, "gamepad.subscribe", &[requirement])?;
        let sample = Sample::read(&self.control.options);
        let previous = sample.snapshot(window);
        let mut readers = self.control.readers();
        readers.revision = readers.revision.wrapping_add(1);
        readers.available = sample.slots.is_ok();
        readers.recipients.insert(
            window.into(),
            Recipient {
                endpoint,
                signal,
                previous: previous.clone(),
                pending: None,
            },
        );
        Ok(previous)
    }
}

impl ServiceHandler for GamepadService {
    fn descriptor(&self) -> ServiceDescriptor {
        super::descriptor("gamepad", "NAP-GAMEPAD focus-scoped controller snapshots")
    }

    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        self.runtime = Some(context);
        self.detached = false;
    }

    fn drain_messages(&mut self, send: &mut dyn FnMut(&str, Value)) {
        // Keep only the latest snapshot until the host drains its queue. A
        // focus change or unsubscribe can invalidate an earlier native sample.
        let mut updates = Vec::new();
        {
            let mut readers = self.control.readers();
            for (window, reader) in &mut readers.recipients {
                if let Some(view) = reader.pending.take()
                    && !reader.signal.aborted()
                    && reader.endpoint.is_current()
                {
                    reader.previous = view.clone();
                    updates.push((window.clone(), view));
                }
            }
        }
        for (window, view) in updates {
            send(&window, view);
        }
    }

    fn on_unregistered(&mut self) {
        self.runtime = None;
        self.detached = true;
        self.changes.clear();
        let mut readers = self.control.readers();
        readers.revision = readers.revision.wrapping_add(1);
        readers.recipients.clear();
    }

    fn on_window_destroyed(&mut self, window: &str) {
        self.unsubscribe(window);
        self.changes.remove(window);
    }

    fn on_capability_revoked(&mut self, window: &str, capability: Option<&str>) {
        if capability.is_none() {
            self.on_window_destroyed(window);
        }
    }

    fn handle_message(&mut self, window: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        if self.detached || message.get("id").is_some() {
            return;
        }
        match message.get("type").and_then(Value::as_str) {
            Some("gamepad.unsubscribe") => self.unsubscribe(window),
            Some("gamepad.subscribe") if self.allow_subscribe(window) => {
                let snapshot = self.subscribe(window).unwrap_or_else(|status| {
                    self.unsubscribe(window);
                    if crate::is_approval_denial(status) {
                        GamepadUnavailableReason::Blocked.message()
                    } else {
                        GamepadUnavailableReason::Unavailable.message()
                    }
                });
                send(snapshot);
            }
            _ => {}
        }
    }
}

/// Interface supplied by a browser projection. A native host can use
/// [`GamepadServiceOptions`] directly without a browser dependency.
pub trait BrowserGamepadHost: Send + Sync {
    /// An opaque handle to the currently focused iframe.
    type Frame;

    /// Read the native slot list on the host side of the sandbox.
    fn read_gamepads(&self) -> GamepadSample;

    /// Return the focused iframe, if focus belongs to an applet.
    fn focused_frame(&self) -> Option<Self::Frame>;

    /// True only when the embedding document is visible and has focus.
    fn is_host_active(&self) -> bool;
}

/// Adapt browser-owned input to [`create_gamepad_service`].
///
/// Resolve frames against the host's trusted registry. Call [`GamepadRefresh::refresh`]
/// immediately on focus and visibility changes, as well as native controller
/// connections and disconnections.
pub fn browser_gamepad_options<H: BrowserGamepadHost + 'static>(
    host: Arc<H>,
    resolve_window: impl Fn(H::Frame) -> Option<String> + Send + Sync + 'static,
) -> GamepadServiceOptions {
    let reader = host.clone();
    let focus = host.clone();
    GamepadServiceOptions {
        read_gamepads: Box::new(move || reader.read_gamepads()),
        get_focused_window: Box::new(move || focus.focused_frame().and_then(&resolve_window)),
        is_host_active: Box::new(move || host.is_host_active()),
        ..Default::default()
    }
}
