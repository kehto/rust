use super::{
    DEFAULT_TRACKER, caps, error, next, owner, parse_torrent_source, status::running, transition,
    uint,
};
use crate::{
    MockRouteContext, SeededRng,
    domains::increment,
    linux_distros,
    store::{items, strings, text},
};
use serde_json::{Value, json};

pub(super) fn pick(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let catalog = linux_distros();
    let index = next(&mut state["nextPick"]) as usize % catalog.len();
    let image = &catalog[index];
    let id = format!("fs-{}", next(&mut state["nextFileSet"]));
    state["fileSets"][&id] = json!({"windowId":c.window_id,"image":image});
    let display = format!("{} {}", text(&image["distro"]), text(&image["version"]));
    let file = json!({"path":image["fileName"],"size":image["sizeBytes"]});
    c.reply(
        json!({"result":{"ok":true,"fileSet":{"runtimeFileSetId":id,"files":[file],
        "totalBytes":image["sizeBytes"],"displayName":display}}}),
    );
}

fn peers(image: &Value, rng: &mut SeededRng) -> Vec<Value> {
    let mut pool = linux_distros()
        .iter()
        .map(|d| d["sharedBy"].clone())
        .filter(|name| name != &image["sharedBy"])
        .collect::<Vec<_>>();
    let mut names = Vec::new();
    if image.is_object() {
        names.push(image["sharedBy"].clone());
    }
    while names.len() < 3 {
        names.push(pool.remove(rng.int(pool.len())));
    }
    names
}

fn string_list(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|values| values.iter().all(Value::is_string))
}

fn options(opts: &Value) -> Result<(&str, &str, &str), &'static str> {
    let mode = opts.get("mode").map_or("download", text);
    let transport = opts.get("transport").map_or("auto", text);
    let retention = opts.get("retention").map_or("session", text);
    if !strings(&caps()["modes"]).any(|s| s == mode) {
        return Err("unsupported-mode");
    }
    if !strings(&caps()["transports"]).any(|s| s == transport) {
        return Err("unsupported-transport");
    }
    if !strings(&caps()["retentions"]).any(|s| s == retention)
        || opts
            .get("seedAfterComplete")
            .is_some_and(|v| v != (mode != "download"))
    {
        return Err("invalid-request");
    }
    Ok((mode, transport, retention))
}

fn settings(opts: &Value, image: &Value, seed: bool) -> Value {
    let mut result = json!({"revision":0,"seedAfterComplete":seed,
        "downloadLimitBytesPerSecond":uint(&opts["downloadLimitBytesPerSecond"]),
        "uploadLimitBytesPerSecond":uint(&opts["uploadLimitBytesPerSecond"]),
        "trackers":[DEFAULT_TRACKER],"webSeeds":items(&image["mirrors"]),"endpointsRedacted":false});
    for field in ["trackers", "webSeeds"] {
        if string_list(&opts[field]) {
            result[field] = opts[field].clone();
        }
    }
    result
}

fn source_image(
    c: &MockRouteContext<'_>,
    state: &Value,
    source: &Value,
    mode: &str,
) -> Result<Value, &'static str> {
    let Some(id) = source["runtimeFileSetId"].as_str() else {
        return Ok(source["image"].clone());
    };
    let set = &state["fileSets"][id];
    if set["windowId"] != c.window_id {
        return Err("source-unavailable");
    }
    if mode == "download" {
        return Err("unsupported-mode");
    }
    if let Some(format) = c.message["request"]["options"].get("createFormat")
        && !items(&caps()["createFormats"]).contains(format)
    {
        return Err("unsupported-format");
    }
    Ok(set["image"].clone())
}

fn admit(c: &mut MockRouteContext<'_>, state: &mut Value) -> Result<Value, &'static str> {
    let request = &c.message["request"];
    if !request.is_object() {
        return Err("invalid-request");
    }
    let source = parse_torrent_source(&request["source"], linux_distros());
    if source["ok"] != true {
        return Ok(source);
    }
    let opts = &request["options"];
    let (mode, transport, retention) = options(opts)?;
    let image = source_image(c, state, &source, mode)?;
    let id = request["jobId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| format!("tor-{}", next(&mut state["nextJob"])));
    if state["jobs"].get(&id).is_some() || state["retired"].get(&id).is_some() {
        return Err("job-conflict");
    }
    let principal = owner(c);
    let active = state["jobs"]
        .as_object()
        .expect("torrent jobs")
        .values()
        .filter(|job| job["owner"] == principal && running(job))
        .count();
    if active as u64 >= uint(&caps()["maxActiveJobs"]) {
        return Err("quota-exceeded");
    }
    let seed = source["sourceType"] == "runtime-file-set";
    let mut job = json!({
        "jobId":id,"windowId":c.window_id,"owner":principal,"mode":mode,"seedOrigin":seed,
        "transport":if transport=="auto"{"bittorrent"}else{transport},
        "state":if seed{"seeding"}else{"metadata"},"retention":retention,
        "metadataKnown":seed,"downloadedBytes":if seed{uint(&image["sizeBytes"])}else{0},
        "uploadedBytes":0,"settings":settings(opts,&image,mode!="download"),
        "fileSelected":true,"priority":0,"peerNames":peers(&image,c.rng)
    });
    if image.is_object() {
        job["image"] = image;
    }
    if source["claimedV1"].is_string() {
        job["claimedV1"] = source["claimedV1"].clone();
    }
    if opts["storage"].is_string() {
        job["storage"] = opts["storage"].clone();
    }
    if let Some(selection) = opts.get("fileSelection") {
        select(&mut job, selection)?;
    }
    if opts["startPaused"] == true {
        job["resumeState"] = job["state"].clone();
        job["state"] = json!("paused");
    }
    let ack = json!({"ok":true,"jobId":id,"state":job["state"]});
    let mut order = items(&state["jobOrder"]).to_vec();
    order.push(json!(id));
    state["jobOrder"] = json!(order);
    state["jobs"][id] = job;
    Ok(ack)
}

pub(super) fn add(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let ack = admit(c, state).unwrap_or_else(error);
    c.reply(json!({"ack":ack}));
}

pub(super) fn select(job: &mut Value, selection: &Value) -> Result<(), &'static str> {
    if job["seedOrigin"] == true {
        return Err("unsupported-state");
    }
    if !selection.is_object() {
        return Err("invalid-request");
    }
    let indexes = selection.get("indexes");
    let paths = selection.get("paths");
    if indexes.is_some_and(|v| !v.is_array() || items(v).iter().any(|i| i != 0))
        || paths.is_some_and(|v| {
            !string_list(v) || items(v).iter().any(|p| *p != job["image"]["fileName"])
        })
    {
        return Err("invalid-request");
    }
    if indexes.is_some() || paths.is_some() {
        job["fileSelected"] = json!(
            !items(&selection["indexes"]).is_empty() || !items(&selection["paths"]).is_empty()
        );
    }
    if selection["priority"].is_number() {
        job["priority"] = selection["priority"].clone();
    }
    Ok(())
}

fn validate_patch(request: &Value) -> Result<(), &'static str> {
    let patch = request["patch"]
        .as_object()
        .filter(|p| !p.is_empty() && request["expectedRevision"].is_u64())
        .ok_or("invalid-request")?;
    if patch
        .keys()
        .any(|key| !strings(&caps()["mutableSettings"]).any(|allowed| allowed == key))
    {
        return Err("unsupported-setting");
    }
    for (field, v) in patch {
        let valid = match field.as_str() {
            "trackers" | "webSeeds" => string_list(v),
            "seedAfterComplete" => v.is_boolean(),
            _ => v.is_u64(),
        };
        if !valid {
            return Err("invalid-request");
        }
    }
    Ok(())
}

pub(super) fn update(c: &MockRouteContext<'_>, job: &mut Value, progress: f64) -> Value {
    let request = &c.message["request"];
    if let Err(reason) = validate_patch(request) {
        return error(reason);
    }
    if request["expectedRevision"] != job["settings"]["revision"] {
        return json!({"ok":false,"error":"revision-conflict","settings":job["settings"]});
    }
    let patch = &request["patch"];
    let seeding = patch["seedAfterComplete"].as_bool();
    if seeding.is_some() && job["seedOrigin"] == true {
        return error("unsupported-state");
    }
    let mut updated = job["settings"].clone();
    for (field, v) in patch.as_object().expect("validated patch") {
        updated[field] = v.clone();
    }
    if updated != job["settings"] {
        increment(&mut updated["revision"]);
        job["settings"] = updated;
        if let Some(seed) = seeding {
            job["mode"] = json!(if seed {
                "download-and-seed"
            } else {
                "download"
            });
            match (seed, text(&job["state"])) {
                (true, "complete") => transition(c.mailbox, job, "seeding", progress),
                (false, "seeding") => transition(c.mailbox, job, "complete", progress),
                _ => {}
            }
        }
    }
    json!({"ok":true,"settings":job["settings"]})
}

pub(super) fn matches(job: &Value, filter: &Value) -> bool {
    [("states", "state"), ("modes", "mode")]
        .iter()
        .all(|(key, field)| !string_list(&filter[key]) || items(&filter[key]).contains(&job[field]))
}
