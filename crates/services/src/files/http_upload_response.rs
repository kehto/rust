use super::http_uploader::HttpUploadResponse;
use super::upload::{destination, valid_hash};
use super::upload_types::*;
use serde_json::Value;

pub(super) fn confirmed_upload(
    rail: &str,
    endpoint: &str,
    response: HttpUploadResponse,
    request: &UploadRequest,
    hash: &str,
) -> Result<UploadResult, String> {
    if response.redirected
        || (300..400).contains(&response.status)
        || destination(&response.url).is_none_or(|url| url.as_str() != endpoint)
    {
        return Err("unapproved upload redirect".into());
    }
    if !(200..300).contains(&response.status) {
        return Err(format!("server rejected (HTTP {})", response.status));
    }
    if response.status == 202 {
        // A processing URL would need a separate approved host operation.
        return Err("server did not confirm storage".into());
    }
    if rail == "blossom" {
        blossom(response.body, request, hash)
    } else {
        nip96(response.body, request, hash)
    }
}

fn location(value: Option<&str>) -> Result<String, String> {
    let url = value
        .filter(|value| !value.is_empty())
        .ok_or("server returned no url")?;
    destination(url).ok_or("server returned invalid url")?;
    Ok(url.to_string())
}

fn blossom(body: Value, request: &UploadRequest, hash: &str) -> Result<UploadResult, String> {
    let url = location(body["url"].as_str())?;
    let digest = body["sha256"]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or("server returned no sha256")?;
    if digest != hash {
        return Err("server returned mismatched sha256".into());
    }
    let size = body["size"]
        .as_u64()
        .ok_or("server returned invalid size")?;
    if size != request.data.len() as u64 {
        return Err("server returned mismatched size".into());
    }
    let mime = body["type"]
        .as_str()
        .or(request.mime_type.as_deref())
        .filter(|value| !value.is_empty());
    let mut tags = vec![vec!["url".into(), url.clone()]];
    if let Some(media_type) = mime {
        tags.push(vec!["m".into(), media_type.into()]);
    }
    tags.push(vec!["x".into(), digest.into()]);
    tags.push(vec!["size".into(), size.to_string()]);
    let mut result = UploadResult::new("blossom", UploadState::Complete);
    result.url = Some(url);
    result.sha256 = Some(hash.into());
    result.size = Some(size);
    result.nip94 = Some(tags);
    result.mime_type = mime.map(str::to_string);
    Ok(result)
}

fn dimensions(raw: &str) -> Option<UploadDimensions> {
    let (width, height) = raw.split_once('x')?;
    if !width
        .bytes()
        .chain(height.bytes())
        .all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    Some(UploadDimensions {
        width: width.parse().ok()?,
        height: height.parse().ok()?,
    })
}

fn nip96(mut body: Value, request: &UploadRequest, hash: &str) -> Result<UploadResult, String> {
    match body["status"].as_str() {
        Some("error") => {
            return Err(body["message"]
                .as_str()
                .filter(|value| value.len() <= 512 && !value.chars().any(char::is_control))
                .unwrap_or("upload failed")
                .into());
        }
        Some("success") => {}
        _ => return Err("server did not confirm storage".into()),
    }
    let tags: Vec<NostrTag> = serde_json::from_value(
        body.get_mut("nip94_event")
            .and_then(|event| event.get_mut("tags"))
            .ok_or("server returned no url")?
            .take(),
    )
    .map_err(|_| "server returned invalid tags")?;
    for name in ["url", "x", "ox", "size"] {
        if tags
            .iter()
            .filter(|tag| tag.first().is_some_and(|field| field == name))
            .count()
            > 1
        {
            return Err("server returned conflicting tags".into());
        }
    }
    let get = |name: &str| {
        tags.iter()
            .find(|tag| tag.first().is_some_and(|s| s == name))
            .and_then(|tag| tag.get(1))
            .map(String::as_str)
    };
    let url = location(get("url"))?;
    for mirror in tags
        .iter()
        .filter(|tag| tag.first().is_some_and(|field| field == "fallback"))
    {
        location(mirror.get(1).map(String::as_str))?;
    }
    // NIP-96 requires ox and allows x to be omitted. NAP-UPLOAD requires
    // the stored hash. An omitted x cannot attest to the stored bytes.
    if get("ox") != Some(hash) {
        return Err("server returned mismatched original sha256".into());
    }
    let stored = get("x")
        .filter(|v| valid_hash(v))
        .ok_or("server returned no sha256")?;
    if request.no_transform == Some(true) && stored != hash {
        return Err("server returned mismatched sha256".into());
    }
    let mut size = get("size")
        .map(str::parse::<u64>)
        .transpose()
        .map_err(|_| "server returned invalid size")?;
    if stored == hash {
        let sent = request.data.len() as u64;
        if *size.get_or_insert(sent) != sent {
            return Err("server returned mismatched size".into());
        }
    }
    let mut result = UploadResult::new("nip96", UploadState::Complete);
    result.url = Some(url);
    result.sha256 = Some(stored.into());
    result.original_sha256 = Some(hash.into());
    result.size = size;
    result.mime_type = get("m").map(str::to_string);
    result.dimensions = get("dim").and_then(dimensions);
    result.blurhash = get("blurhash").map(str::to_string);
    result.nip94 = Some(tags);
    Ok(result)
}
