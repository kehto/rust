//! Record the host's decision without opening a browser or interpolating a label as policy.
use crate::{
    MockRouteContext,
    store::{items, text},
};
use serde_json::{Value, json};
use url::Url;

fn decide(raw: &str, options: &Value) -> Result<(), &'static str> {
    let url = Url::parse(raw).map_err(|_| "invalid-url")?;
    let scheme = url.scheme();
    // NAP-LINK #53 forbids code-bearing and local resource URLs even if an
    // overbroad test configuration tries to allow the protocol.
    if matches!(
        scheme,
        "javascript" | "file" | "data" | "blob" | "vbscript" | "about" | "filesystem"
    ) || !options["allowedSchemes"].as_array().map_or_else(
        || matches!(scheme, "http" | "https"),
        |schemes| schemes.contains(&json!(format!("{scheme}:"))),
    ) {
        return Err("unsupported-scheme");
    }
    if let Some(host) = url.host_str()
        && items(&options["blockedHosts"])
            .iter()
            .any(|item| item == host)
    {
        return Err("blocked-by-policy");
    }
    if options["denyAll"] == true {
        return Err("user-denied");
    }
    Ok(())
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let url = text(&c.message["url"]);
    let options = c.options.overrides.get("link").unwrap_or(&Value::Null);
    let decision = match decide(url, options) {
        Ok(()) => json!({"status":"opened"}),
        Err(error) => json!({"status":"denied","error":error}),
    };
    let mut record = decision.clone();
    record["windowId"] = json!(c.window_id);
    record["url"] = json!(url);
    record["at"] = json!(c.now_ms);
    if let Some(label) = c.message["options"]["label"].as_str() {
        record["label"] = json!(label);
    }
    state["records"]
        .as_array_mut()
        .expect("link history")
        .push(record);
    c.reply(decision);
}
