//! NAP-POW #39 d85b4252f26f. Simulated counters and event fixtures.
//! The queue is FIFO. No worker, signer, or network operation runs.

use super::{config, fields, number, uint};
use crate::{
    FIXTURES, MockRouteContext,
    handler::{Engine, Mailbox},
    mock_event_id, mock_signature,
    store::{items, strings, text},
};
use serde_json::{Value, json};

/// Count the leading zero bits of a hex identifier, stopping at an invalid digit.
///
/// ```
/// assert_eq!(kehto_mocks::leading_zero_bits("000007ab"), 21);
/// ```
pub fn leading_zero_bits(hex: &str) -> u32 {
    let mut count = 0u32;
    for digit in hex.chars().map_while(|c| c.to_digit(16)) {
        count = count.saturating_add(digit.leading_zeros() - 28);
        if digit != 0 {
            break;
        }
    }
    count
}

// The generated identifier is a fixture with the advertised prefix. It is
// independent of the serialized event and cannot prove real work.
fn fixture_id(label: &str, target: u64) -> String {
    let mut id = mock_event_id(label);
    let whole = (target / 4) as usize;
    let bits = target % 4;
    id.replace_range(..whole, &"0".repeat(whole));
    if bits != 0 {
        let nibble = (id.as_bytes()[whole] as char)
            .to_digit(16)
            .expect("mock event id is hexadecimal");
        let digit = nibble & ((1 << (4 - bits)) - 1);
        id.replace_range(whole..=whole, &format!("{digit:x}"));
    }
    id
}

struct Settings {
    max_concurrent: usize,
    max_target: u64,
    max_workers: u64,
    hashes_per_worker: u64,
    step_ms: u64,
    bits_per_step: u64,
    deny_publish: bool,
}

impl Settings {
    fn new(options: &Value) -> Self {
        Self {
            max_concurrent: options["maxConcurrent"].as_u64().unwrap_or(1) as usize,
            max_target: options["maxTarget"].as_u64().unwrap_or(32).min(256),
            max_workers: options["maxWorkers"].as_u64().unwrap_or(4).max(1),
            hashes_per_worker: options["hashesPerWorker"].as_u64().unwrap_or(250_000),
            step_ms: options["stepMs"].as_u64().unwrap_or(1000).max(1),
            bits_per_step: options["bitsPerStep"].as_u64().unwrap_or(6),
            deny_publish: options["denyPublish"] == true,
        }
    }

    fn rate(&self, job: &Value) -> f64 {
        if job["state"] != "mining" {
            return 0.;
        }
        uint(&job["workers"]) as f64 * self.hashes_per_worker as f64 * 1000. / self.step_ms as f64
    }

    fn progress(&self, job: &Value) -> Value {
        let mut progress = fields(
            job,
            &[
                "jobId",
                "target",
                "state",
                "bestPow",
                "bestNonce",
                "hashes",
                "elapsedMs",
            ],
        );
        let workers = uint(&job["workers"]);
        let rate = self.rate(job);
        progress["hashRate"] = number(rate);
        progress["workers"] = (0..workers)
            .map(|id| {
                json!({
                    "workerId":id,"bestPow":uint(&job["bestPow"]).saturating_sub(id),
                    "hashes":uint(&job["hashes"])/workers, "hashRate":number(rate/workers as f64)
                })
            })
            .collect();
        progress
    }

    fn hashrate(&self, state: &Value, window: &str) -> Value {
        let mut rate = 0.;
        let mut by_job = Vec::new();
        let mut per_worker = Vec::new();
        for job in visible(state, window).filter(|job| job["state"] == "mining") {
            let workers = uint(&job["workers"]);
            let job_rate = self.rate(job);
            rate += job_rate;
            by_job.push(json!({"jobId":job["jobId"],"hashRate":number(job_rate)}));
            for id in 0..workers {
                per_worker.push(json!({"workerId":id,"hashRate":number(job_rate/workers as f64)}));
            }
        }
        json!({"hashRate":number(rate),"workers":per_worker.len(),"perWorker":per_worker,"byJob":by_job})
    }

    fn queue(&self, state: &Value, window: &str) -> Value {
        visible(state, window)
            .map(|job| {
                let mut row = fields(
                    job,
                    &["jobId", "target", "state", "priority", "bestPow", "mode"],
                );
                row["hashRate"] = number(self.rate(job));
                row["kind"] = job["template"]["kind"].clone();
                position(state, job, &mut row);
                row
            })
            .collect()
    }
}

fn terminal(job: &Value) -> bool {
    matches!(text(&job["state"]), "done" | "cancelled" | "error")
}

fn visible<'a>(state: &'a Value, window: &'a str) -> impl Iterator<Item = &'a Value> {
    strings(&state["order"])
        .map(|id| &state["jobs"][id])
        .filter(move |job| job["windowId"] == window && !terminal(job))
}

fn position(state: &Value, job: &Value, fields: &mut Value) {
    if job["state"] == "queued" {
        fields["position"] = json!(
            strings(&state["order"])
                .filter(|id| state["jobs"][id]["state"] == "queued")
                .position(|id| job["jobId"] == id)
        );
    }
}

fn begin(job: &mut Value, now: u64) {
    job["state"] = json!("mining");
    if job["committedCreatedAt"].is_null() {
        job["committedCreatedAt"] =
            json!(job["template"]["created_at"].as_u64().unwrap_or(now / 1000));
    }
}

fn transition(mailbox: &Mailbox, state: &mut Value, id: &str, next: &str, now: u64) {
    let job = &mut state["jobs"][id];
    if next == "mining" {
        begin(job, now);
    } else {
        job["state"] = json!(next);
    }
    let mut msg = json!({"type":"pow.state","jobId":id,"state":next});
    let job = &state["jobs"][id];
    position(state, job, &mut msg);
    mailbox.push(text(&job["windowId"]), msg);
}

fn active_count(state: &Value) -> usize {
    strings(&state["order"])
        .filter(|id| state["jobs"][id]["state"] == "mining")
        .count()
}

pub(super) fn active(state: &Value) -> bool {
    active_count(state) > 0
}

fn schedule(settings: &Settings, mailbox: &Mailbox, state: &mut Value, now: u64) {
    if state["minerPaused"] == true {
        return;
    }
    let slots = settings.max_concurrent.saturating_sub(active_count(state));
    let jobs = strings(&state["order"])
        .filter(|id| state["jobs"][id]["state"] == "queued")
        .take(slots)
        .map(String::from)
        .collect::<Vec<_>>();
    for id in jobs {
        transition(mailbox, state, &id, "mining", now);
    }
}

fn validate(message: &Value, state: &Value, settings: &Settings) -> Result<(), &'static str> {
    let id = text(&message["jobId"]);
    let template = &message["template"];
    if id.is_empty() {
        return Err("invalid template");
    }
    if state["jobs"].get(id).is_some() {
        return Err("duplicate jobId");
    }
    if !template["kind"].is_u64()
        || !template["content"].is_string()
        || template.get("tags").is_some_and(|tags| !tags.is_array())
        || template
            .get("created_at")
            .is_some_and(|time| !time.is_u64())
    {
        return Err("invalid template");
    }
    if message["target"]
        .as_u64()
        .is_none_or(|n| n > settings.max_target)
    {
        return Err("invalid target");
    }
    Ok(())
}

fn submit(c: &mut MockRouteContext<'_>, state: &mut Value, settings: &Settings) {
    let message = c.message;
    let mut reply = fields(message, &["jobId"]);
    if let Err(error) = validate(message, state, settings) {
        reply["accepted"] = json!(false);
        reply["error"] = json!(error);
        return c.reply(reply);
    }
    let id = text(&message["jobId"]);
    let opts = &message["options"];
    let mut job = fields(message, &["jobId", "template", "target"]);
    job["windowId"] = json!(c.window_id);
    job["mode"] = json!(&c.route[4..]);
    job["priority"] = if opts["priority"].is_number() {
        opts["priority"].clone()
    } else {
        json!(0)
    };
    job["workers"] = json!(uint(&opts["workers"]).clamp(1, settings.max_workers));
    if opts["timeoutMs"].is_u64() {
        job["timeoutMs"] = opts["timeoutMs"].clone();
    }
    for key in ["bestPow", "hashes", "elapsedMs"] {
        job[key] = json!(0);
    }
    job["state"] = json!("queued");
    if state["minerPaused"] != true && active_count(state) < settings.max_concurrent {
        begin(&mut job, c.now_ms);
    }
    state["order"]
        .as_array_mut()
        .expect("submission order")
        .push(json!(id));
    reply["accepted"] = json!(true);
    reply["state"] = job["state"].clone();
    state["jobs"][id] = job;
    position(state, &state["jobs"][id], &mut reply);
    c.reply(reply);
}

fn completion(job: &mut Value, settings: &Settings) -> Value {
    let id = text(&job["jobId"]);
    let nonce = text(&job["bestNonce"]);
    let target = uint(&job["target"]);
    let label = format!("pow:{id}:{nonce}");
    let publish = job["mode"] == "mineAndPublish";
    let denied = publish && settings.deny_publish;
    let user = &FIXTURES["MOCK_ACCOUNTS"][0];
    let mut tags = items(&job["template"]["tags"])
        .iter()
        .filter(|tag| tag[0] != "nonce")
        .cloned()
        .collect::<Vec<_>>();
    tags.push(json!(["nonce", nonce, target.to_string()]));
    let mut event = json!({"id":fixture_id(&label,target),"pubkey":user["pubkey"],
        "created_at":job["committedCreatedAt"],"kind":job["template"]["kind"],
        "tags":tags,"content":job["template"]["content"]});
    if publish {
        event["sig"] = json!(mock_signature(&label));
    }
    let mut result = json!({"jobId":id,"ok":!denied,"event":event,"pow":target,"nonce":nonce,"hashes":job["hashes"],"elapsedMs":job["elapsedMs"]});
    if denied {
        result["error"] = json!("publish denied");
    } else if publish {
        let mut relays = json!({});
        for url in strings(&user["writeRelays"]) {
            relays[url] = json!(true);
        }
        result["published"] = json!({"eventId":event["id"],"relays":relays});
    }
    job["event"] = event;
    result
}

fn finish(
    settings: &Settings,
    mailbox: &Mailbox,
    state: &mut Value,
    id: &str,
    error: Option<&str>,
    now: u64,
) {
    let next = match error {
        None => "done",
        Some("cancelled") => "cancelled",
        Some(_) => "error",
    };
    transition(mailbox, state, id, next, now);
    let job = &mut state["jobs"][id];
    let msg = if let Some(error) = error {
        json!({"type":"pow.error","jobId":id,"error":error})
    } else {
        json!({"type":"pow.done","jobId":id,"result":completion(job,settings)})
    };
    mailbox.push(text(&job["windowId"]), msg);
    schedule(settings, mailbox, state, now);
}

fn step(engine: &mut Engine, settings: &Settings, id: &str) -> bool {
    let state = &mut engine.data;
    let job = &mut state["jobs"][id];
    let elapsed = uint(&job["elapsedMs"]).saturating_add(settings.step_ms);
    let hashes = uint(&job["hashes"])
        .saturating_add(uint(&job["workers"]).saturating_mul(settings.hashes_per_worker));
    let target = uint(&job["target"]);
    let best = uint(&job["bestPow"])
        .saturating_add(settings.bits_per_step)
        .min(target);
    job["elapsedMs"] = json!(elapsed);
    job["hashes"] = json!(hashes);
    job["bestPow"] = json!(best);
    job["bestNonce"] =
        json!((hashes - engine.rng.int(settings.hashes_per_worker as usize) as u64).to_string());
    let timeout = best < target
        && job["timeoutMs"]
            .as_u64()
            .is_some_and(|limit| elapsed > limit);
    if !timeout {
        engine.mailbox.push(
            text(&job["windowId"]),
            json!({"type":"pow.progress","jobId":id,"progress":settings.progress(job)}),
        );
    }
    if timeout || best == target {
        finish(
            settings,
            &engine.mailbox,
            state,
            id,
            timeout.then_some("timeout"),
            engine.now_ms,
        );
        return true;
    }
    false
}

pub(super) fn advance(engine: &mut Engine, steps: u32) -> Vec<String> {
    let settings = Settings::new(config(&engine.options, "pow"));
    let mut finished = vec![];
    for _ in 0..steps {
        // A newly promoted job gets its first step on the following tick.
        let jobs = strings(&engine.data["order"])
            .filter(|id| engine.data["jobs"][id]["state"] == "mining")
            .map(String::from)
            .collect::<Vec<_>>();
        if jobs.is_empty() {
            break;
        }
        finished.extend(jobs.into_iter().filter(|id| step(engine, &settings, id)));
    }
    finished
}

fn toggle(c: &mut MockRouteContext<'_>, state: &mut Value, settings: &Settings) {
    let pause = c.route == "pow.pause";
    state["minerPaused"] = json!(pause);
    let (from, next) = if pause {
        ("mining", "paused")
    } else {
        ("paused", "queued")
    };
    for id in items(&state["order"]).to_vec() {
        if state["jobs"][text(&id)]["state"] == from {
            transition(c.mailbox, state, text(&id), next, c.now_ms);
        }
    }
    if !pause {
        schedule(settings, c.mailbox, state, c.now_ms);
    }
    c.reply(json!({}));
}

fn control(c: &mut MockRouteContext<'_>, state: &mut Value, settings: &Settings) {
    let mut reply = fields(c.message, &["jobId"]);
    let id = text(&c.message["jobId"]);
    let job = &state["jobs"][id];
    let cancel = c.route == "pow.cancel";
    if job["windowId"] != c.window_id {
        if c.route == "pow.job" {
            return c.fail("unknown jobId");
        }
        if cancel {
            reply["cancelled"] = json!(false);
        }
        reply["error"] = json!("unknown jobId");
    } else if c.route == "pow.job" {
        return c.reply(json!({"progress":settings.progress(job)}));
    } else if cancel {
        let running = !terminal(job);
        reply["cancelled"] = json!(running);
        if running {
            finish(settings, c.mailbox, state, id, Some("cancelled"), c.now_ms);
        }
    } else {
        match (c.route, text(&job["state"])) {
            ("pow.pause", "mining" | "queued") => {
                transition(c.mailbox, state, id, "paused", c.now_ms)
            }
            ("pow.resume", "paused") => transition(c.mailbox, state, id, "queued", c.now_ms),
            _ => {}
        }
        schedule(settings, c.mailbox, state, c.now_ms);
    }
    c.reply(reply);
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let settings = Settings::new(config(c.options, "pow"));
    match c.route {
        "pow.mine" | "pow.mineAndPublish" => submit(c, state, &settings),
        "pow.queue" => c.reply(json!({"jobs":settings.queue(state,c.window_id)})),
        "pow.hashrate" => c.reply(json!({"hashrate":settings.hashrate(state,c.window_id)})),
        "pow.pause" | "pow.resume" if c.message.get("jobId").is_none() => {
            toggle(c, state, &settings)
        }
        _ => control(c, state, &settings),
    }
}

pub(super) fn destroy(engine: &mut Engine, window: &str) {
    let state = &mut engine.data;
    state["jobs"]
        .as_object_mut()
        .expect("pow jobs")
        .retain(|_, job| job["windowId"] != window);
    state["order"] = strings(&state["order"])
        .filter(|id| state["jobs"].get(id).is_some())
        .map(|id| json!(id))
        .collect();
    schedule(
        &Settings::new(config(&engine.options, "pow")),
        &engine.mailbox,
        state,
        engine.now_ms,
    );
}
