//! Window-bound file selections, import/export jobs and virtual-time controls.

use super::{Outcome, options, pin_at, read, signed_in, write};
use crate::{
    MockRouteContext, MockService,
    domains::{INITIAL, increment},
    handler::Engine,
    linux_distros, mock_hex,
    store::text,
};
use serde_json::{Value, json};

fn file_set(state: &mut Value, files: Vec<Value>, name: &str) -> Value {
    let id = increment(&mut state["counters"]["fileSet"]);
    let total: u64 = files.iter().filter_map(|file| file["size"].as_u64()).sum();
    json!({"runtimeFileSetId":format!("fs-{id}"),"files":files,"displayName":name,"totalBytes":total})
}

fn remember(state: &mut Value, window: &str, selection: &Value) {
    state["fileSets"][text(&selection["runtimeFileSetId"])] =
        json!({"windowId":window,"fileSet":selection});
}

pub(super) fn pick(c: &MockRouteContext<'_>, state: &mut Value) -> Outcome {
    let scripted = state
        .as_object_mut()
        .expect("Hashtree state")
        .remove("nextPick");
    let selection = if let Some(scripted) = scripted {
        if scripted == "cancel" {
            return Err("file-pick-cancelled");
        }
        scripted
    } else {
        let directory = c.message["options"]["directory"] == true;
        let catalog = linux_distros();
        let count = if directory { catalog.len() } else { 1 };
        let files = catalog[..count]
            .iter()
            .map(|image| {
                let path = format!("{}/{}", text(&image["id"]), text(&image["fileName"]));
                read::entry(&state["nodes"][text(&image["sha256"])], &path, None)
            })
            .collect();
        let name = if directory {
            "distros"
        } else {
            text(&catalog[0]["fileName"])
        };
        file_set(state, files, name)
    };
    remember(state, c.window_id, &selection);
    Ok(json!({"ok":true,"fileSet":selection}))
}

fn import(c: &MockRouteContext<'_>, state: &mut Value) -> Outcome<(u64, Value)> {
    let request = &c.message["request"];
    let file_id = text(&request["runtimeFileSetId"]);
    let owned = state["fileSets"]
        .get(file_id)
        .filter(|item| item["windowId"] == c.window_id)
        .ok_or("not-found")?;
    let selection = &owned["fileSet"];
    let total = selection["totalBytes"].as_u64().unwrap_or_default();
    let mode = write::visibility(request, "public")?;
    let root_hash = if selection["displayName"] == "distros" {
        let seeded = INITIAL["hashtree"]["roots"]
            .as_object()
            .expect("seeded roots")
            .values()
            .next()
            .expect("distros");
        text(&seeded["cid"]["hash"]).to_owned()
    } else {
        selection["files"][0]["cid"]["hash"]
            .as_str()
            .map_or_else(|| mock_hex(&format!("import:{file_id}"), 64), String::from)
    };
    let cid = write::make_cid(&root_hash, mode)?;
    let mut outcome = json!({"cid":cid});
    let target = &request["publish"];
    if !text(&target["treeName"]).is_empty() && signed_in(c) {
        let visibility = write::visibility(target, mode)?;
        let publication = write::publish(c, state, target, &cid, visibility)?;
        outcome["ref"] = publication["ref"].clone();
    }
    if request["pin"] == true {
        pin_at(c, state, &cid, total);
    }
    Ok((total, outcome))
}

fn export(c: &MockRouteContext<'_>, state: &mut Value) -> Outcome<(u64, Value)> {
    let reference = text(&c.message["request"]["ref"]);
    let located = read::locate(c, state, reference)?;
    let files = if located.node["type"] == "dir" {
        read::list_entries(state, located.node, true, 4096)
    } else {
        vec![read::entry(located.node, &located.path, None)]
    };
    if files.len() > 4096 {
        return Err("too-large");
    }
    let name = text(&located.node["name"]).to_owned();
    let root = located.root;
    let selection = file_set(state, files, &name);
    remember(state, c.window_id, &selection);
    let total = selection["totalBytes"]
        .as_u64()
        .expect("file selection size");
    Ok((
        total,
        json!({"runtimeFileSetId":selection["runtimeFileSetId"],"cid":root["cid"],"ref":reference}),
    ))
}

pub(super) fn start(c: &MockRouteContext<'_>, state: &mut Value) -> Outcome {
    let jobs = state["jobs"].as_object().expect("Hashtree jobs");
    if jobs.values().filter(|job| active(job)).count() >= 128 {
        return Err("quota-exceeded");
    }
    let (kind, (total, outcome)) = if c.route == "hashtree.importFiles" {
        ("import", import(c, state)?)
    } else {
        ("export", export(c, state)?)
    };
    let n = increment(&mut state["counters"]["job"]);
    let id = format!("ht-{n}");
    let status = json!({"ok":true,"jobId":id,"kind":kind,"state":"queued","processedBytes":0,"totalBytes":total,"progress":0});
    let options = options(c);
    let steps = options["jobSteps"].as_u64().unwrap_or(2).clamp(1, 1024);
    state["jobs"][&id] =
        json!({"windowId":c.window_id,"status":status,"step":0,"steps":steps,"outcome":outcome});
    if let Some(delay) = options["autoAdvanceMs"].as_u64() {
        state["timers"][&id] = c
            .now_ms
            .saturating_add(c.latency_ms())
            .saturating_add(delay)
            .into();
    }
    Ok(json!({"ok":true,"jobId":id,"state":"queued"}))
}

fn active(job: &Value) -> bool {
    matches!(text(&job["status"]["state"]), "queued" | "running")
}

fn stop_timer(state: &mut Value, id: &str) {
    state["timers"]
        .as_object_mut()
        .expect("Hashtree job deadlines")
        .remove(id);
}

pub(super) fn status(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let id = text(&c.message["jobId"]);
    let Some(job) = state["jobs"]
        .get(id)
        .filter(|job| job["windowId"] == c.window_id)
    else {
        c.fail("job-not-found");
        return;
    };
    if c.route == "hashtree.cancel" && active(job) {
        stop_timer(state, id);
        state["jobs"][id]["status"]["state"] = "cancelled".into();
    }
    c.reply(json!({"status":state["jobs"][id]["status"]}));
}

fn step(engine: &mut Engine, id: &str, failure: Option<&str>) -> bool {
    let Some(job) = engine.data["jobs"].get_mut(id).filter(|job| active(job)) else {
        return false;
    };
    let message = if let Some(error) = failure {
        job["status"]["ok"] = false.into();
        job["status"]["state"] = "error".into();
        job["status"]["error"] = error.into();
        json!({"type":"hashtree.error","jobId":id,"error":error})
    } else {
        let current = increment(&mut job["step"]);
        let steps = job["steps"].as_u64().expect("Hashtree job steps");
        let total = job["status"]["totalBytes"]
            .as_u64()
            .expect("Hashtree transfer size");
        let processed = (u128::from(total) * u128::from(current) / u128::from(steps)) as u64;
        job["status"]["processedBytes"] = processed.into();
        let event = if current == steps {
            job["status"]["state"] = "complete".into();
            job["status"]["progress"] = 1.into();
            let outcome = job["outcome"]
                .as_object()
                .expect("Hashtree job outcome")
                .clone();
            job["status"]
                .as_object_mut()
                .expect("Hashtree job status")
                .extend(outcome);
            "hashtree.done"
        } else {
            job["status"]["state"] = "running".into();
            job["status"]["progress"] = (current as f64 / steps as f64).into();
            "hashtree.progress"
        };
        json!({"type":event,"jobId":id,"status":job["status"]})
    };
    engine.mailbox.push(text(&job["windowId"]), message);
    if !active(job) {
        stop_timer(&mut engine.data, id);
    }
    true
}

fn sequence(id: &str) -> u64 {
    id.trim_start_matches("ht-")
        .parse()
        .expect("issued Hashtree job")
}

pub(crate) fn advance_clock(engine: &mut Engine, _before_ms: u64) {
    let Some(interval) = engine
        .options
        .overrides
        .get("hashtree")
        .and_then(|v| v["autoAdvanceMs"].as_u64())
    else {
        return;
    };
    while let Some((due, _, id)) = engine.data["timers"]
        .as_object()
        .expect("Hashtree job deadlines")
        .iter()
        .map(|(id, due)| {
            (
                due.as_u64().expect("job deadline"),
                sequence(id),
                id.clone(),
            )
        })
        .filter(|(due, _, _)| *due <= engine.now_ms)
        .min()
    {
        engine.data["timers"][&id] = due.saturating_add(interval).into();
        step(engine, &id, None);
    }
}

pub(crate) fn destroy(state: &mut Value, window: &str) {
    for field in ["jobs", "fileSets"] {
        state[field]
            .as_object_mut()
            .expect("window-owned Hashtree data")
            .retain(|_, entry| entry["windowId"] != window);
    }
    state["pins"]
        .as_object_mut()
        .expect("Hashtree pins")
        .remove(window);
    let mut timers = state["timers"].take();
    timers
        .as_object_mut()
        .expect("Hashtree job deadlines")
        .retain(|id, _| state["jobs"].get(id).is_some());
    state["timers"] = timers;
}

impl MockService {
    /// Advance one import or export by one step, or all pending jobs in creation order.
    ///
    /// ```
    /// use kehto_mocks::{create_mock_hashtree_service,linux_distros};
    /// use serde_json::json;
    /// let service = create_mock_hashtree_service(Default::default());
    /// let request = json!({"type":"hashtree.exportFiles","id":"e",
    ///     "request":{"ref":linux_distros()[0]["sha256"]}});
    /// let ack = service.dispatch("client",&request);
    /// assert!(service.advance_job(ack[0]["ack"]["jobId"].as_str()));
    /// assert!(service.advance_job(None));
    /// assert!(!service.advance_job(None));
    /// ```
    pub fn advance_job(&self, job_id: Option<&str>) -> bool {
        if self.domain() != "hashtree" {
            return false;
        }
        let mut engine = self.mock.lock();
        if let Some(id) = job_id {
            return step(&mut engine, id, None);
        }
        let mut ids = engine.data["jobs"]
            .as_object()
            .expect("Hashtree jobs")
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        ids.sort_unstable_by_key(|id| sequence(id));
        let mut advanced = false;
        for id in ids {
            advanced |= step(&mut engine, &id, None);
        }
        advanced
    }

    /// Fail one active Hashtree job and push `hashtree.error` to its owner.
    /// Omitting an error uses the web mock's `store-failed` code.
    pub fn fail_job(&self, job_id: &str, error: Option<&str>) -> bool {
        self.domain() == "hashtree"
            && step(
                &mut self.mock.lock(),
                job_id,
                Some(error.unwrap_or("store-failed")),
            )
    }
}
