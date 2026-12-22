use super::{caps, error, next, uint};
use crate::{MockRouteContext, handler::Mailbox, mock_image_bytes_base64, store::text};
use serde_json::{Value, json};

fn serve(job: &Value, offset: u64, length: u64) -> Value {
    let image = &job["image"];
    let total = uint(&image["sizeBytes"]);
    let count = length.min(total - offset);
    json!({"ok":true,"offset":offset,"byteLength":count,"totalBytes":total,"eof":offset+count==total,
        "dataBase64":mock_image_bytes_base64(image,offset,count as usize)})
}

fn available(job: &Value, offset: u64, length: u64) -> bool {
    let size = uint(&job["image"]["sizeBytes"]);
    offset == size || offset + length.min(size - offset) <= uint(&job["downloadedBytes"])
}

fn key(window: &str, request_id: &str) -> String {
    // Wire IDs need only be unique within one authenticated endpoint.
    json!([window, request_id]).to_string()
}

fn start(
    c: &MockRouteContext<'_>,
    state: &mut Value,
    id: &str,
) -> Result<Option<Value>, &'static str> {
    let request = &c.message["request"];
    let job = &state["jobs"][id];
    let length = uint(&request["length"]);
    let offset = request["offset"].as_u64().ok_or("invalid-request")?;
    let wait = request
        .get("waitMs")
        .map_or(Some(0), Value::as_u64)
        .ok_or("invalid-request")?;
    if !request["fileIndex"].is_u64()
        || length == 0
        || length > uint(&caps()["maxReadBytes"])
        || wait > uint(&caps()["maxReadWaitMs"])
    {
        return Err("invalid-request");
    }
    if job["metadataKnown"] != true {
        return Err("metadata-unavailable");
    }
    if request["fileIndex"] != 0 {
        return Err("invalid-request");
    }
    if offset > uint(&job["image"]["sizeBytes"]) {
        return Err("invalid-range");
    }
    if job["fileSelected"] != true {
        return Err("file-not-selected");
    }
    if available(job, offset, length) {
        return Ok(Some(serve(job, offset, length)));
    }
    if wait == 0 || job["state"] == "paused" {
        return Err("not-ready");
    }
    let request_id = c.message["id"].as_str().ok_or("invalid-request")?;
    let pending = state["pendingReads"].as_object().expect("pending reads");
    let key = key(c.window_id, request_id);
    if pending.contains_key(&key) {
        return Ok(None);
    }
    if pending
        .values()
        .filter(|item| item["windowId"] == c.window_id)
        .count() as u64
        >= uint(&caps()["maxPendingReads"])
    {
        return Err("quota-exceeded");
    }
    let seq = next(&mut state["nextRead"]);
    state["pendingReads"][key] = json!({"requestId":request_id,"windowId":c.window_id,"jobId":id,
        "fileIndex":0,"offset":offset,"length":length,"waitMs":wait,"sequence":seq});
    Ok(None)
}

pub(super) fn read(c: &mut MockRouteContext<'_>, state: &mut Value, id: &str) {
    match start(c, state, id) {
        Ok(None) => {}
        Ok(Some(result)) => c.reply(json!({"result":result})),
        Err(reason) => c.reply(json!({"result":error(reason)})),
    }
}

fn complete(mailbox: &Mailbox, pending: &Value, result: Value) {
    mailbox.push(
        text(&pending["windowId"]),
        json!({"type":"torrent.read.result","id":pending["requestId"],"result":result}),
    );
}

fn ordered(state: &Value) -> Vec<String> {
    let reads = state["pendingReads"].as_object().expect("pending reads");
    let mut keys = reads.keys().cloned().collect::<Vec<_>>();
    keys.sort_by_key(|key| uint(&reads[key]["sequence"]));
    keys
}

fn take(state: &mut Value, key: &str) -> Value {
    state["pendingReads"]
        .as_object_mut()
        .expect("pending reads")
        .remove(key)
        .expect("live read")
}

pub(super) fn cancel(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let target = c.message["requestId"]
        .as_str()
        .map(|id| key(c.window_id, id));
    let pending = target.and_then(|key| {
        state["pendingReads"]
            .as_object_mut()
            .expect("pending reads")
            .remove(&key)
    });
    if let Some(item) = &pending {
        complete(c.mailbox, item, error("cancelled"));
    }
    c.reply(json!({"result":{"ok":true,"cancelled":pending.is_some()}}));
}

pub(super) fn end(mailbox: &Mailbox, state: &mut Value, field: &str, id: &str, reason: &str) {
    for key in ordered(state) {
        if state["pendingReads"][&key][field] == id {
            let pending = take(state, &key);
            complete(mailbox, &pending, error(reason));
        }
    }
}

pub(super) fn settle(mailbox: &Mailbox, state: &mut Value, elapsed: u64) {
    for key in ordered(state) {
        let pending = &state["pendingReads"][&key];
        let job = &state["jobs"][text(&pending["jobId"])];
        let offset = uint(&pending["offset"]);
        let length = uint(&pending["length"]);
        let wait = uint(&pending["waitMs"]);
        let result = if available(job, offset, length) {
            serve(job, offset, length)
        } else if elapsed >= wait {
            error("timeout")
        } else {
            state["pendingReads"][&key]["waitMs"] = json!(wait - elapsed);
            continue;
        };
        let pending = take(state, &key);
        complete(mailbox, &pending, result);
    }
}
