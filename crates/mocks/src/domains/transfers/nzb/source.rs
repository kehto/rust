use super::{error, invalid, only};
use crate::{
    decode_base64, linux_distros,
    store::{items, strings, text},
};
use roxmltree::{Document, ParsingOptions};
use serde_json::Value;
use url::{Position, Url};

const NS: &str = "http://www.newzbin.com/DTD/2003/nzb";

/// Construct a fixture NZB whose article ID refers to a catalog image.
pub fn mock_nzb_document(image: &Value) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><nzb xmlns="{NS}"><file poster="mirror@example.org" date="1700000000" subject="{}"><groups><group>alt.binaries.linux</group></groups><segments><segment bytes="{}" number="1">{}</segment></segments></file></nzb>"#,
        text(&image["fileName"]),
        image["sizeBytes"],
        text(&image["nzbId"])
    )
}

/// Return the synthetic indexer URL for an image. The mock never fetches it.
pub fn mock_nzb_url(image: &Value) -> String {
    format!("https://indexer.example.org/nzb/{}.nzb", text(&image["id"]))
}

pub(super) fn validate_options(request: &Value, downloader: &Value) -> Result<(), Value> {
    for option in ["categoryId", "priority", "startPaused", "password"] {
        if request.get(option).is_some() && !strings(&downloader["addOptions"]).any(|s| s == option)
        {
            return Err(error(
                "unsupported",
                format!("Downloader does not honor {option}"),
            ));
        }
    }
    for option in ["name", "password"] {
        if request.get(option).is_some_and(|v| text(v).is_empty()) {
            return Err(invalid(&format!("{option} must be nonempty text")));
        }
    }
    if request
        .get("priority")
        .is_some_and(|p| !matches!(text(p), "low" | "normal" | "high"))
    {
        return Err(invalid("priority must be low, normal, or high"));
    }
    if request.get("startPaused").is_some_and(|v| !v.is_boolean()) {
        return Err(invalid("startPaused must be boolean"));
    }
    if let Some(id) = request.get("categoryId")
        && !items(&downloader["categories"])
            .iter()
            .any(|row| &row["categoryId"] == id)
    {
        return Err(error("not_found", "Unknown category"));
    }
    Ok(())
}

fn invalid_source() -> Value {
    invalid("source is not a valid NZB")
}

// XML is untrusted even in tests. Bound both the input and the tree, leave
// DTDs disabled, and only match article IDs in actual NZB segment elements.
fn from_bytes(data: &str, limit: usize) -> Result<Option<&'static Value>, Value> {
    let oversized = || {
        error(
            "limit_exceeded",
            format!("source exceeds maxNZBBytes ({limit})"),
        )
    };
    if data.len() > limit.div_ceil(3) * 4 {
        return Err(oversized());
    }
    let bytes = decode_base64(data).ok_or_else(invalid_source)?;
    if bytes.len() > limit {
        return Err(oversized());
    }
    let xml = std::str::from_utf8(&bytes).map_err(|_| invalid_source())?;
    let options = ParsingOptions {
        allow_dtd: false,
        nodes_limit: 65_536,
        entity_resolver: None,
    };
    let document = Document::parse_with_options(xml, options).map_err(|_| invalid_source())?;
    let root = document.root_element();
    if !root.has_tag_name((NS, "nzb"))
        || root
            .descendants()
            .any(|node| node.ancestors().nth(64).is_some())
    {
        return Err(invalid_source());
    }
    let mut has_segment = false;
    for segment in root
        .children()
        .filter(|n| n.has_tag_name((NS, "file")))
        .flat_map(|file| file.children())
        .filter(|n| n.has_tag_name((NS, "segments")))
        .flat_map(|segments| segments.children())
        .filter(|n| n.has_tag_name((NS, "segment")))
    {
        let Some(article) = segment.text().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        has_segment = true;
        if let Some(image) = linux_distros()
            .iter()
            .find(|image| image["nzbId"] == article)
        {
            return Ok(Some(image));
        }
    }
    if has_segment {
        Ok(None)
    } else {
        Err(invalid_source())
    }
}

pub(super) fn resolve(source: &Value, downloader: &Value) -> Result<Option<&'static Value>, Value> {
    let kind = text(&source["kind"]);
    if !only(source, &["kind", "url", "dataBase64"]) || !matches!(kind, "url" | "bytes") {
        return Err(invalid_source());
    }
    if !strings(&downloader["sourceKinds"]).any(|supported| supported == kind) {
        return Err(error(
            "unsupported",
            "Downloader does not accept this source kind",
        ));
    }
    if kind == "url" {
        let raw = text(&source["url"]);
        let url = Url::parse(raw).map_err(|_| invalid_source())?;
        if source.get("dataBase64").is_some()
            || !raw.starts_with("https://")
            || url.fragment().is_some()
            || url[Position::BeforeUsername..Position::BeforeHost].contains('@')
        {
            return Err(invalid_source());
        }
        Ok(linux_distros()
            .iter()
            .find(|image| mock_nzb_url(image) == raw))
    } else {
        if source.get("url").is_some() {
            return Err(invalid_source());
        }
        from_bytes(
            text(&source["dataBase64"]),
            super::uint(&downloader["maxNZBBytes"]) as usize,
        )
    }
}
