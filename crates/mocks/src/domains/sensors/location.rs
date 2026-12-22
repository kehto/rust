use super::{Sensor, number};
use crate::{
    FIXTURES, MockRouteContext, MockService,
    handler::Engine,
    store::{items, strings},
};
use serde_json::{Value, json};

const GRID: f64 = 0.02;
const METRES_PER_DEGREE: f64 = 111_320.0;

fn snap(value: f64, grid: f64) -> f64 {
    let centre = ((value / grid).floor() + 0.5) * grid;
    (centre * 1e6 + 0.5).floor() / 1e6
}

/// Return the location mock's coarse view with motion and altitude removed.
/// The park route uses a fixed 0.02° grid. At high latitudes longitude cells
/// widen so a narrower grid cannot expose more detail near the poles.
///
/// ```
/// use kehto_mocks::coarsen_position;
/// use serde_json::json;
/// let fix = json!({"latitude":52.5145, "longitude":13.3501, "timestamp":0});
/// let coarse = coarsen_position(&fix);
/// assert_eq!(coarse["latitude"],52.51);
/// assert!(coarse["speed"].is_null());
/// ```
pub fn coarsen_position(position: &Value) -> Value {
    let lat = position["latitude"].as_f64().unwrap_or_default();
    let lon = position["longitude"].as_f64().unwrap_or_default();
    let latitude = snap(lat, GRID).clamp(-89.99, 89.99);
    let scale = METRES_PER_DEGREE * latitude.to_radians().cos();
    let cells = (360.0 * scale / 1000.0).floor().clamp(1.0, 360.0 / GRID);
    let width = 360.0 / cells;
    let longitude = if width == GRID {
        snap(lon, GRID)
    } else {
        snap(lon + 180.0, width) - 180.0
    };
    let accuracy = (GRID * METRES_PER_DEGREE / 2.0)
        .hypot(width * scale / 2.0)
        .ceil();
    json!({
        "latitude":number(latitude),"longitude":number(longitude.clamp(-180.0+width/2.0,180.0-width/2.0)),
        "accuracy":number(accuracy),"altitude":null,"altitudeAccuracy":null,"heading":null,
        "speed":null,"timestamp":position["timestamp"],"precise":false
    })
}

fn point(pair: &Value) -> (f64, f64) {
    (
        pair[0].as_f64().expect("park latitude"),
        pair[1].as_f64().expect("park longitude"),
    )
}

fn take_fix(state: &mut Value, now: u64) -> Value {
    let route = items(&FIXTURES["MOCK_ROUTE"]);
    let index = state["routeIndex"].as_u64().expect("park route counter") as usize;
    let next = (index + 1) % route.len();
    let (lat, lon) = point(&route[index]);
    let (next_lat, next_lon) = point(&route[next]);
    let delta = (next_lon - lon).to_radians();
    let a = lat.to_radians();
    let b = next_lat.to_radians();
    let y = delta.sin() * b.cos();
    let x = a.cos() * b.sin() - a.sin() * b.cos() * delta.cos();
    let heading = (((y.atan2(x).to_degrees() + 360.0) % 360.0) * 10.0).round() / 10.0;
    state["routeIndex"] = json!(next);
    let fix = json!({
        "latitude":lat,"longitude":lon,"accuracy":12,"altitude":34,"altitudeAccuracy":8,
        "heading":number(heading),"speed":1.4,"timestamp":now,"precise":true
    });
    state["latestFix"] = fix.clone();
    fix
}

fn view(fix: &Value, precise: bool) -> Value {
    if precise {
        fix.clone()
    } else {
        coarsen_position(fix)
    }
}

pub(super) fn current(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let entry = &state["windows"][c.window_id];
    if entry["permission"] != "granted" {
        return c.fail("denied");
    }
    if entry["visible"] != true && entry["background"] != true {
        return c.fail("inactive");
    }
    let precise = entry["precise"] == true;
    let max_age = c.message["maximumAge"].as_f64().unwrap_or(0.0);
    let latency = state["fixLatencyMs"].as_f64().unwrap_or(0.0);
    let fix = if state["latestFix"]["timestamp"]
        .as_u64()
        .is_some_and(|t| c.now_ms.saturating_sub(t) as f64 <= max_age)
    {
        state["latestFix"].clone()
    } else if c.message["timeout"].as_f64().is_some_and(|t| t < latency) {
        return c.fail("timeout");
    } else {
        take_fix(state, c.now_ms)
    };
    c.reply(json!({"position":view(&fix,precise)}));
}

pub(super) fn advance(e: &mut Engine, timestamp: u64) -> Value {
    let fix = take_fix(&mut e.data, timestamp);
    for window in strings(&e.data["windowOrder"]) {
        if Sensor::Location.active(&e.data, window) {
            let mut message = view(&fix, e.data["windows"][window]["precise"] == true);
            message["type"] = json!("location.position");
            e.mailbox.push(window, message);
        }
    }
    fix
}

impl MockService {
    /// Advance the route one waypoint. Returns the host's precise position.
    /// Each active subscriber receives the view allowed by its current grant.
    pub fn location_advance(&self) -> Option<Value> {
        if self.domain() != "location" {
            return None;
        }
        let mut engine = self.mock.lock();
        let now = engine.now_ms;
        Some(advance(&mut engine, now))
    }

    /// Hide or reveal a simulated host surface. Only a separate background
    /// location grant permits positions while hidden.
    pub fn location_set_visible(&self, window: &str, visible: bool) {
        if self.domain() != "location" {
            return;
        }
        let mut engine = self.mock.lock();
        Sensor::Location.register(&mut engine.data, window);
        engine.data["windows"][window]["visible"] = json!(visible);
        Sensor::Location.notify(&mut engine, window);
        let now = engine.now_ms;
        Sensor::Location.arm(&mut engine.data, now);
    }
}
