//! NAP-COUNT #69 at 9353a0c. Counts never fall back to fetching event payloads.

use crate::{ServiceHandler, results::field};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Validate a CountFilter before forwarding it to a backend. The backend may
/// impose tighter cost and query support limits. An empty object matches all
/// events, while a list-valued field must contain at least one typed element.
///
/// ```
/// use kehto_runtime::is_valid_count_filter;
/// use serde_json::json;
/// assert!(is_valid_count_filter(&json!({"kinds":[7],"#e":["a".repeat(64)]})));
/// assert!(!is_valid_count_filter(&json!({"kinds":[]})));
/// ```
pub fn is_valid_count_filter(filter: &Value) -> bool {
    filter.as_object().is_some_and(|fields| {
        fields.iter().all(|(name, value)| {
            if matches!(name.as_str(), "since" | "until" | "limit") {
                return value.is_u64();
            }
            let Some(list) = value.as_array().filter(|values| !values.is_empty()) else {
                return false;
            };
            match name.as_str() {
                "kinds" => list.iter().all(Value::is_u64),
                "authors" | "ids" => list.iter().all(Value::is_string),
                tag => {
                    matches!(tag.as_bytes(), [b'#', b'a'..=b'z' | b'A'..=b'Z'])
                        && list.iter().all(Value::is_string)
                }
            }
        })
    })
}

fn failure(id: &str, error: &str, reason: &str) -> Value {
    let mut result = json!({"type":"count.query.result","id":id,"ok":false,"error":error});
    if !reason.is_empty() {
        result["reason"] = json!(reason);
    }
    result
}

struct Options {
    approximate: bool,
    hll: bool,
}

impl Options {
    fn parse(message: &Value) -> Result<Self, &'static str> {
        if !message["filters"]
            .as_array()
            .is_some_and(|filters| !filters.is_empty() && filters.iter().all(is_valid_count_filter))
        {
            return Err("count.query requires a non-empty filters array");
        }
        if let Some(value) = message.get("options") {
            if !value.is_object() {
                return Err("count.query options must be an object when present");
            }
            if ["approximate", "hll"]
                .iter()
                .any(|key| value.get(key).is_some_and(|v| !v.is_boolean()))
            {
                return Err("count.query options must be an object with boolean flags");
            }
        }
        Ok(Self {
            approximate: message["options"]["approximate"] == true,
            hll: message["options"]["hll"] == true,
        })
    }

    fn result(self, id: &str, value: &Value) -> Value {
        if value["ok"] != true
            || !value["count"].is_u64()
            || value.get("approximate").is_some_and(|v| !v.is_boolean())
        {
            let code = value["error"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("count-unavailable");
            return failure(id, code, field(value, "reason"));
        }
        if value["approximate"] == true && !self.approximate {
            return failure(id, "exact-count-unavailable", "");
        }
        // Build a fresh envelope. In particular no query result, raw events,
        // service metadata or provider diagnostics can leak through a success.
        let mut result =
            json!({"type":"count.query.result","id":id,"ok":true,"count":value["count"]});
        if let Some(estimate) = value["approximate"].as_bool() {
            result["approximate"] = json!(estimate);
        }
        if self.hll
            && let Some(hll) = value["hll"]
                .as_str()
                .filter(|s| s.len() == 512 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            result["hll"] = json!(hll);
        }
        if let Some(relays) = value["relays"].as_array() {
            let valid: Vec<_> = relays
                .iter()
                .filter_map(Value::as_str)
                .filter(|relay| {
                    url::Url::parse(relay).is_ok_and(|url| {
                        matches!(url.scheme(), "ws" | "wss")
                            && url.username().is_empty()
                            && url.password().is_none()
                            && url.fragment().is_none()
                    })
                })
                .collect();
            if !valid.is_empty() {
                result["relays"] = json!(valid);
            }
        }
        result
    }
}

#[derive(Default)]
pub(crate) struct CountQueries(BTreeMap<(String, String), Options>);

impl CountQueries {
    pub(crate) fn dispatch(
        &mut self,
        window: &str,
        message: &Value,
        handler: Option<&mut (dyn ServiceHandler + 'static)>,
    ) -> Option<Value> {
        let id = field(message, "id");
        let key = (window.into(), id.into());
        if self.0.contains_key(&key) {
            return None;
        }
        let options = match Options::parse(message) {
            Ok(options) => options,
            Err(reason) => return Some(failure(id, "invalid-filter", reason)),
        };
        let Some(handler) = handler else {
            return Some(failure(
                id,
                "count-unavailable",
                "count service unavailable; refusing to emulate counts by fetching event payloads",
            ));
        };
        // One active correlation per source. Reused IDs cannot substitute a
        // new options set for a deferred result still owned by the first call.
        if self.0.len() >= 4096 || id.encode_utf16().count() > 256 {
            return Some(failure(
                id,
                "too-expensive",
                "count request capacity exceeded",
            ));
        }
        let mut answer = None;
        handler.handle_message(window, message, &mut |reply| {
            if answer.is_none() && reply["type"] == "count.query.result" {
                answer = Some(reply);
            }
        });
        if let Some(answer) = answer {
            return Some(options.result(id, &answer));
        }
        self.0.insert(key, options);
        None
    }

    pub(crate) fn receive(&mut self, window: &str, message: &Value) -> Option<Value> {
        let id = message["id"].as_str()?;
        let options = self.0.remove(&(window.into(), id.into()))?;
        Some(options.result(id, message))
    }

    pub(crate) fn retire(&mut self, window: &str) {
        self.0.retain(|(source, _), _| source != window);
    }
}
