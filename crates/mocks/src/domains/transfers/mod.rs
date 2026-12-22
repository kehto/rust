//! Manual progress and virtual-time scheduling for the transfer mocks.
use crate::{MockOptions, MockRouteContext, MockService, handler::Engine};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

mod pow;
mod value;
pub use pow::leading_zero_bits;

/// Decode the standard padded base64 format used by file transfers.
pub fn decode_base64(base64: &str) -> Option<Vec<u8>> {
    STANDARD.decode(base64).ok()
}

fn config<'a>(options: &'a MockOptions, domain: &str) -> &'a Value {
    options.overrides.get(domain).unwrap_or(&Value::Null)
}

fn uint(value: &Value) -> u64 {
    value.as_u64().unwrap_or_default()
}

fn next(value: &mut Value) -> u64 {
    let n = uint(value);
    super::increment(value);
    n
}

// JavaScript JSON encodes an integer-valued rate without a decimal point.
fn number(n: f64) -> Value {
    if n.fract() == 0.0 && n >= 0.0 {
        json!(n as u64)
    } else {
        json!(n)
    }
}

fn fields(value: &Value, keys: &[&str]) -> Value {
    let mut snapshot = json!({});
    for key in keys {
        if let Some(v) = value.get(key) {
            snapshot[key] = v.clone();
        }
    }
    snapshot
}

// Generated identifiers have a numeric suffix. Preserve admission order
// when iterating over serde_json maps, including IDs above nine.
fn ordered_keys(value: &Value) -> Vec<String> {
    let mut keys = value
        .as_object()
        .expect("indexed jobs")
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    keys.sort_by_key(|key| key.rsplit('-').next().and_then(|n| n.parse::<u64>().ok()));
    keys
}

pub(crate) fn initial(domain: &str, state: &mut Value, options: &MockOptions) {
    let config = config(options, domain);
    if domain == "value" {
        state["balanceMsat"] = json!(
            config["balanceSats"]
                .as_u64()
                .unwrap_or(100_000)
                .saturating_mul(1000)
                .min(i64::MAX as u64)
        );
    }
}

pub(crate) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let domain = c.route.split('.').next().expect("mock domain");
    match domain {
        "value" => return value::handle(c, state),
        "pow" => pow::handle(c, state),
        _ => return,
    }
    arm(domain, state, c.options, c.now_ms);
}

pub(crate) fn revoke(domain: &str, engine: &mut Engine, window: &str) {
    if domain == "pow" {
        pow::destroy(engine, window);
    }
}

pub(crate) fn destroy(domain: &str, engine: &mut Engine, window: &str) {
    match domain {
        "value" => value::destroy(&mut engine.data, window),
        "pow" => pow::destroy(engine, window),
        _ => {}
    }
}

fn arm(domain: &str, state: &mut Value, options: &MockOptions, now: u64) {
    let options = config(options, domain);
    if options["autoplay"] != true || !state["tick"].is_null() {
        return;
    }
    let active = match domain {
        "pow" => pow::active(state),
        _ => false,
    };
    if active {
        let step = options["stepMs"].as_u64().unwrap_or(1000);
        let tick = options["tickMs"].as_u64().unwrap_or(step).max(1);
        state["tick"] = json!(now.checked_add(tick));
    }
}

fn advance(domain: &str, engine: &mut Engine, steps: u32) -> Vec<String> {
    let finished = match domain {
        "pow" => pow::advance(engine, steps),
        _ => return vec![],
    };
    arm(domain, &mut engine.data, &engine.options, engine.now_ms);
    finished
}

pub(crate) fn advance_clock(domain: &str, engine: &mut Engine, _before_ms: u64) {
    if domain == "value" {
        return value::advance_clock(engine);
    }
    let end = engine.now_ms;
    while let Some(tick) = engine.data["tick"].as_u64().filter(|time| *time <= end) {
        engine.now_ms = tick;
        engine
            .data
            .as_object_mut()
            .expect("mock state")
            .remove("tick");
        advance(domain, engine, 1);
    }
    engine.now_ms = end;
}

impl MockService {
    /// Run deterministic simulation steps on POW, torrent, NZB, or Soulseek.
    /// The POW service returns the IDs that finished during these steps.
    /// The other services report progress on their own wire routes.
    pub fn advance(&self, steps: u32) -> Vec<String> {
        advance(self.domain(), &mut self.mock.lock(), steps)
    }
}
