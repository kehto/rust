//! Simulated host grants, sensors and microphone. No operating system devices
//! are opened. The host clock advances explicitly through MockControls.
//!
//! Contracts checked in napplet/naps were MOTION PR 124 at 3069a945,
//! LOCATION PR 125 at 24d2039c and CAPTURE PR 94 at 438b3761.
//! Regenerate the independent transcripts with
//! `node crates/mocks/scripts/sensors-web.mjs /path/to/kehto-web > crates/mocks/tests/web/sensors.json`.

use crate::{MockRouteContext, MockService, handler::Engine, store::text};
use serde_json::{Value, json};

mod capture;
mod location;
mod mime;
mod motion;

pub use location::coarsen_position;
pub use mime::select_capture_mime_type;
pub use motion::motion_sample_at;

pub(crate) fn configure(domain: &str, state: &mut Value, options: &Value) {
    if domain == "capture" {
        capture::configure(state, options);
        return;
    }
    if matches!(text(&options["unavailable"]), "blocked" | "unavailable") {
        state["available"] = json!(false);
        state["reason"] = options["unavailable"].clone();
    }
    for key in [
        "autoplay",
        "grant",
        "maxFrequency",
        "fixLatencyMs",
        "tickMs",
    ] {
        if let Some(value) = options.get(key) {
            state[key] = value.clone();
        }
    }
}

// Standalone calls return immediate events in dispatch order. An attached
// runtime authorizes unsolicited messages independently from request replies.
// Web pushToWindow also bypasses simulated request latency.
fn push_event(c: &mut MockRouteContext<'_>, message: Value) -> bool {
    if c.latency_ms() != 0 || c.runtime().is_some() {
        c.mailbox.push(c.window_id, message)
    } else {
        c.push(message);
        true
    }
}

fn number(n: f64) -> Value {
    if n.fract() == 0.0 {
        json!(n as i64)
    } else {
        json!(n)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Sensor {
    Motion,
    Location,
}

impl Sensor {
    fn for_domain(domain: &str) -> Self {
        if domain == "motion" {
            Self::Motion
        } else {
            Self::Location
        }
    }

    fn flags(self) -> &'static [&'static str] {
        match self {
            Self::Motion => &["absolute"],
            Self::Location => &["precise", "background"],
        }
    }

    fn register(self, state: &mut Value, window: &str) {
        if state["windows"].get(window).is_some() {
            return;
        }
        let entry = match self {
            Self::Motion => json!({
                "subscribed":false,"permission":"prompt","absolute":false,
                "requestedFrequency":number(motion::cap(state))
            }),
            Self::Location => json!({
                "subscribed":false,"permission":"prompt","precise":false,
                "background":false,"visible":true
            }),
        };
        state["windows"][window] = entry;
        // A web Map iterates in registration order, including after a reconnect.
        if !state["windowOrder"].is_array() {
            state["windowOrder"] = json!([]);
        }
        state["windowOrder"]
            .as_array_mut()
            .expect("window order")
            .push(json!(window));
    }

    fn active(self, state: &Value, window: &str) -> bool {
        let entry = &state["windows"][window];
        state["available"] == true
            && entry["subscribed"] == true
            && entry["permission"] == "granted"
            && match self {
                Self::Motion => state["focusedWindow"] == window,
                Self::Location => entry["visible"] == true || entry["background"] == true,
            }
    }

    fn permission_fields(self, entry: &Value) -> Value {
        let mut fields = json!({"permission":entry["permission"]});
        for &flag in self.flags() {
            fields[flag] = entry[flag].clone();
        }
        fields
    }

    fn permission(self, c: &mut MockRouteContext<'_>, state: &mut Value) {
        let entry = &mut state["windows"][c.window_id];
        let invalid = self
            .flags()
            .iter()
            .any(|&key| c.message.get(key).is_some_and(|v| !v.is_boolean()));
        let mut fields = self.permission_fields(entry);
        if invalid {
            fields["error"] = json!("invalid request");
        } else if state["available"] != true {
            fields["error"] = state["reason"].clone();
        } else if fields["permission"] == "prompt" {
            let grant = state["grant"].as_str().unwrap_or("granted");
            fields["permission"] = if grant == "denied" {
                json!("denied")
            } else {
                json!("granted")
            };
            for &flag in self.flags() {
                fields[flag] = json!(grant == "granted" && c.message[flag] == true);
            }
            for (key, value) in fields.as_object().expect("permission fields") {
                state["windows"][c.window_id][key] = value.clone();
            }
        }
        c.reply(fields);
    }

    fn snapshot(self, state: &Value, window: &str, force: bool) -> Option<Value> {
        let entry = &state["windows"][window];
        if entry["subscribed"] != true {
            return None;
        }
        let mut view = self.permission_fields(entry);
        view["available"] = state["available"].clone();
        if let Some(reason) = state.get("reason") {
            view["reason"] = reason.clone();
        }
        let active = self.active(state, window);
        match self {
            Self::Motion => {
                view["type"] = json!("motion.state");
                view["focused"] = json!(active);
                view["frequency"] = if active {
                    number(motion::frequency(state, window))
                } else {
                    json!(0)
                };
            }
            Self::Location => {
                view["type"] = json!("location.state");
                view["active"] = json!(active);
            }
        }
        (force || entry["previous"] != view).then_some(view)
    }

    fn notify(self, e: &mut Engine, window: &str) {
        if let Some(view) = self.snapshot(&e.data, window, false)
            && e.mailbox.push(window, view.clone())
        {
            e.data["windows"][window]["previous"] = view;
        }
    }

    fn subscribe(self, c: &MockRouteContext<'_>, state: &mut Value) -> bool {
        let invalid_hint = match self {
            Self::Motion => c.message.get("frequency").is_some_and(|v| !v.is_number()),
            Self::Location => c
                .message
                .get("highAccuracy")
                .is_some_and(|v| !v.is_boolean()),
        };
        if c.message.get("id").is_some() || invalid_hint {
            return false;
        }
        self.register(state, c.window_id);
        state["windows"][c.window_id]["subscribed"] = json!(true);
        if self == Self::Motion {
            if let Some(hz) = c.message["frequency"].as_f64().filter(|n| *n > 0.0) {
                state["windows"][c.window_id]["requestedFrequency"] = number(hz);
            }
            if state["focusedWindow"].is_null() {
                state["focusedWindow"] = json!(c.window_id);
            }
        }
        true
    }

    fn arm(self, state: &mut Value, now: u64) {
        if state["autoplay"] != true {
            return;
        }
        let target = crate::store::strings(&state["windowOrder"]).find(|w| self.active(state, w));
        let Some(window) = target else {
            state["timer"] = Value::Null;
            return;
        };
        let (rate, span) = match self {
            Self::Motion => (motion::frequency(state, window), 1000),
            Self::Location => (1.0, state["tickMs"].as_u64().unwrap_or(1000).max(1)),
        };
        if state["timer"]["rate"].as_f64() != Some(rate) {
            state["timer"] = json!({"rate":rate,"span":span, "start":now, "ticks":0});
        }
    }
}

pub(crate) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let (domain, operation) = c.route.split_once('.').expect("registered sensor route");
    if domain == "capture" {
        capture::handle(c, state);
        return;
    }
    let sensor = Sensor::for_domain(domain);
    match operation {
        "subscribe" => {
            if !sensor.subscribe(c, state) {
                return;
            }
        }
        "unsubscribe" => {
            if c.message.get("id").is_some() {
                return;
            }
            if let Some(entry) = state["windows"].get_mut(c.window_id) {
                entry["subscribed"] = json!(false);
                entry
                    .as_object_mut()
                    .expect("sensor grant")
                    .remove("previous");
            }
            if state["focusedWindow"] == c.window_id {
                state["focusedWindow"] = Value::Null;
            }
        }
        "permission" => {
            sensor.register(state, c.window_id);
            sensor.permission(c, state);
        }
        _ => {
            sensor.register(state, c.window_id);
            return location::current(c, state);
        }
    }
    if let Some(view) = sensor.snapshot(state, c.window_id, operation == "subscribe")
        && push_event(c, view.clone())
    {
        state["windows"][c.window_id]["previous"] = view;
    }
    sensor.arm(state, c.now_ms);
}

pub(crate) fn destroy(domain: &str, state: &mut Value, window: &str) {
    if domain == "capture" {
        capture::destroy(state, window);
        return;
    }
    state["windows"]
        .as_object_mut()
        .expect("sensor windows")
        .remove(window);
    if let Some(order) = state["windowOrder"].as_array_mut() {
        order.retain(|w| w != window);
    }
    if state["focusedWindow"] == window {
        state["focusedWindow"] = Value::Null;
    }
    let sensor = Sensor::for_domain(domain);
    if state["timer"].is_object()
        && !crate::store::strings(&state["windowOrder"]).any(|w| sensor.active(state, w))
    {
        state["timer"] = Value::Null;
    }
}

pub(crate) fn revoke(domain: &str, e: &mut Engine, window: &str) {
    if domain == "capture" {
        capture::revoke(e, window);
        return;
    }
    let sensor = Sensor::for_domain(domain);
    if let Some(entry) = e.data["windows"].get_mut(window) {
        entry["permission"] = json!("prompt");
        for &flag in sensor.flags() {
            entry[flag] = json!(false);
        }
        sensor.notify(e, window);
        sensor.arm(&mut e.data, e.now_ms);
    }
}

pub(crate) fn advance(domain: &str, e: &mut Engine) {
    if domain == "capture" {
        capture::advance(e);
        return;
    }
    let Some(rate) = e.data["timer"]["rate"].as_f64() else {
        return;
    };
    let span = e.data["timer"]["span"].as_f64().expect("timer span");
    let start = e.data["timer"]["start"].as_u64().expect("timer start");
    let ticks = e.data["timer"]["ticks"].as_u64().expect("timer count");
    // Round absolute deadlines rather than every interval to avoid rate drift.
    let elapsed = e.now_ms - start;
    let due = (elapsed as f64 * rate / span).floor() as u64;
    for ordinal in ticks..due {
        let timestamp = start.saturating_add(((ordinal + 1) as f64 * span / rate).ceil() as u64);
        if domain == "motion" {
            motion::emit(e, timestamp);
        } else {
            location::advance(e, timestamp);
        }
    }
    e.data["timer"]["ticks"] = json!(due);
}

impl MockService {
    /// Simulate revocation of a motion grant and stop samples for this window.
    pub fn motion_revoke(&self, window: &str) {
        if self.domain() == "motion" {
            revoke("motion", &mut self.mock.lock(), window);
        }
    }

    /// Simulate revocation of all location tiers for one window.
    pub fn location_revoke(&self, window: &str) {
        if self.domain() == "location" {
            revoke("location", &mut self.mock.lock(), window);
        }
    }
}

// Simulated reply latency cannot extend access to a position or a retained artifact.
pub(crate) fn on_due(state: &Value, message: &mut Value, window: &str, now_ms: u64) -> bool {
    if message["type"] == "location.current.result" && message.get("position").is_some() {
        let entry = &state["windows"][window];
        let error = if entry["permission"] != "granted" {
            Some("denied")
        } else if entry["visible"] != true && entry["background"] != true {
            Some("inactive")
        } else {
            None
        };
        if let Some(reason) = error {
            message
                .as_object_mut()
                .expect("position reply")
                .remove("position");
            message["error"] = json!(reason);
        } else if entry["precise"] != true && message["position"]["precise"] == true {
            message["position"] = coarsen_position(&message["position"]);
        }
    }
    for field in ["session", "status", "artifact"] {
        if let Some(id) = message[field]["captureId"].as_str() {
            let capture = &state["captures"][id];
            if capture["windowId"] != window
                || capture["status"]["expiresAt"]
                    .as_u64()
                    .is_some_and(|time| time <= now_ms)
            {
                message
                    .as_object_mut()
                    .expect("capture reply")
                    .remove(field);
                message["error"] = json!({"code":"capture-not-found"});
            }
        }
    }
    true
}
