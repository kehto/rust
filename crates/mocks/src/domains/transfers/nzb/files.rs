use super::{MAX_COUNT, Outcome, adapter, error, invalid, owned, page, request, terminal, uint};
use crate::{MockRouteContext, mock_image_bytes_base64, store::text};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

fn readable<'a>(
    c: &MockRouteContext<'_>,
    state: &'a Value,
    id: &Value,
) -> Result<&'a Value, Value> {
    let job = owned(state, c, id)?;
    if adapter(job)["canReadFiles"] != true {
        return Err(error(
            "unsupported",
            "Completed output is not exposed by this adapter",
        ));
    }
    if job["state"] == "completed" {
        return Ok(job);
    }
    if terminal(job) {
        return Err(error("not_found", "Job produced no output"));
    }
    Err(error("not_ready", "Job output is still being produced"))
}

fn output(job: &Value) -> (Vec<Value>, String) {
    let id = text(&job["jobId"]);
    let image = &job["image"];
    let sums = format!("{}  {}\n", text(&image["sha256"]), text(&image["fileName"]));
    let files = vec![
        json!({"fileId":format!("{id}.f1"),"name":image["fileName"],"byteLength":image["sizeBytes"],"mediaType":"application/x-iso9660-image"}),
        json!({"fileId":format!("{id}.f2"),"name":"SHA256SUMS","byteLength":sums.len(),"mediaType":"text/plain"}),
    ];
    (files, sums)
}

pub(super) fn list(c: &MockRouteContext<'_>, state: &Value) -> Outcome {
    let request = request(c, &["jobId", "after", "limit"])?;
    let job = readable(c, state, &request["jobId"])?;
    page(request, adapter(job), output(job).0, "files", "fileId")
}

pub(super) fn read(c: &MockRouteContext<'_>, state: &Value) -> Outcome {
    let request = request(c, &["jobId", "fileId", "offset", "length"])?;
    let job = readable(c, state, &request["jobId"])?;
    let length = uint(&request["length"]);
    if text(&request["fileId"]).is_empty() {
        return Err(invalid("fileId must be nonempty text"));
    }
    let Some(offset) = request["offset"]
        .as_u64()
        .filter(|n| *n <= MAX_COUNT && (1..=MAX_COUNT).contains(&length))
    else {
        return Err(invalid(
            "offset must be a nonnegative integer and length positive",
        ));
    };
    let max = uint(&adapter(job)["maxReadBytes"]);
    if length > max {
        return Err(error(
            "limit_exceeded",
            format!("length exceeds maxReadBytes ({max})"),
        ));
    }
    let (files, sums) = output(job);
    let file = files
        .iter()
        .find(|f| f["fileId"] == request["fileId"])
        .ok_or_else(|| error("not_found", "Unknown file handle"))?;
    let size = uint(&file["byteLength"]);
    if offset > size {
        return Err(error("invalid_range", "offset exceeds the output size"));
    }
    let count = length.min(size - offset);
    let data = if file["mediaType"] == "text/plain" {
        STANDARD.encode(&sums.as_bytes()[offset as usize..(offset + count) as usize])
    } else {
        mock_image_bytes_base64(&job["image"], offset, count as usize)
    };
    Ok(json!({"dataBase64":data,"byteLength":count,"eof":offset+count==size}))
}
