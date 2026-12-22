use super::{Sensor, number};
use crate::{MockService, handler::Engine, store::strings};
use serde_json::{Value, json};

pub(super) fn cap(state: &Value) -> f64 {
    state["maxFrequency"]
        .as_f64()
        .filter(|v| *v > 0.0)
        .unwrap_or(60.0)
        .min(1000.0)
}

pub(super) fn frequency(state: &Value, window: &str) -> f64 {
    let ceiling = cap(state);
    state["windows"][window]["requestedFrequency"]
        .as_f64()
        .unwrap_or(ceiling)
        .min(ceiling)
}

fn tenths(n: f64) -> f64 {
    (n * 10.0 + 0.5).floor() / 10.0
}

/// Produce the web mock's deterministic tilt, acceleration and orientation.
/// `timestamp` and `interval` use milliseconds. Absolute heading uses 10° bins.
///
/// ```
/// use kehto_mocks::motion_sample_at;
/// let sample = motion_sample_at(0, 0, 16.7, false);
/// assert_eq!(sample["accelerationIncludingGravity"]["z"], 9.8);
/// ```
pub fn motion_sample_at(index: u64, timestamp: u64, interval: f64, absolute: bool) -> Value {
    let phase = index as f64 / 20.0;
    let (tilt, cosine) = phase.sin_cos();
    let x = number(tenths(tilt * 0.3));
    let y = number(tenths(cosine * 0.2));
    let alpha = if absolute {
        ((112.0 + tilt * 5.0) / 10.0).round() * 10.0
    } else {
        tenths(112.4 + tilt * 5.0)
    };
    json!({
        "timestamp":timestamp,"interval":number(interval),
        "acceleration":{"x":x,"y":y,"z":0},
        "accelerationIncludingGravity":{"x":x,"y":y,"z":9.8},
        "rotationRate":{"alpha":number(tenths(cosine*1.5)),"beta":number(tenths(-tilt*0.5)),"gamma":0},
        "orientation":{"alpha":number(alpha),"beta":number(tenths(3.0+tilt*2.0)),"gamma":number(tenths(-1.2+tilt)),"absolute":absolute}
    })
}

pub(super) fn emit(engine: &mut Engine, timestamp: u64) -> bool {
    let state = &mut engine.data;
    let Some(window) = state["focusedWindow"]
        .as_str()
        .filter(|w| Sensor::Motion.active(state, w))
    else {
        return false;
    };
    let interval = tenths(1000.0 / frequency(state, window));
    let index = state["sampleIndex"].as_u64().expect("motion sequence");
    let mut sample = motion_sample_at(
        index,
        timestamp,
        interval,
        state["windows"][window]["absolute"] == true,
    );
    sample["type"] = json!("motion.sample");
    let delivered = engine.mailbox.push(window, sample);
    super::super::increment(&mut state["sampleIndex"]);
    delivered
}

impl MockService {
    /// Move or clear input focus and update each subscriber whose view changes.
    pub fn motion_set_focus(&self, window: Option<&str>) {
        if self.domain() != "motion" {
            return;
        }
        let mut engine = self.mock.lock();
        engine.data["focusedWindow"] = json!(window);
        let windows = strings(&engine.data["windowOrder"])
            .map(str::to_owned)
            .collect::<Vec<_>>();
        for window in windows {
            Sensor::Motion.notify(&mut engine, &window);
        }
        let now = engine.now_ms;
        Sensor::Motion.arm(&mut engine.data, now);
    }

    /// Deliver one sample to the focused, granted subscriber if there is one.
    ///
    /// ```
    /// use kehto_mocks::{MockOptions,create_mock_motion_service};
    /// use serde_json::json;
    /// let motion = create_mock_motion_service(MockOptions::default());
    /// motion.dispatch("editor", &json!({"type":"motion.subscribe"}));
    /// motion.dispatch("editor", &json!({"type":"motion.permission","id":"p"}));
    /// assert!(motion.motion_emit_sample());
    /// motion.motion_set_focus(None);
    /// assert!(!motion.motion_emit_sample());
    /// ```
    pub fn motion_emit_sample(&self) -> bool {
        if self.domain() != "motion" {
            return false;
        }
        let mut engine = self.mock.lock();
        let now = engine.now_ms;
        emit(&mut engine, now)
    }
}
