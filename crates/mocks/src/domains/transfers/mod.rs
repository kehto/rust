//! Manual progress and virtual-time scheduling for the transfer mocks.
use crate::{
    MockOptions, MockRouteContext, MockService, create_seeded_rng, handler::Engine, hash_label,
    store::text,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

mod nzb;
mod pow;
mod soulseek;
mod torrent;
mod value;
pub use nzb::{mock_nzb_document, mock_nzb_url};
pub use pow::leading_zero_bits;
pub use torrent::*;

/// Decode the standard padded base64 format used by file transfers.
pub fn decode_base64(base64: &str) -> Option<Vec<u8>> {
    STANDARD.decode(base64).ok()
}

/// Return a range of synthetic catalog image bytes, encoded as standard base64.
/// The same offset always yields the same byte, even across transfer domains.
pub fn mock_image_bytes_base64(image: &Value, offset: u64, length: usize) -> String {
    let mut output = Vec::with_capacity(length);
    let mut block = offset / 64;
    let mut skip = offset % 64;
    while output.len() < length {
        let label = format!("bytes:{}:{block}", text(&image["id"]));
        let mut rng = create_seeded_rng(hash_label(&label));
        for i in 0..64 {
            let byte = rng.int(256) as u8;
            if i >= skip {
                output.push(byte);
            }
            if output.len() == length {
                break;
            }
        }
        block += 1;
        skip = 0;
    }
    STANDARD.encode(output)
}

// Each standalone mock treats a window ID as a simulated user/app pair.
// In a runtime, bind recoverable state to the host's verified artifact.
// An unrelated document can subsequently reuse the same window ID.
fn owner(c: &MockRouteContext<'_>) -> Value {
    if let Some(runtime) = c.runtime() {
        json!({"manifest":runtime.resolve_manifest_key(c.window_id),
               "dTag":runtime.resolve_d_tag(c.window_id),
               "artifact":runtime.resolve_artifact_hash(c.window_id)})
    } else {
        json!(c.window_id)
    }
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
    if domain == "soulseek" {
        for key in ["readsAuthorized", "accountState"] {
            if let Some(value) = config.get(key) {
                state[key] = value.clone();
            }
        }
    }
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

// Keep the internal scheduling and ownership data out of public snapshots.
// The web interface indexes pending reads by request ID. Two independent
// callers can use the same ID, so retain composite keys for that case.
pub(crate) fn transfer_snapshot(domain: &str, fields: &mut serde_json::Map<String, Value>) {
    for key in ["requests", "tick", "retired", "jobOrder", "nextRead"] {
        fields.remove(key);
    }
    if matches!(domain, "torrent" | "nzb") {
        for job in fields["jobs"]
            .as_object_mut()
            .expect("transfer jobs")
            .values_mut()
        {
            job.as_object_mut().expect("job record").remove("owner");
        }
    }
    if domain == "torrent" {
        let pending = fields["pendingReads"]
            .as_object_mut()
            .expect("pending reads");
        let mut by_id = serde_json::Map::new();
        for item in pending.values_mut() {
            item.as_object_mut()
                .expect("pending read")
                .remove("sequence");
            by_id.insert(text(&item["requestId"]).to_owned(), item.clone());
        }
        if by_id.len() == pending.len() {
            *pending = by_id;
        }
    }
}

pub(crate) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let domain = c.route.split('.').next().expect("mock domain");
    match domain {
        "value" => return value::handle(c, state),
        "pow" => pow::handle(c, state),
        "nzb" => nzb::handle(c, state),
        "soulseek" => soulseek::handle(c, state),
        _ => torrent::handle(c, state),
    }
    arm(domain, state, c.options, c.now_ms);
}

// A virtual transport delay must never deliver bytes after revocation. End
// each affected request once, retaining its original channel and wire ID.
fn revoke_replies(engine: &mut Engine, replace: impl Fn(&str, &Value) -> Option<Value>) {
    engine.pending.retain_mut(|pending| {
        let Some(mut failure) = replace(pending.window_id(), &pending.message) else {
            return true;
        };
        failure["type"] = pending.message["type"].take();
        failure["id"] = pending.message["id"].take();
        pending.message = failure;
        pending.deliver_reply();
        false
    });
}

pub(crate) fn revoke(domain: &str, engine: &mut Engine, window: &str) {
    if domain == "pow" {
        engine.cancel_pending(window);
        pow::destroy(engine, window);
    } else if domain == "soulseek" {
        soulseek::revoke_pending(engine, |target, _| target == window);
        soulseek::destroy(&mut engine.data, window, false);
    } else {
        torrent::revoke(engine, window);
    }
}

pub(crate) fn destroy(domain: &str, engine: &mut Engine, window: &str) {
    match domain {
        "value" => value::destroy(&mut engine.data, window),
        "pow" => pow::destroy(engine, window),
        "soulseek" => soulseek::destroy(&mut engine.data, window, true),
        "torrent" => torrent::destroy(engine, window),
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
        "nzb" => nzb::active(state),
        "soulseek" => soulseek::active(state),
        _ => torrent::active(state),
    };
    if active {
        let step = if matches!(domain, "nzb" | "soulseek") {
            250
        } else {
            options["stepMs"].as_u64().unwrap_or(1000)
        };
        let tick = options["tickMs"].as_u64().unwrap_or(step).max(1);
        state["tick"] = json!(now.checked_add(tick));
    }
}

fn advance(domain: &str, engine: &mut Engine, steps: u32) -> Vec<String> {
    let finished = match domain {
        "pow" => pow::advance(engine, steps),
        "torrent" => {
            torrent::advance(engine, steps);
            vec![]
        }
        "soulseek" => {
            soulseek::advance(engine, steps);
            vec![]
        }
        "nzb" => {
            nzb::advance(&mut engine.data, steps);
            vec![]
        }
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
    ///
    /// ```
    /// use kehto_mocks::{MockOptions, create_mock_soulseek_service};
    /// use serde_json::json;
    ///
    /// let peers = create_mock_soulseek_service(MockOptions::default());
    /// let request = json!({"type":"soulseek.search","id":"a","request":{"text":"debian"}});
    /// let query = peers.dispatch("player", &request);
    /// let poll = json!({"type":"soulseek.results","id":"b","queryId":query[0]["value"]["queryId"]});
    /// peers.advance(1);
    /// let page = peers.dispatch("player", &poll);
    /// assert_eq!(page[0]["value"]["files"][0]["username"], "tux-mirror");
    /// ```
    pub fn advance(&self, steps: u32) -> Vec<String> {
        advance(self.domain(), &mut self.mock.lock(), steps)
    }
}
