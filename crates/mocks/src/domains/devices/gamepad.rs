use super::{
    Engine, Mailbox, MockRouteContext, MockService, Value, increment, items, json, options, text,
};
use crate::{FIXTURES, MockOptions};

/// A neutral controller with the 17 buttons and 4 axes of the standard mapping.
///
/// ```
/// use kehto_mocks::standard_gamepad;
/// let pad = standard_gamepad(2, "Third pad");
/// assert_eq!(pad["buttons"][0]["pressed"], false);
/// ```
pub fn standard_gamepad(index: usize, id: &str) -> Value {
    let mut pad = FIXTURES["MOCK_GAMEPADS"][0].clone();
    pad["index"] = json!(index);
    pad["id"] = json!(id);
    pad
}

fn released() -> Value {
    json!({"value":0,"pressed":false,"touched":false})
}

fn sample(pad: &Value, live: bool) -> Value {
    if !pad["axes"].is_array() || !pad["buttons"].is_array() {
        return Value::Null;
    }
    let mut value = json!({"index":pad["index"],"id":pad["id"],"mapping":pad["mapping"],"connected":true,
        "timestamp":0,"axes":vec![0;items(&pad["axes"]).len()],"buttons":vec![released();items(&pad["buttons"]).len()]});
    if live {
        for key in ["timestamp", "axes", "buttons"] {
            value[key] = pad[key].clone();
        }
    }
    value
}

pub(super) fn configure(state: &mut Value, settings: &Value) {
    if let Some(pads) = settings["pads"].as_array() {
        state["pads"] = pads.iter().map(|pad| sample(pad, true)).collect();
    }
    if matches!(text(&settings["unavailable"]), "blocked" | "unavailable") {
        state["available"] = json!(false);
        state["reason"] = settings["unavailable"].clone();
    }
}

fn deliver(state: &mut Value, mailbox: &Mailbox, window: &str) {
    let available = state["available"] == true;
    let focused = available && state["focusedWindow"] == window;
    let mut message =
        json!({"type":"gamepad.state","available":available,"focused":focused,"pads":[]});
    if available {
        message["pads"] = items(&state["pads"])
            .iter()
            .map(|pad| sample(pad, focused))
            .collect();
    } else {
        message["reason"] = state["reason"].clone();
    }
    let signature = message.to_string();
    if state["subscribers"][window] != signature && mailbox.push(window, message) {
        state["subscribers"][window] = json!(signature);
    }
}

fn broadcast(e: &mut Engine) {
    for window in super::ordered_ids(&e.data) {
        deliver(&mut e.data, &e.mailbox, &window);
    }
}

pub(super) fn unsubscribe(state: &mut Value, window: &str) {
    let subscribers = state["subscribers"]
        .as_object_mut()
        .expect("gamepad subscriptions");
    subscribers.remove(window);
    if subscribers.is_empty() {
        state
            .as_object_mut()
            .expect("gamepad state")
            .remove("_tickAt");
    }
    super::forget_removed(state, "subscribers");
    if state["focusedWindow"] == window {
        state["focusedWindow"] = Value::Null;
    }
}

fn interval(config: &MockOptions) -> u64 {
    options(config, "gamepad")["tickMs"]
        .as_u64()
        .unwrap_or(16)
        .max(1)
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    if c.message.get("id").is_some() {
        return;
    }
    if c.route == "gamepad.unsubscribe" {
        return unsubscribe(state, c.window_id);
    }
    if state["subscribers"].get(c.window_id).is_none() {
        super::remember_id(state, c.window_id);
    }
    state["subscribers"][c.window_id] = Value::Null;
    if state["focusedWindow"].is_null() {
        state["focusedWindow"] = json!(c.window_id);
    }
    deliver(state, c.mailbox, c.window_id);
    if options(c.options, "gamepad")["autoplay"] == true && state["_tickAt"].is_null() {
        state["_tickAt"] = json!(c.now_ms.checked_add(interval(c.options)));
    }
}

fn clamped(value: f64, min: f64) -> Value {
    if !value.is_finite() || value == 0.0 {
        return json!(0);
    }
    let n = value.clamp(min, 1.0);
    if n.fract() == 0.0 {
        json!(n as i8)
    } else {
        json!(n)
    }
}

pub(crate) fn advance(e: &mut Engine) {
    let tick_ms = interval(&e.options);
    while let Some(due) = e.data["_tickAt"].as_u64().filter(|n| *n <= e.now_ms) {
        e.data["_tickAt"] = json!(due.checked_add(tick_ms));
        let phase = increment(&mut e.data["ticks"]) as f64 / 30.0;
        if let Some(pad) = e.data["pads"]
            .as_array_mut()
            .expect("gamepad slots")
            .iter_mut()
            .find(|p| !p.is_null())
        {
            let axes = pad["axes"].as_array_mut().expect("gamepad axes");
            if axes.len() < 2 {
                axes.resize(2, json!(0));
            }
            for (axis, value) in [phase.sin(), phase.cos()].into_iter().enumerate() {
                axes[axis] = clamped((value * 5.0 + 0.5).floor() / 100.0, -1.0);
            }
            pad["timestamp"] = json!(due);
            broadcast(e);
        }
    }
}

impl MockService {
    fn with_gamepad(&self, change: impl FnOnce(&mut Value, u64)) {
        if self.domain() != "gamepad" {
            return;
        }
        let mut e = self.mock.lock();
        let now = e.now_ms;
        change(&mut e.data, now);
        broadcast(&mut e);
    }

    fn input(&self, window: &str, slot: usize, change: impl FnOnce(&mut Value)) {
        self.with_gamepad(|state, now| {
            state["focusedWindow"] = json!(window);
            if let Some(pad) = state["pads"].get_mut(slot).filter(|p| p.is_object()) {
                pad["timestamp"] = json!(now);
                change(pad);
            }
        });
    }

    /// Focus a window and press one button. A missing value means full pressure.
    pub fn gamepad_press(&self, window: &str, slot: usize, button: usize, value: Option<f64>) {
        self.input(window, slot, |pad| {
            if let Some(target) = pad["buttons"].get_mut(button) {
                let value = value.unwrap_or(1.0);
                *target = json!({"value":clamped(value,0.0),"pressed":value>0.0,"touched":true});
            }
        });
    }

    /// Focus a window and release a button, clearing its touched flag.
    pub fn gamepad_release(&self, window: &str, slot: usize, button: usize) {
        self.input(window, slot, |pad| {
            if let Some(target) = pad["buttons"].get_mut(button) {
                *target = released();
            }
        });
    }

    /// Set all axes of one controller, clamping each sample to -1 through 1.
    pub fn gamepad_set_axes(&self, window: &str, slot: usize, axes: &[f64]) {
        self.input(window, slot, |pad| {
            pad["axes"] = axes.iter().map(|value| clamped(*value, -1.0)).collect();
        });
    }

    /// Deliver live input only to the focused window. Other subscribers see neutral slots.
    pub fn gamepad_set_focus(&self, window: Option<&str>) {
        self.with_gamepad(|state, _| state["focusedWindow"] = json!(window));
    }

    /// Insert a pad at its declared slot and preserve any empty intervening slots.
    pub fn gamepad_connect(&self, pad: Value) {
        self.with_gamepad(|state, now| {
            let Some(index) = pad["index"].as_u64().and_then(|n| usize::try_from(n).ok()) else {
                return;
            };
            let mut slot = sample(&pad, true);
            if slot.is_null() {
                return;
            }
            slot["timestamp"] = json!(now);
            let pads = state["pads"].as_array_mut().expect("gamepad slots");
            if index >= pads.len() {
                let Some(len) = index.checked_add(1) else {
                    return;
                };
                if pads.try_reserve(len - pads.len()).is_err() {
                    return;
                }
                pads.resize(len, Value::Null);
            }
            pads[index] = slot;
        });
    }

    /// Empty a slot without renumbering surviving controllers.
    pub fn gamepad_disconnect(&self, slot: usize) {
        self.with_gamepad(|state, _| {
            if let Some(pad) = state["pads"].get_mut(slot) {
                *pad = Value::Null;
            }
        });
    }
}
