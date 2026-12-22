use super::{key, text};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;

fn selected(name: &str, result: &Value) -> bool {
    let Some(entries) = result["entries"].as_array() else {
        return false;
    };
    let kind = if name == "fs/pickDirectory" {
        "directory"
    } else {
        "file"
    };
    !entries.is_empty()
        && (name == "fs/pickFiles" || entries.len() == 1)
        && entries.iter().all(|entry| {
            entry["kind"] == kind
                && text(&entry["name"])
                && entry["path"]
                    .as_str()
                    .is_some_and(|path| path.starts_with('/') && !path.contains("/../"))
                && entry["permissions"].is_array()
        })
}

fn info(row: &Value, kind: &str, field: &str) -> bool {
    row[kind].as_array().is_some_and(|items| {
        items
            .iter()
            .all(|item| text(&item[field]) && item["enabled"].is_boolean())
    })
}

fn files(name: &str, q: &Value, r: &Value) -> bool {
    let result = &r["result"];
    let meta = &r["metadata"];
    let info = &r["info"];
    let size = |v: &Value| v.get("size").is_none_or(|n| n == 11);
    let error = |code: &str| {
        text(&r["error"])
            && (code.is_empty() || r["error"] == code)
            && ["metadata", "entries", "result"]
                .iter()
                .all(|property| r.get(property).is_none())
    };
    match name {
        "fs/info" => {
            info["limits"]["maxReadBytes"].is_u64()
                && info["limits"]["maxWriteBytes"].is_u64()
                && info["roots"].as_array().is_some_and(|roots| {
                    roots.iter().all(|root| {
                        text(&root["path"]) && text(&root["name"]) && root["permissions"].is_array()
                    })
                })
        }
        "fs/pickFile" | "fs/pickFiles" | "fs/pickDirectory" | "fs/pickSaveFile" => {
            selected(name, result)
        }
        "fs/mkdir-missing-parent" | "fs/write-replace-with-offset" => error(""),
        "fs/write" => result["bytesWritten"] == 5,
        "fs/write-append" => result["bytesWritten"] == 6 && size(result),
        "fs/stat" => meta["path"] == q["path"] && meta["kind"] == "file" && size(meta),
        "fs/read-range" => {
            result["data"] == "d29ybGQ="
                && result["offset"] == 6
                && result["bytesRead"] == 5
                && result["eof"] == true
        }
        "fs/list" => r["entries"].as_array().is_some_and(|entries| {
            entries.iter().any(|entry| {
                entry["kind"] == "file"
                    && entry["name"] == "note.txt"
                    && entry["path"]
                        == format!("{}/note.txt", q["path"].as_str().unwrap_or_default())
            })
        }),
        "fs/write-if-absent-existing" | "fs/remove-non-empty" => error("conflict"),
        "fs/read-directory" => error("not-a-file"),
        "fs/list-file" => error("not-a-directory"),
        "fs/stat-dot-dot" => error("invalid-path"),
        "fs/stat-moved-source" => error("not-found"),
        "fs/watch" => text(&r["watchId"]),
        _ => false,
    }
}

pub(super) fn operation(name: &str, q: &Value, r: &Value) -> bool {
    let result = &r["result"];
    match name {
        "resource/info" => info(&r["info"], "schemes", "scheme"),
        "resource/bytes" => r["blob"] == "AAEC/w==" && text(&r["mime"]),
        "resource/bytes-empty" => r["blob"] == "",
        "resource/bytes-text" => r["blob"]
            .as_str()
            .is_some_and(|s| STANDARD.decode(s).is_ok()),
        "resource/bytesMany" => {
            let rows = &r["items"];
            rows.as_array().is_some_and(|items| items.len() == 2)
                && rows[0]["url"] == q["urls"][0]
                && rows[1]["url"] == q["urls"][1]
                && rows[0]["ok"] == true
                && rows[0]["blob"] == "AAEC/w=="
                && text(&rows[0]["mime"])
                && rows[1]["ok"] == false
                && text(&rows[1]["error"])
                && rows[1].get("blob").is_none()
        }
        "resource/bytes-unsupported-scheme" => r["error"] == "unsupported-scheme",
        "resource/bytes-missing-url" | "resource/bytesMany-empty" => {
            r["error"] == "invalid-request"
        }
        "upload/info" => info(&r["info"], "rails", "rail"),
        "upload/upload" => {
            result["ok"] == true
                && text(&result["uploadId"])
                && (result["status"] != "complete"
                    || (key(&result["sha256"]) && text(&result["url"])))
        }
        "upload/status" => text(&r["status"]["status"]),
        _ => files(name, q, r),
    }
}

pub(super) fn changed(push: &Value, watch: &Value, read: &Value) -> bool {
    let change = &push["change"];
    change["watchId"] == watch["watchId"]
        && text(&watch["watchId"])
        && change["path"]
            .as_str()
            .is_some_and(|p| p.ends_with("/external.txt"))
        && matches!(
            change["kind"].as_str(),
            Some("created" | "modified" | "changed" | "deleted" | "moved" | "unknown")
        )
        && read["result"]["data"] == "ZXh0ZXJuYWw="
}
