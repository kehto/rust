//! NAP-WORKER PR 107 (597ce99). No source code is evaluated. The mock uses
//! the web fixture program and rejects requests for the opaque posture.

use crate::{
    MockRouteContext, MockService,
    handler::Engine,
    store::{items, text},
};
use serde_json::{Value, json};

/// The JSON posture admits the same values as serde_json. The type itself
/// excludes functions, non-finite numbers, cycles and arbitrary prototypes.
pub type MockWorkerData = Value;

/// Check a raw worker payload before decoding it at the host boundary.
/// Every `serde_json::Value` is already valid [`MockWorkerData`]. This check
/// rejects malformed JSON, non-finite numbers and invalid UTF-8 before conversion.
/// Use the worker service to enforce per-endpoint size and queue limits.
///
/// ```
/// use kehto_mocks::is_mock_worker_data;
/// assert!(is_mock_worker_data(r#"{"task":"sum","values":[2,3]}"#));
/// assert!(!is_mock_worker_data("[NaN]"));
/// ```
pub fn is_mock_worker_data(input: impl AsRef<[u8]>) -> bool {
    serde_json::from_slice::<MockWorkerData>(input.as_ref()).is_ok()
}

/// Run the deterministic worker transform over JSON data.
pub fn run_mock_worker_program(data: &MockWorkerData) -> MockWorkerData {
    match text(&data["task"]) {
        "sum"
            if data["values"].is_array() && items(&data["values"]).iter().all(Value::is_number) =>
        {
            let sum = items(&data["values"])
                .iter()
                .filter_map(Value::as_f64)
                .sum::<f64>();
            if sum.fract() == 0.0 && sum.abs() < 9_007_199_254_740_992.0 {
                json!({"sum":sum as i64})
            } else {
                json!({"sum":sum})
            }
        }
        "upper" if data["text"].is_string() => json!({"text":text(&data["text"]).to_uppercase()}),
        "reverse" if data["items"].is_array() => {
            json!({"items":items(&data["items"]).iter().rev().collect::<Vec<_>>()})
        }
        _ => json!({"echo":data}),
    }
}

fn reject(c: &mut MockRouteContext<'_>, code: &str, message: &str) {
    if c.route != "worker.send" {
        c.reply(json!({"ok":false,"error":{"code":code,"message":message}}));
    }
}

fn next_worker_id(workers: &serde_json::Map<String, Value>, rng: &mut crate::SeededRng) -> String {
    let mut id = format!("w-{}", rng.hex(8));
    while workers.contains_key(&id) {
        id = format!("w-{}", rng.hex(8));
    }
    id
}

fn create(c: &mut MockRouteContext<'_>, s: &mut Value) {
    let source = text(&c.message["source"]);
    if source.is_empty() {
        return reject(c, "INVALID_REQUEST", "source must be non-empty text.");
    }
    if let Some(options) = c.message.get("options") {
        if options["data"] == "opaque" {
            return reject(c, "NOT_ALLOWED", "Opaque workers are disabled.");
        }
        if !options.is_object() || options.get("data").is_some_and(|p| p != "json") {
            return reject(c, "INVALID_REQUEST", "Unknown worker data posture.");
        }
    }
    if source.len() as u64
        > s["limits"]["maxSourceBytes"]
            .as_u64()
            .expect("worker source limit")
    {
        return reject(c, "LIMIT_EXCEEDED", "source exceeds maxSourceBytes.");
    }
    let workers = s["workers"].as_object().expect("worker records");
    let live = workers
        .values()
        .filter(|w| w["windowId"] == c.window_id && w["state"] == "live")
        .count();
    if live as u64
        >= s["limits"]["maxWorkers"]
            .as_u64()
            .expect("worker count limit")
    {
        return reject(c, "LIMIT_EXCEEDED", "maxWorkers reached for this endpoint.");
    }
    let id = next_worker_id(workers, c.rng);
    s["workers"][&id] =
        json!({"workerId":id,"windowId":c.window_id,"state":"live","source":source,"queued":0});
    c.reply(json!({"ok":true,"workerId":id}));
    let delay = s["tickMs"].as_u64().unwrap_or(5);
    if source.contains("throw") {
        c.after(
            delay,
            error(&id, "EXECUTION_FAILED", "Uncaught error in worker program."),
        );
        c.after(delay, closed(&id, "failed"));
    } else if source.contains("close()") {
        c.after(delay, closed(&id, "selfClosed"));
    }
}

fn error(id: &str, code: &str, message: &str) -> Value {
    json!({"type":"worker.error","workerId":id,"error":{"code":code,"message":message}})
}

fn closed(id: &str, reason: &str) -> Value {
    json!({"type":"worker.closed","workerId":id,"reason":reason})
}

fn close(worker: &mut Value, reason: &str) {
    worker["state"] = json!("closed");
    worker["queued"] = json!(0);
    worker["reason"] = json!(reason);
}

fn failure(c: &mut MockRouteContext<'_>, worker: &mut Value, code: &str, message: &str) {
    if c.route == "worker.post" {
        return reject(c, code, message);
    }
    let reason = if code == "LIMIT_EXCEEDED" {
        "limitExceeded"
    } else {
        "failed"
    };
    let id = text(&worker["workerId"]);
    c.push(error(id, code, message));
    c.push(closed(id, reason));
    close(worker, reason);
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, s: &mut Value) {
    if c.route != "worker.send" {
        let request_id = text(&c.message["id"]);
        // Only the first outstanding request owns this correlation ID.
        if request_id.is_empty() || c.is_pending(request_id) {
            return;
        }
    }
    match c.route {
        "worker.info" => return c.reply(json!({"ok":true,"limits":s["limits"]})),
        "worker.create" => return create(c, s),
        "worker.send" | "worker.post" | "worker.terminate" => {}
        _ => return,
    }
    let Some(id) = c.message["workerId"].as_str() else {
        return reject(c, "INVALID_REQUEST", "workerId must be text.");
    };
    if s["workers"][id]["windowId"] != c.window_id {
        return reject(c, "NOT_FOUND", "No such worker for this endpoint.");
    }
    let max = s["limits"]["maxMessageBytes"]
        .as_u64()
        .expect("worker payload limit");
    let cap = s["limits"]["maxQueuedMessages"]
        .as_u64()
        .expect("worker queue limit");
    let delay = s["tickMs"].as_u64().unwrap_or(5);
    let worker = &mut s["workers"][id];
    if c.route == "worker.terminate" {
        if worker["state"] == "live" {
            close(worker, "terminated");
            c.push(closed(id, "terminated"));
        }
        return c.reply(json!({"ok":true}));
    }
    if worker["state"] != "live" {
        return reject(c, "WORKER_CLOSED", "The worker has closed.");
    }
    let Some(data) = c.message.get("data") else {
        return failure(c, worker, "INVALID_REQUEST", "data must be WorkerData.");
    };
    if data.to_string().len() as u64 > max {
        return failure(c, worker, "LIMIT_EXCEEDED", "data exceeds maxMessageBytes.");
    }
    if worker["queued"].as_u64().expect("worker queue length") >= cap {
        return failure(
            c,
            worker,
            "LIMIT_EXCEEDED",
            "The worker inbound queue is full.",
        );
    }
    super::increment(&mut worker["queued"]);
    if c.route == "worker.post" {
        c.reply(json!({"ok":true}));
    }
    let output = run_mock_worker_program(data);
    if output.to_string().len() as u64 > max {
        c.after(
            delay,
            error(
                id,
                "LIMIT_EXCEEDED",
                "Worker output exceeds maxMessageBytes.",
            ),
        );
        c.after(delay, closed(id, "limitExceeded"));
    } else {
        c.after(
            delay,
            json!({"type":"worker.message","workerId":id,"data":output}),
        );
    }
}

pub(super) fn on_due(s: &mut Value, msg: &Value) -> bool {
    let id = text(&msg["workerId"]);
    if s["workers"][id]["state"] != "live" {
        return false;
    }
    let w = &mut s["workers"][id];
    if msg["type"] == "worker.closed" {
        close(w, text(&msg["reason"]));
    } else if msg["type"] == "worker.message" {
        w["queued"] = json!(
            w["queued"]
                .as_u64()
                .expect("worker queue length")
                .saturating_sub(1)
        );
    }
    true
}

pub(super) fn destroy(s: &mut Value, window: &str) {
    s["workers"]
        .as_object_mut()
        .expect("worker records")
        .retain(|_, w| w["windowId"] != window);
}

pub(super) fn revoke(e: &mut Engine, window: &str) {
    for (id, w) in e.data["workers"].as_object_mut().expect("worker records") {
        if w["windowId"] == window && w["state"] == "live" {
            close(w, "revoked");
            e.mailbox.push(window, closed(id, "revoked"));
        }
    }
}

fn terminate_with_error(e: &mut Engine, id: &str, code: &str, message: &str, reason: &str) -> bool {
    let worker = &mut e.data["workers"][id];
    let window = text(&worker["windowId"]).to_owned();
    close(worker, reason);
    e.mailbox.push(&window, error(id, code, message));
    e.mailbox.push(&window, closed(id, reason))
}

impl MockService {
    /// Simulate an output event from a live mock worker. Oversized output
    /// terminates the worker and returns false, as required by NAP-WORKER.
    pub fn emit_message(&self, id: &str, data: &Value) -> bool {
        let mut e = self.mock.lock();
        if self.domain() != "worker" || e.data["workers"][id]["state"] != "live" {
            return false;
        }
        let max = e.data["limits"]["maxMessageBytes"]
            .as_u64()
            .expect("worker payload limit");
        if data.to_string().len() as u64 > max {
            terminate_with_error(
                &mut e,
                id,
                "LIMIT_EXCEEDED",
                "Worker output exceeds maxMessageBytes.",
                "limitExceeded",
            );
            return false;
        }
        e.mailbox.push(
            text(&e.data["workers"][id]["windowId"]),
            json!({"type":"worker.message","workerId":id,"data":data}),
        )
    }

    /// Emit one ordered error/closed pair for a live worker.
    pub fn crash(&self, id: &str, message: &str) -> bool {
        let mut e = self.mock.lock();
        if self.domain() != "worker" || e.data["workers"][id]["state"] != "live" {
            return false;
        }
        terminate_with_error(&mut e, id, "EXECUTION_FAILED", message, "failed")
    }
}

#[cfg(test)]
mod tests {
    use crate::{MockOptions, create_mock_worker_service, create_seeded_rng};
    use serde_json::json;

    #[test]
    fn replaying_the_seed_cannot_replace_live_or_retired_handles() {
        let options = MockOptions::default();
        let seed = options.seed;
        let worker = create_mock_worker_service(options);
        let create = |window: &str| {
            worker.dispatch(
                window,
                &json!({"type":"worker.create","id":"r","source":"test"}),
            )[0]["workerId"]
                .clone()
        };
        let original = create("first");
        worker.mock.lock().rng = create_seeded_rng(seed);
        let other = create("second");
        assert_ne!(original, other);
        worker.dispatch(
            "first",
            &json!({"type":"worker.terminate","id":"t","workerId":original}),
        );
        worker.mock.lock().rng = create_seeded_rng(seed);
        let replacement = create("first");
        assert_ne!(original, replacement);
        assert_ne!(other, replacement);
        assert_eq!(
            worker.mock.state()["workers"][original.as_str().unwrap()]["reason"],
            "terminated"
        );
    }
}
