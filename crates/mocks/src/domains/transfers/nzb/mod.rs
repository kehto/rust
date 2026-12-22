//! NAP-NZB #136 3a426fe433d4. This in-memory downloader keeps jobs and
//! replay records across window closure, until the host resets the mock.
//! It never downloads data, follows URLs, or starts an external process.
mod files;
mod source;
pub use source::{mock_nzb_document, mock_nzb_url};

use super::{config, fields, next, number, owner, uint};
use crate::{
    FIXTURES, MockRouteContext,
    store::{items, strings, text},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

type Outcome = Result<Value, Value>;
const MAX_COUNT: u64 = (1 << 53) - 1;

fn error(code: &str, message: impl AsRef<str>) -> Value {
    json!({"code":code,"message":message.as_ref()})
}

fn invalid(message: &str) -> Value {
    error("invalid_request", message)
}

fn unknown_job() -> Value {
    error("not_found", "Unknown job")
}

fn only(value: &Value, keys: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|obj| obj.keys().all(|key| keys.contains(&key.as_str())))
}

fn request<'a>(c: &'a MockRouteContext<'_>, allowed: &[&str]) -> Result<&'a Value, Value> {
    let request = &c.message["request"];
    if !only(request, allowed) {
        return Err(invalid("request has an invalid shape or unknown fields"));
    }
    Ok(request)
}

fn downloader(id: &Value) -> Result<&'static Value, Value> {
    if text(id).is_empty() {
        return Err(invalid("downloaderId must be nonempty text"));
    }
    items(&FIXTURES["NZB_DOWNLOADERS"])
        .iter()
        .find(|row| &row["downloaderId"] == id)
        .ok_or_else(|| error("not_found", "Unknown downloader"))
}

fn adapter(job: &Value) -> &'static Value {
    downloader(&job["downloaderId"]).expect("admitted NZB downloader")
}

fn visible(job: &Value, principal: &Value) -> bool {
    job["owner"] == *principal && job["forgotten"] == false
}

fn owned<'a>(state: &'a Value, c: &MockRouteContext<'_>, id: &Value) -> Result<&'a Value, Value> {
    if text(id).is_empty() {
        return Err(invalid("jobId must be nonempty text"));
    }
    let job = &state["jobs"][text(id)];
    if !visible(job, &owner(c)) {
        return Err(unknown_job());
    }
    Ok(job)
}

fn operation_key(request: &Value) -> Result<&str, Value> {
    let key = text(&request["operationKey"]);
    if key.is_empty() {
        return Err(invalid("operationKey must be nonempty text"));
    }
    Ok(key)
}

// NAP-NZB requires comparison by exact parameters regardless of member
// order, including password changes. Keep only a digest in inspectable state.
// A completed mutation remains replayable after the job is forgotten.
struct Mutation {
    key: String,
    digest: String,
    until: u64,
}

impl Mutation {
    fn new(c: &MockRouteContext<'_>, downloader: &Value, key: &str) -> Self {
        let key = json!([owner(c), downloader["downloaderId"], key]).to_string();
        let mut contents = json!([c.route, c.message["request"]]);
        contents.sort_all_objects();
        let digest = hex::encode(Sha256::digest(contents.to_string()));
        Self {
            key,
            digest,
            until: c.now_ms / 1000 + uint(&downloader["replaySeconds"]),
        }
    }

    fn replay(&self, state: &Value) -> Option<Outcome> {
        let record = state["replay"].get(&self.key)?;
        if record["params"] != self.digest {
            let mut reason = error("conflict", "Operation key reused with different parameters");
            reason["replayUntil"] = record["replayUntil"].clone();
            return Some(Err(reason));
        }
        let outcome = &record["outcome"];
        Some(if let Some(error) = outcome.get("error") {
            Err(error.clone())
        } else {
            Ok(outcome["result"].clone())
        })
    }

    fn record(self, state: &mut Value, mut result: Outcome) -> Outcome {
        let field = match &mut result {
            Ok(value) => {
                value["replayUntil"] = json!(self.until);
                json!({"result":value})
            }
            Err(error) => {
                error["replayUntil"] = json!(self.until);
                json!({"error":error})
            }
        };
        state["replay"][self.key] =
            json!({"params":self.digest,"replayUntil":self.until,"outcome":field});
        result
    }
}

fn add(c: &MockRouteContext<'_>, state: &mut Value) -> Outcome {
    let request = request(
        c,
        &[
            "downloaderId",
            "operationKey",
            "source",
            "name",
            "categoryId",
            "priority",
            "startPaused",
            "password",
        ],
    )?;
    let downloader = downloader(&request["downloaderId"])?;
    let key = operation_key(request)?;
    source::validate_options(request, downloader)?;
    let image = source::resolve(&request["source"], downloader)?;
    let mutation = Mutation::new(c, downloader, key);
    if let Some(result) = mutation.replay(state) {
        return result;
    }
    let Some(image) = image else {
        return mutation.record(
            state,
            Err(error(
                "backend_rejected",
                "No such articles on the news server",
            )),
        );
    };
    let id = format!("job-{}", next(&mut state["nextJob"]));
    let paused = request["startPaused"] == true;
    let mut job = json!({
        "jobId":id,"windowId":c.window_id,"owner":owner(c),"downloaderId":downloader["downloaderId"],
        "name":request.get("name").unwrap_or(&image["fileName"]),
        "state":if paused{"paused"}else{"queued"},"downloadPaused":paused,
        "progress":0,"stage":0,"image":image,"forgotten":false
    });
    if let Some(category) = request.get("categoryId") {
        job["categoryId"] = category.clone();
    }
    let result = json!({"job":observe(&job,c.now_ms)});
    state["jobs"][id] = job;
    mutation.record(state, Ok(result))
}

fn terminal(job: &Value) -> bool {
    matches!(
        text(&job["state"]),
        "completed" | "failed" | "cancelled" | "skipped"
    )
}

fn applicable(job: &Value, action: &str) -> bool {
    let state = text(&job["state"]);
    match action {
        "pause" | "resume" => matches!(state, "queued" | "downloading" | "paused"),
        "cancel" => !terminal(job) && state != "unknown",
        "retry" => matches!(state, "failed" | "cancelled"),
        _ => terminal(job),
    }
}

fn apply(job: &mut Value, action: &str) {
    match action {
        "pause" => {
            job["state"] = json!("paused");
            job["downloadPaused"] = json!(true);
        }
        "resume" => {
            job["downloadPaused"] = json!(false);
            if job["state"] == "paused" {
                job["state"] = json!(if job["progress"] == 0 {
                    "queued"
                } else {
                    "downloading"
                });
            }
        }
        "cancel" => job["state"] = json!("cancelled"),
        "retry" => {
            job["state"] = json!("queued");
            job["downloadPaused"] = json!(false);
            job["progress"] = json!(0);
            job["stage"] = json!(0);
        }
        _ => job["forgotten"] = json!(true),
    }
}

fn control(c: &MockRouteContext<'_>, state: &mut Value) -> Outcome {
    let request = request(c, &["jobId", "operationKey", "action"])?;
    let action = text(&request["action"]);
    if !matches!(
        action,
        "pause" | "resume" | "cancel" | "retry" | "forget" | "delete"
    ) {
        return Err(invalid("action is not a JobAction"));
    }
    let key = operation_key(request)?;
    let id = text(&request["jobId"]);
    let job = state["jobs"]
        .get(id)
        .filter(|j| j["owner"] == owner(c))
        .ok_or_else(unknown_job)?;
    let downloader = adapter(job);
    if !strings(&downloader["actions"]).any(|a| a == action) {
        return Err(error(
            "unsupported",
            format!("Downloader does not implement {action}"),
        ));
    }
    if action == "delete" && config(c.options, "nzb")["deleteAuthorized"] == false {
        return Err(error(
            "permission_denied",
            "Deleting download data is not authorized",
        ));
    }
    let mutation = Mutation::new(c, downloader, key);
    if let Some(result) = mutation.replay(state) {
        return result;
    }
    let job = &mut state["jobs"][id];
    if job["forgotten"] == true {
        return Err(unknown_job());
    }
    if !applicable(job, action) {
        return Err(error(
            "invalid_state",
            format!("{action} is not applicable while {}", text(&job["state"])),
        ));
    }
    apply(job, action);
    let mut result = json!({"jobId":id,"action":action});
    if job["forgotten"] != true {
        result["job"] = observe(job, c.now_ms);
    }
    mutation.record(state, Ok(result))
}

fn observe(job: &Value, now: u64) -> Value {
    let downloader = adapter(job);
    let mut result = fields(
        job,
        &["jobId", "downloaderId", "name", "state", "categoryId"],
    );
    let actions = strings(&downloader["actions"])
        .filter(|action| {
            applicable(job, action)
                && !(*action == "pause" && job["downloadPaused"] == true)
                && !(*action == "resume" && job["downloadPaused"] == false)
        })
        .collect::<Vec<_>>();
    result["observedAt"] = json!(now / 1000);
    result["canReadFiles"] =
        json!(job["state"] == "completed" && downloader["canReadFiles"] == true);
    if actions.contains(&"pause") || actions.contains(&"resume") {
        result["downloadPaused"] = job["downloadPaused"].clone();
    }
    result["actions"] = json!(actions);
    let downloading = job["state"] == "downloading";
    let size = uint(&job["image"]["sizeBytes"]);
    let progress = job["progress"].as_f64().expect("NZB progress");
    if progress > 0. || downloading {
        result["downloadProgress"] = job["progress"].clone();
        result["downloadedBytes"] = number((size as f64 * progress).round());
        result["totalBytes"] = json!(size);
    }
    if downloading {
        result["downloadRate"] = json!(size.saturating_add(2) / 4);
    }
    if job["state"] == "processing" {
        result["stage"] = json!(if job["stage"] == 0 {
            "Repairing"
        } else {
            "Extracting"
        });
    }
    result
}

fn page(request: &Value, downloader: &Value, rows: Vec<Value>, field: &str, id: &str) -> Outcome {
    let max = uint(&downloader["maxPageSize"]);
    if request.get("after").is_some_and(|v| !v.is_string())
        || request
            .get("limit")
            .is_some_and(|v| !(1..=MAX_COUNT).contains(&uint(v)))
    {
        return Err(invalid("after must be text and limit positive"));
    }
    let limit = request["limit"].as_u64().unwrap_or(max.min(100));
    if limit > max {
        return Err(error(
            "limit_exceeded",
            format!("limit exceeds maxPageSize ({max})"),
        ));
    }
    let after = text(&request["after"]);
    let mut remaining = rows.into_iter().filter(|row| text(&row[id]) > after);
    let results = remaining.by_ref().take(limit as usize).collect::<Vec<_>>();
    let next = if remaining.next().is_some() {
        results.last().map(|row| &row[id])
    } else {
        None
    };
    Ok(json!({(field):results,"next":next}))
}

fn jobs(c: &MockRouteContext<'_>, state: &Value) -> Outcome {
    let request = request(c, &["downloaderId", "after", "limit"])?;
    let downloader = downloader(&request["downloaderId"])?;
    let principal = owner(c);
    let mut rows = state["jobs"]
        .as_object()
        .expect("NZB jobs")
        .values()
        .filter(|job| visible(job, &principal) && job["downloaderId"] == downloader["downloaderId"])
        .map(|job| observe(job, c.now_ms))
        .collect::<Vec<_>>();
    rows.sort_by(|a, b| text(&a["jobId"]).cmp(text(&b["jobId"])));
    page(request, downloader, rows, "jobs", "jobId")
}

fn route(c: &MockRouteContext<'_>, state: &mut Value) -> Outcome {
    let allowed: &[&str] = match c.route {
        "nzb.downloaders" => &["type", "id"],
        "nzb.status" => &["type", "id", "jobId"],
        _ => &["type", "id", "request"],
    };
    if !only(c.message, allowed) {
        return Err(invalid("unknown request field"));
    }
    match c.route {
        "nzb.downloaders" => Ok(json!({"downloaders":FIXTURES["NZB_DOWNLOADERS"]})),
        "nzb.add" => add(c, state),
        "nzb.jobs" => jobs(c, state),
        "nzb.status" => owned(state, c, &c.message["jobId"]).map(|job| observe(job, c.now_ms)),
        "nzb.control" => control(c, state),
        "nzb.files" => files::list(c, state),
        _ => files::read(c, state),
    }
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    // Wire IDs guard outstanding replies. Only operationKey controls replay
    // after delivery, so a client can then reuse the wire ID independently.
    let id = text(&c.message["id"]);
    if id.is_empty() || c.is_pending(id) {
        return;
    }
    match route(c, state) {
        Ok(result) => c.reply(json!({"result":result})),
        Err(error) => c.reply(json!({"error":error})),
    }
}

pub(super) fn active(state: &Value) -> bool {
    state["jobs"]
        .as_object()
        .expect("NZB jobs")
        .values()
        .any(|job| !terminal(job) && job["downloadPaused"] != true)
}

fn step(job: &mut Value) {
    match text(&job["state"]) {
        "queued" => job["state"] = json!("downloading"),
        "downloading" => {
            let progress = job["progress"].as_f64().expect("NZB progress") + 0.25;
            job["progress"] = number(progress);
            if progress >= 1. {
                job["state"] = json!("processing");
            }
        }
        "processing" => {
            let stage = super::super::increment(&mut job["stage"]);
            if stage == 2 {
                job["state"] = json!("completed");
            }
        }
        _ => {}
    }
}

pub(super) fn advance(state: &mut Value, steps: u32) {
    for _ in 0..steps {
        if !active(state) {
            break;
        }
        for job in state["jobs"]
            .as_object_mut()
            .expect("NZB jobs")
            .values_mut()
        {
            step(job);
        }
    }
}
