//! NAP-RESOURCE, napplet/naps PR 80 at ae5b9c64. Resolve only synthetic,
//! in-memory fixtures. The wire always carries padded base64 and bulk `urls`.
//! A host binding can turn these bytes into a Blob after accepting the reply.

mod resolve;

use super::{config, encode_base64};
use crate::{
    FIXTURES, MockRouteContext, MockService,
    store::{items, text},
};
use serde_json::{Value, json};

/// Bytes returned by a direct, in-memory resource lookup.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedResource {
    /// Complete fixture contents.
    pub bytes: Vec<u8>,
    /// Runtime classification for the returned bytes.
    pub mime: String,
}

/// A failed resource lookup with the same code and diagnostic as a wire error.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResourceError {
    /// Stable NAP-RESOURCE error code.
    pub error: &'static str,
    /// Diagnostic text that can change without altering the error code.
    pub message: String,
}

type Resolution = Result<ResolvedResource, ResourceError>;

fn failure(error: &'static str, message: impl Into<String>) -> ResourceError {
    ResourceError {
        error,
        message: message.into(),
    }
}

fn schemes(opts: &Value) -> &Value {
    opts.get("schemes")
        .unwrap_or(&FIXTURES["DEFAULT_RESOURCE_SCHEMES"])
}

fn max_bytes(opts: &Value) -> u64 {
    opts["maxBytes"].as_u64().unwrap_or(10 * 1024 * 1024)
}

fn max_urls(opts: &Value) -> u64 {
    opts["maxUrls"].as_u64().unwrap_or(100)
}

fn lookup(opts: &Value, url: &str) -> Resolution {
    if url.is_empty() {
        return Err(failure("invalid-request", "url must be a non-empty string"));
    }
    let alias = url.starts_with("nhash1");
    let (scheme, rest) = if alias {
        ("hashtree", url)
    } else {
        url.split_once(':')
            .filter(|(name, _)| {
                name.starts_with(|c: char| c.is_ascii_alphabetic())
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
            })
            .ok_or_else(|| failure("invalid-request", format!("no scheme in {url}")))?
    };
    let scheme = scheme.to_ascii_lowercase();
    let unsupported = || {
        failure(
            "unsupported-scheme",
            format!("scheme {scheme} is not supported"),
        )
    };
    if !items(schemes(opts))
        .iter()
        .any(|entry| entry["enabled"] == true && entry["scheme"] == scheme)
    {
        return Err(if alias {
            failure("unsupported-scheme", "hashtree disabled")
        } else {
            unsupported()
        });
    }
    let max = max_bytes(opts);
    let result = match scheme.as_str() {
        "data" => resolve::data(rest, max),
        "https" => resolve::https(url, opts),
        "blossom" => resolve::blossom(rest),
        "htree" => resolve::htree(url),
        "hashtree" => resolve::immutable(rest),
        "nostr" => resolve::nostr(rest),
        _ => Err(unsupported()),
    }?;
    if result.bytes.len() as u64 > max {
        return Err(failure(
            "too-large",
            format!("resource exceeds {max} bytes"),
        ));
    }
    Ok(result)
}

fn item(state: &mut Value, window: &str, url: &str, opts: &Value) -> Value {
    let result = lookup(opts, url);
    let mut log = json!({"windowId":window,"url":url,"ok":result.is_ok()});
    let fields = match result {
        Ok(resource) => json!({"blob":encode_base64(&resource.bytes),"mime":resource.mime}),
        Err(reason) => {
            log["error"] = json!(reason.error);
            json!({"error":reason.error,"message":reason.message})
        }
    };
    state["log"].as_array_mut().expect("resource log").push(log);
    fields
}

fn bulk(c: &MockRouteContext<'_>, state: &mut Value, opts: &Value) -> Value {
    let urls = items(&c.message["urls"]);
    if urls.is_empty() || urls.iter().any(|url| !url.is_string()) {
        return json!({"error":"invalid-request","message":"urls must be a non-empty list"});
    }
    let max = max_urls(opts);
    if urls.len() as u64 > max {
        return json!({"error":"too-large","message":format!("bulk cap is {max} URLs")});
    }
    let items: Vec<_> = urls
        .iter()
        .map(|url| {
            let mut result = item(state, c.window_id, text(url), opts);
            result["url"] = url.clone();
            result["ok"] = json!(result.get("error").is_none());
            result
        })
        .collect();
    json!({"items":items})
}

// Prefix the window length so even identifiers with embedded separators cannot alias.
fn key(window: &str, id: &str) -> String {
    format!("{}:{window}{id}", window.len())
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let opts = config(c.options, "resource");
    if c.route == "resource.info" {
        c.reply(json!({"info":{"schemes":schemes(opts),"maxBytes":max_bytes(opts),"maxUrls":max_urls(opts)}}));
        return;
    }
    let Some(id) = c.message["id"].as_str() else {
        return;
    };
    let key = key(c.window_id, id);
    if c.route == "resource.cancel" {
        if state["inFlight"]
            .as_object_mut()
            .expect("pending resource table")
            .remove(&key)
            .is_some()
        {
            c.cancel_pending(id);
        }
        return;
    }
    let mut fields = if c.route == "resource.bytes" {
        item(state, c.window_id, text(&c.message["url"]), opts)
    } else {
        bulk(c, state, opts)
    };
    let suffix = if fields.get("error").is_some() {
        "error"
    } else {
        "result"
    };
    fields["type"] = json!(format!("{}.{suffix}", c.route));
    fields["id"] = json!(id);
    if c.latency_ms() > 0 {
        c.cancel_pending(id);
        state["inFlight"][key] = json!({"id":id,"windowId":c.window_id});
    }
    c.push(fields);
}

pub(super) fn on_due(state: &mut Value, message: &Value, window: &str) -> bool {
    text(&message["type"]).starts_with("resource.info.")
        || state["inFlight"]
            .as_object_mut()
            .expect("pending resource table")
            .remove(&key(window, text(&message["id"])))
            .is_some()
}

pub(super) fn destroy(state: &mut Value, window: &str) {
    state["inFlight"]
        .as_object_mut()
        .expect("pending resource table")
        .retain(|_, entry| entry["windowId"] != window);
}

impl MockService {
    /// Resolve a seeded resource without dispatching a request or changing the request log.
    ///
    /// ```
    /// let service = kehto_mocks::create_mock_resource_service(Default::default());
    /// let resolved = service.resolve("data:text/plain,hello").unwrap();
    /// assert_eq!(resolved.bytes, b"hello");
    /// ```
    pub fn resolve(&self, url: &str) -> Result<ResolvedResource, ResourceError> {
        if self.domain() != "resource" {
            return Err(failure(
                "invalid-request",
                "resolve requires the resource service",
            ));
        }
        lookup(config(&self.mock.lock().options, "resource"), url)
    }
}
