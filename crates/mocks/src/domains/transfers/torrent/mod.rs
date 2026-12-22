//! NAP-TORRENT #72 bc99787e3cf0. An in-memory test engine over the
//! synthetic Linux catalog. Persistent jobs survive endpoint closure until
//! mock reset. No actual file, picker, network transport or seeder is used.
mod reads;
mod settings;
mod source;
mod status;
pub use source::{DEFAULT_TRACKER, binary_length, mock_metainfo, parse_torrent_source};
pub use status::{torrent_status, torrent_summary};

use super::{config, fields, next, number, owner, uint};
use crate::{
    FIXTURES, MockRouteContext,
    handler::{Engine, Mailbox},
    store::{items, strings, text},
};
use serde_json::{Value, json};
use status::running;

fn caps() -> &'static Value {
    &FIXTURES["TORRENT_CAPABILITIES"]
}

fn error(code: &str) -> Value {
    json!({"ok":false,"error":code})
}

fn pace(config: &Value) -> f64 {
    config["progressPerStep"]
        .as_f64()
        .filter(|n| *n > 0.)
        .unwrap_or(0.25)
}

fn notify(mailbox: &Mailbox, job: &Value, message: Value) {
    if let Some(window) = job["windowId"].as_str() {
        mailbox.push(window, message);
    }
}

fn transition(mailbox: &Mailbox, job: &mut Value, next: &str, pace: f64) {
    job["state"] = json!(next);
    if next == "error" {
        job["error"] = json!("no-peers");
        notify(
            mailbox,
            job,
            json!({"type":"torrent.error","jobId":job["jobId"],"error":"no-peers"}),
        );
    }
    notify(
        mailbox,
        job,
        json!({"type":"torrent.state","jobId":job["jobId"],"state":next,"status":torrent_status(job,pace)}),
    );
}

fn step(mailbox: &Mailbox, job: &mut Value, pace: f64) {
    if !running(job) {
        return;
    }
    if job["state"] == "metadata" {
        let known = job["image"].is_object();
        job["metadataKnown"] = json!(known);
        return transition(
            mailbox,
            job,
            if known { "downloading" } else { "error" },
            pace,
        );
    }
    let size = uint(&job["image"]["sizeBytes"]);
    let slice = (size as f64 * pace).round() as u64;
    if job["state"] == "seeding" || job["mode"] == "download-and-seed" {
        let uploaded = uint(&job["uploadedBytes"]).saturating_add(slice.saturating_add(5) / 10);
        job["uploadedBytes"] = json!(uploaded);
    }
    if job["state"] == "downloading" {
        let count = uint(&job["downloadedBytes"])
            .saturating_add(slice)
            .min(size);
        job["downloadedBytes"] = json!(count);
        if count == size {
            let status = if job["settings"]["seedAfterComplete"] == true {
                "seeding"
            } else {
                "complete"
            };
            return transition(mailbox, job, status, pace);
        }
    }
    notify(
        mailbox,
        job,
        json!({"type":"torrent.progress","jobId":job["jobId"],"status":torrent_status(job,pace)}),
    );
}

pub(super) fn active(state: &Value) -> bool {
    state["jobs"]
        .as_object()
        .expect("torrent jobs")
        .values()
        .any(|job| matches!(text(&job["state"]), "metadata" | "downloading"))
}

pub(super) fn advance(engine: &mut Engine, steps: u32) {
    let options = config(&engine.options, "torrent");
    let pace = pace(options);
    let elapsed = options["stepMs"].as_u64().unwrap_or(1000);
    let state = &mut engine.data;
    let order = strings(&state["jobOrder"])
        .map(String::from)
        .collect::<Vec<_>>();
    for _ in 0..steps {
        for id in &order {
            step(&engine.mailbox, &mut state["jobs"][id], pace);
        }
        reads::settle(&engine.mailbox, state, elapsed);
    }
}

fn pause(c: &mut MockRouteContext<'_>, job: &mut Value, pace: f64) {
    if !running(job) {
        return c.fail("unsupported-state");
    }
    job["resumeState"] = job["state"].clone();
    transition(c.mailbox, job, "paused", pace);
    c.reply(json!({"status":torrent_status(job,pace)}));
}

fn resume(c: &mut MockRouteContext<'_>, job: &mut Value, pace: f64) {
    if job["state"] == "paused" {
        let resume = job
            .as_object_mut()
            .expect("paused job")
            .remove("resumeState")
            .expect("previous state");
        let next = if resume == "seeding" && job["settings"]["seedAfterComplete"] == false {
            "complete"
        } else {
            text(&resume)
        };
        transition(c.mailbox, job, next, pace);
    }
    c.reply(json!({"status":torrent_status(job,pace)}));
}

fn retire(state: &mut Value, id: &str) {
    state["jobs"]
        .as_object_mut()
        .expect("torrent jobs")
        .remove(id);
    state["jobOrder"]
        .as_array_mut()
        .expect("job order")
        .retain(|v| v != id);
    state["retired"][id] = json!(true);
}

fn remove(c: &mut MockRouteContext<'_>, state: &mut Value, id: &str) {
    reads::end(c.mailbox, state, "jobId", id, "job-not-found");
    retire(state, id);
    let mut result = json!({"ok":true,"jobId":id});
    if c.message["options"]["deleteData"] == true {
        result["deletedData"] = json!(true);
    }
    c.reply(json!({"result":result}));
}

fn owns(c: &MockRouteContext<'_>, job: &Value, principal: &Value) -> bool {
    job["owner"] == *principal
        && (job["retention"] == "persistent" || job["windowId"] == c.window_id)
}

fn jobs(c: &mut MockRouteContext<'_>, state: &mut Value, pace: f64) {
    let principal = owner(c);
    let mut rows = Vec::new();
    for id in items(&state["jobOrder"]).to_vec() {
        let job = &mut state["jobs"][text(&id)];
        if owns(c, job, &principal) && settings::matches(job, &c.message["filter"]) {
            job["windowId"] = json!(c.window_id);
            rows.push(torrent_summary(job, pace));
        }
    }
    c.reply(json!({"jobs":rows}));
}

fn route_job(c: &mut MockRouteContext<'_>, state: &mut Value, pace: f64) {
    let id = c.message["jobId"]
        .as_str()
        .unwrap_or_else(|| text(&c.message["request"]["jobId"]));
    if !owns(c, &state["jobs"][id], &owner(c)) {
        match c.route {
            "torrent.read"
            | "torrent.saveFile"
            | "torrent.openFile"
            | "torrent.update"
            | "torrent.metadata"
            | "torrent.exportMetainfo"
            | "torrent.remove" => c.reply(json!({"result":error("job-not-found")})),
            _ => c.fail("job-not-found"),
        }
        return;
    }
    let job = &mut state["jobs"][id];
    job["windowId"] = json!(c.window_id);
    match c.route {
        "torrent.pause" => pause(c, job, pace),
        "torrent.resume" => resume(c, job, pace),
        "torrent.read" => reads::read(c, state, id),
        "torrent.remove" => remove(c, state, id),
        "torrent.update" => c.reply(json!({"result":settings::update(c,job,pace)})),
        "torrent.files" => c.reply(json!({"files":status::files(job)})),
        "torrent.saveFile" | "torrent.openFile" => {
            let result =
                status::file_action(job, &c.message["fileIndex"], c.route == "torrent.saveFile");
            c.reply(json!({"result":result}));
        }
        "torrent.metadata" | "torrent.exportMetainfo" => {
            let result = status::metadata(job, c.route == "torrent.exportMetainfo");
            c.reply(json!({"result":result}));
        }
        _ => {
            if c.route == "torrent.selectFiles"
                && let Err(reason) = settings::select(job, &c.message["selection"])
            {
                return c.fail(reason);
            }
            c.reply(json!({"status":torrent_status(job,pace)}));
        }
    }
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let pace = pace(config(c.options, "torrent"));
    match c.route {
        "torrent.capabilities" => c.reply(json!({"capabilities":caps()})),
        "torrent.pickFiles" => settings::pick(c, state),
        "torrent.add" => settings::add(c, state),
        "torrent.jobs" => jobs(c, state, pace),
        "torrent.cancel" => reads::cancel(c, state),
        _ => route_job(c, state, pace),
    }
}

pub(super) fn revoke(engine: &mut Engine, window: &str) {
    super::revoke_replies(engine, |target, message| {
        if target != window {
            return None;
        }
        let failure = if message.get("result").is_some() {
            json!({"result":error("permission-revoked")})
        } else if message.get("ack").is_some() {
            json!({"ack":error("permission-revoked")})
        } else {
            json!({"error":"permission-revoked"})
        };
        Some(failure)
    });
    let state = &mut engine.data;
    reads::end(
        &engine.mailbox,
        state,
        "windowId",
        window,
        "permission-revoked",
    );
    for job in state["jobs"]
        .as_object_mut()
        .expect("torrent jobs")
        .values_mut()
    {
        if job["windowId"] == window && running(job) {
            job["resumeState"] = job["state"].clone();
            job["state"] = json!("paused");
        }
    }
}

pub(super) fn destroy(engine: &mut Engine, window: &str) {
    let state = &mut engine.data;
    reads::end(&engine.mailbox, state, "windowId", window, "cancelled");
    state["fileSets"]
        .as_object_mut()
        .expect("file sets")
        .retain(|_, set| set["windowId"] != window);
    for id in items(&state["jobOrder"]).to_vec() {
        let job = &mut state["jobs"][text(&id)];
        if job["windowId"] != window {
            continue;
        }
        if job["retention"] == "session" {
            retire(state, text(&id));
        } else {
            // A new document must establish ownership with jobs/status
            // before a retained job can deliver to its window again.
            job["windowId"] = Value::Null;
        }
    }
}
