use super::{caps, fields, mock_metainfo, number, uint};
use crate::store::{items, strings, text};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

fn fraction(n: u64, d: u64) -> Value {
    if d == 0 {
        return json!(0);
    }
    // Match Number(x.toFixed(4)) without losing precision for large files.
    let scaled = (u128::from(n) * 10000 + u128::from(d) / 2) / u128::from(d);
    number(scaled as f64 / 10000.)
}

pub(super) fn running(job: &Value) -> bool {
    matches!(text(&job["state"]), "metadata" | "downloading" | "seeding")
}

/// Convert an internal job to a NAP-TORRENT status snapshot.
pub fn torrent_status(job: &Value, progress_per_step: f64) -> Value {
    let mut result = fields(
        job,
        &[
            "jobId",
            "state",
            "mode",
            "transport",
            "downloadedBytes",
            "uploadedBytes",
            "settings",
            "retention",
            "error",
            "reason",
        ],
    );
    let image = &job["image"];
    let total = uint(&image["sizeBytes"]);
    let downloaded = uint(&job["downloadedBytes"]);
    let downloading = job["state"] == "downloading";
    result["ok"] = json!(true);
    if image.is_object() {
        result["hashes"] = json!({"v1":image["infoHash"]});
        result["title"] = image["fileName"].clone();
    } else if job["claimedV1"].is_string() {
        result["hashes"] = json!({"v1":job["claimedV1"]});
    }
    if job["metadataKnown"] == true && image.is_object() {
        result["totalBytes"] = json!(total);
        result["progress"] = fraction(downloaded, total);
        if downloading {
            result["etaSeconds"] =
                number(((1. - downloaded as f64 / total as f64) / progress_per_step).ceil());
        }
    }
    let bytes = total as f64 * progress_per_step;
    let uploading =
        job["state"] == "seeding" || (downloading && job["mode"] == "download-and-seed");
    result["downloadRate"] = number(if downloading { bytes.round() } else { 0. });
    result["uploadRate"] = number(if uploading { (bytes / 10.).round() } else { 0. });
    result["ratio"] = fraction(uint(&job["uploadedBytes"]), downloaded);
    let peers = if running(job) {
        items(&job["peerNames"]).len()
    } else {
        0
    };
    result["peers"] = json!({"peers":peers,"seeds":peers.div_ceil(2),"leeches":peers/2});
    if !text(&job["storage"]).is_empty() {
        result["storage"] = job["storage"].clone();
    }
    result
}

/// Project a job into the smaller list row returned by torrent.jobs.
pub fn torrent_summary(job: &Value, progress_per_step: f64) -> Value {
    let status = torrent_status(job, progress_per_step);
    fields(
        &status,
        &[
            "jobId",
            "state",
            "mode",
            "transport",
            "hashes",
            "progress",
            "downloadRate",
            "uploadRate",
            "ratio",
            "title",
            "retention",
        ],
    )
}

pub(super) fn files(job: &Value) -> Value {
    if job["metadataKnown"] != true {
        return json!([]);
    }
    let size = uint(&job["image"]["sizeBytes"]);
    json!([{"index":0,"path":job["image"]["fileName"],"size":size,
        "selected":job["fileSelected"],"priority":job["priority"],"downloadedBytes":job["downloadedBytes"],
        "progress":fraction(uint(&job["downloadedBytes"]),size)}])
}

pub(super) fn metadata(job: &Value, export: bool) -> Value {
    let image = &job["image"];
    if job["metadataKnown"] != true {
        return super::error("metadata-unavailable");
    }
    let settings = &job["settings"];
    let hash = text(&image["infoHash"]);
    if export {
        let trackers = strings(&settings["trackers"]).collect::<Vec<_>>();
        let bytes = mock_metainfo(image, &trackers);
        if bytes.len() as u64 > uint(&caps()["maxMetainfoBytes"]) {
            return super::error("too-large");
        }
        return json!({"ok":true,"byteLength":bytes.len(),"dataBase64":STANDARD.encode(bytes),"hashes":{"v1":hash}});
    }
    // Catalog filenames contain only URL-safe characters.
    let name = text(&image["fileName"]);
    json!({"ok":true,"format":"v1","hashes":{"v1":hash},"name":name,"private":false,
        "magnet":format!("magnet:?xt=urn:btih:{hash}&dn={name}"),
        "trackers":settings["trackers"],"webSeeds":settings["webSeeds"],
        "endpointsRedacted":false,"metainfoReady":true})
}

pub(super) fn file_action(job: &Value, index: &Value, save: bool) -> Value {
    if index != 0 || !job["image"].is_object() {
        return super::error("invalid-request");
    }
    if uint(&job["downloadedBytes"]) < uint(&job["image"]["sizeBytes"]) {
        return super::error("not-ready");
    }
    json!({"ok":true,"jobId":job["jobId"],"fileIndex":0,"outcome":if save{"saved"}else{"accepted"}})
}
