//! NAP-UPLOAD, napplet/naps PR 33 at f5cc981e. These URLs and hashes identify
//! synthetic fixtures only. No server, signing key or upload backend is involved.

use super::{
    config, extension_for_mime, max_bytes, mime_for_file_name, payload, placeholder_sha256,
};
use crate::{
    FIXTURES, MockRouteContext, MockService,
    domains::increment,
    handler::Engine,
    store::{items, strings, text},
};
use serde_json::{Value, json};

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let opts = config(c.options, "upload");
    let rails = opts
        .get("rails")
        .unwrap_or(&FIXTURES["DEFAULT_UPLOAD_RAILS"]);
    let reply = match c.route {
        "upload.info" => {
            let mut info = json!({"rails": rails, "maxBytes": max_bytes(opts)});
            if let Some(types) = opts.get("mimeTypes") {
                info["mimeTypes"] = types.clone();
            }
            Ok(json!({"info":info}))
        }
        "upload.status" => status(state, c.window_id, &c.message["uploadId"]),
        _ => start(c, state, opts, rails),
    };
    match reply {
        Ok(fields) => c.reply(fields),
        Err(error) => c.fail(error),
    }
}

// A missing upload has no rail, progress, or timestamp to describe. As in
// kehto/web#518 the error is the sole payload in this draft's failure reply.
fn status(state: &Value, window: &str, id: &Value) -> Result<Value, &'static str> {
    let id = id
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("invalid uploadId")?;
    let record = &state["uploads"][id];
    if record["windowId"] != window {
        return Err("unknown upload");
    }
    Ok(json!({"status":record["status"]}))
}

fn start(
    c: &MockRouteContext<'_>,
    state: &mut Value,
    opts: &Value,
    rails: &Value,
) -> Result<Value, &'static str> {
    let request = &c.message["request"];
    if request["data"].is_null() {
        return Err("invalid request");
    }
    let rail = request["rail"]
        .as_str()
        .or_else(|| opts["defaultRail"].as_str())
        .unwrap_or("blossom");
    if !items(rails)
        .iter()
        .any(|r| r["enabled"] == true && r["rail"] == rail)
    {
        return Err("unsupported rail");
    }
    let data = payload(&request["data"]).ok_or("invalid request")?;
    if data.len() as u64 > max_bytes(opts) {
        return Err("file too large");
    }
    let name = text(&request["filename"]);
    let mime = request["mimeType"]
        .as_str()
        .unwrap_or_else(|| mime_for_file_name(name));
    if opts["mimeTypes"].is_array() && !strings(&opts["mimeTypes"]).any(|t| t == mime) {
        return Err("unsupported media type");
    }
    let id = format!("upload-{}", state["nextId"]);
    increment(&mut state["nextId"]);
    let steps = opts["progressSteps"].as_u64().unwrap_or(3).max(1);
    let mut result = completed(&id, rail, &data, mime, name);
    let mut done = result.clone();
    done["bytesSent"] = json!(data.len());
    done["bytesTotal"] = json!(data.len());
    done["updatedAt"] = json!(c.now_ms);
    let staged = opts["staged"].as_bool().unwrap_or(c.latency_ms() > 0);
    let status = if staged {
        result = json!({"ok":true,"uploadId":id,"status":"uploading","rail":rail});
        if let Some(delay) = opts["autoAdvanceMs"].as_u64() {
            state["timers"][&id] = json!(c.now_ms.saturating_add(delay));
        }
        json!({"ok":true,"uploadId":id,"status":"uploading","rail":rail,
            "bytesSent":0,"bytesTotal":data.len(),"updatedAt":c.now_ms})
    } else {
        done.clone()
    };
    state["uploads"][&id] = json!({"windowId":c.window_id,"uploadId":id,"status":status,
        "completed":done,"step":if staged {0} else {steps},"steps":steps});
    Ok(json!({"result":result}))
}

fn completed(id: &str, rail: &str, data: &[u8], mime: &str, name: &str) -> Value {
    let hash = placeholder_sha256(data);
    let extension = name
        .rfind('.')
        .map(|i| &name[i..])
        .filter(|ext| ext[1..].bytes().all(|b| b.is_ascii_alphanumeric()))
        .unwrap_or_else(|| extension_for_mime(mime));
    let servers = &crate::domains::INITIAL["blossom"]["serverList"];
    let host = if rail == "nip96" { "files" } else { rail };
    let origin = text(&servers[0]).replacen("blossom.", &format!("{host}."), 1);
    let url = format!("{origin}/{hash}{extension}");
    let mut tags = vec![
        json!(["url", url]),
        json!(["m", mime]),
        json!(["x", hash]),
        json!(["ox", hash]),
        json!(["size", data.len().to_string()]),
    ];
    let mut result = json!({"ok":true,"uploadId":id,"status":"complete","rail":rail,
        "url":url,"sha256":hash,"originalSha256":hash,"size":data.len(),"mimeType":mime});
    if rail == "blossom" {
        let fallback = text(&servers[1]);
        result["fallbackUrls"] = json!([format!("{fallback}/{hash}{extension}")]);
    }
    if mime.starts_with("image/") {
        result["dimensions"] = json!({"width":1280,"height":720});
        result["blurhash"] = FIXTURES["MOCK_BLURHASH"].clone();
        tags.push(json!(["dim", "1280x720"]));
    }
    result["nip94"] = Value::Array(tags);
    result
}

fn step(engine: &mut Engine, id: &str, now: u64, error: Option<&str>) -> bool {
    let Some(record) = engine.data["uploads"].get_mut(id) else {
        return false;
    };
    if record["status"]["status"] != "uploading" {
        return false;
    }
    let steps = record["steps"].as_u64().expect("upload step count");
    let last = increment(&mut record["step"]) == steps;
    if let Some(reason) = error {
        record["step"] = json!(steps);
        record["status"]["ok"] = json!(false);
        record["status"]["status"] = json!("failed");
        record["status"]["error"] = json!(reason);
    } else if last {
        record["status"] = record["completed"].clone();
    } else {
        let total = u128::from(
            record["status"]["bytesTotal"]
                .as_u64()
                .expect("upload size"),
        );
        let step = u128::from(record["step"].as_u64().expect("upload step"));
        record["status"]["bytesSent"] = json!((total * step).div_ceil(u128::from(steps)) as u64);
    }
    record["status"]["updatedAt"] = json!(now);
    engine.mailbox.push(
        text(&record["windowId"]),
        json!({"type":"upload.status.changed","status":record["status"]}),
    );
    if error.is_some() || last {
        engine.data["timers"]
            .as_object_mut()
            .expect("upload timers")
            .remove(id);
    }
    true
}

fn id_order(id: &str) -> u64 {
    id.trim_start_matches("upload-")
        .parse()
        .expect("service-issued upload id")
}

pub(super) fn advance_clock(engine: &mut Engine) {
    let Some(delay) = config(&engine.options, "upload")["autoAdvanceMs"].as_u64() else {
        return;
    };
    // Only one deadline per active upload. A manual step keeps the original timer.
    while let Some((due, _, id)) = engine.data["timers"]
        .as_object()
        .expect("upload timers")
        .iter()
        .map(|(id, due)| (due.as_u64().expect("timer deadline"), id_order(id), id))
        .filter(|(due, _, _)| *due <= engine.now_ms)
        .min()
    {
        let id = id.clone();
        step(engine, &id, due, None);
        if let Some(timer) = engine.data["timers"].get_mut(&id) {
            *timer = json!(due.saturating_add(delay));
        }
    }
}

pub(super) fn destroy(state: &mut Value, window: &str) {
    let mut removed = Vec::new();
    state["uploads"]
        .as_object_mut()
        .expect("upload table")
        .retain(|id, record| {
            let owned = record["windowId"] == window;
            if owned {
                removed.push(id.clone());
            }
            !owned
        });
    for id in removed {
        state["timers"]
            .as_object_mut()
            .expect("timer table")
            .remove(&id);
    }
}

impl MockService {
    /// Advance one staged upload, or all active uploads in creation order.
    ///
    /// ```
    /// use kehto_mocks::{MockOptions, create_mock_upload_service};
    /// use serde_json::json;
    /// let options = MockOptions::default().with_override("upload", json!({"staged":true}));
    /// let upload = create_mock_upload_service(options);
    /// upload.dispatch("a", &json!({"type":"upload.upload","id":"1","request":{"data":[1,2]}}));
    /// assert!(upload.advance_upload(Some("upload-1")));
    /// ```
    pub fn advance_upload(&self, upload_id: Option<&str>) -> bool {
        if self.domain() != "upload" {
            return false;
        }
        let mut engine = self.mock.lock();
        let now = engine.now_ms;
        if let Some(id) = upload_id {
            return step(&mut engine, id, now, None);
        }
        let mut ids: Vec<_> = engine.data["uploads"]
            .as_object()
            .expect("upload table")
            .keys()
            .cloned()
            .collect();
        ids.sort_by_key(|s| id_order(s));
        let mut advanced = false;
        for id in ids {
            advanced |= step(&mut engine, &id, now, None);
        }
        advanced
    }

    /// Fail an active upload once and send its terminal status only to its owner.
    pub fn fail_upload(&self, upload_id: &str, reason: Option<&str>) -> bool {
        if self.domain() != "upload" {
            return false;
        }
        let mut engine = self.mock.lock();
        let now = engine.now_ms;
        step(
            &mut engine,
            upload_id,
            now,
            Some(reason.unwrap_or("upload failed")),
        )
    }
}
