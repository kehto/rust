use super::{
    Outcome, READ, TRANSFERS, error, fields, invalid, next, uint, unavailable, window_entries,
};
use crate::{
    MockRouteContext, mock_image_bytes_base64,
    store::{items, text},
};
use serde_json::{Value, json};

fn public(transfer: &Value) -> Value {
    fields(
        transfer,
        &[
            "transferId",
            "file",
            "state",
            "maxReadBytes",
            "received",
            "bytesPerSecond",
        ],
    )
}

fn download(c: &MockRouteContext<'_>, state: &mut Value) -> Outcome {
    let id = text(&c.message["fileId"]);
    let handle = &state["handles"][id];
    // File numbers are allocated when the search starts. Only entries in
    // a published page are live handles. A guess cannot reveal pending data.
    let query = &state["queries"][text(&handle["queryId"])];
    if handle["windowId"] != c.window_id
        || !items(&query["files"])
            .iter()
            .any(|file| file["fileId"] == id)
    {
        return Err(error("not_found", "File handle is unavailable"));
    }
    let transfers = window_entries(&state["transfers"], c.window_id).collect::<Vec<_>>();
    if let Some(existing) = transfers.iter().find(|t| t["file"]["fileId"] == id) {
        return Ok(public(existing));
    }
    if state["accountState"] != "online" {
        return Err(unavailable());
    }
    if transfers.len() >= TRANSFERS {
        return Err(error("limit_exceeded", "Transfer limit reached"));
    }
    let mut transfer = json!({"windowId":c.window_id,"file":handle["file"],"image":handle["image"],
        "received":"0","state":"queued","maxReadBytes":READ});
    let id = format!("t{}", next(&mut state["nextTransfer"]));
    transfer["transferId"] = json!(id);
    let result = public(&transfer);
    state["transfers"][id] = transfer;
    Ok(result)
}

fn require_complete(transfer: &Value) -> Result<(), Value> {
    if transfer["state"] != "complete" {
        return Err(error("invalid_state", "Transfer is not complete"));
    }
    Ok(())
}

fn read(message: &Value, transfer: &Value, allowed: bool) -> Outcome {
    let offset = text(&message["offset"]);
    let start = offset
        .parse::<u64>()
        .ok()
        .filter(|n| n.to_string() == offset)
        .ok_or_else(|| invalid("Offset is not canonical decimal text"))?;
    let length = uint(&message["length"]);
    if length == 0 || length > uint(&transfer["maxReadBytes"]) {
        return Err(invalid("length must be 1..maxReadBytes"));
    }
    let size = uint(&transfer["image"]["sizeBytes"]);
    if start > size {
        return Err(invalid("offset exceeds file size"));
    }
    require_complete(transfer)?;
    if !allowed {
        return Err(error("denied", "Content disclosure is not authorized"));
    }
    let count = length.min(size - start);
    let data = mock_image_bytes_base64(&transfer["image"], start, count as usize);
    Ok(json!({"offset":offset,"data":data,"length":count,"eof":start+count==size}))
}

fn stop(transfer: &mut Value, state: &str) {
    transfer["state"] = json!(state);
    transfer
        .as_object_mut()
        .expect("transfer")
        .remove("bytesPerSecond");
}

pub(super) fn route(c: &MockRouteContext<'_>, state: &mut Value, options: &Value) -> Outcome {
    if c.route == "soulseek.download" {
        return download(c, state);
    }
    if c.route == "soulseek.transfers" {
        let mut rows = window_entries(&state["transfers"], c.window_id)
            .map(public)
            .collect::<Vec<_>>();
        rows.sort_by_key(|row| {
            text(&row["transferId"])[1..]
                .parse::<u64>()
                .expect("issued transfer ID")
        });
        return Ok(json!(rows));
    }
    let online = state["accountState"] == "online";
    let authorized = state["readsAuthorized"] == true;
    let id = text(&c.message["transferId"]);
    let transfer = state["transfers"]
        .as_object_mut()
        .expect("transfers")
        .get_mut(id)
        .filter(|t| t["windowId"] == c.window_id)
        .ok_or_else(|| error("not_found", "Transfer handle is unavailable"))?;
    let terminal = matches!(
        text(&transfer["state"]),
        "complete" | "cancelled" | "failed"
    );
    match c.route {
        "soulseek.pause" | "soulseek.resume" if terminal => {
            return Err(error("invalid_state", "Transfer is terminal"));
        }
        "soulseek.pause" => stop(transfer, "paused"),
        "soulseek.resume" if transfer["state"] == "paused" => {
            if !online {
                return Err(unavailable());
            }
            transfer["state"] = json!("queued");
        }
        "soulseek.cancel" if !terminal => {
            stop(transfer, "cancelled");
            transfer["received"] = json!("0");
        }
        "soulseek.save" => {
            if options["canSave"] == false {
                return Err(error("unsupported", "save is not implemented"));
            }
            require_complete(transfer)?;
            return Ok(json!({"saved":true}));
        }
        "soulseek.read" => return read(c.message, transfer, authorized),
        _ => {}
    }
    Ok(public(transfer))
}

pub(super) fn step(transfer: &mut Value) {
    if !matches!(text(&transfer["state"]), "queued" | "transferring") {
        return;
    }
    let size = uint(&transfer["image"]["sizeBytes"]);
    let chunk = size.div_ceil(4);
    let start = text(&transfer["received"])
        .parse::<u64>()
        .expect("decimal byte count");
    let received = (start + chunk).min(size);
    transfer["received"] = json!(received.to_string());
    if received == size {
        stop(transfer, "complete");
    } else {
        transfer["state"] = json!("transferring");
        transfer["bytesPerSecond"] = json!(chunk);
    }
}
