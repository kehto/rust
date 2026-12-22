//! NAP-SYSTEM PR 64. Snapshots contain synthetic counts, never live event or storage data.
use crate::{
    FIXTURES, MockOptions, MockRouteContext, MockService, hash_label,
    store::{items, text},
};
use serde_json::{Value, json};

pub(super) fn initial(state: &mut Value, options: &MockOptions) {
    state["startedAt"] = json!(options.now_ms);
    if let Some(fields) = options.overrides.get("system") {
        for name in [
            "version",
            "naps",
            "services",
            "relays",
            "eventCache",
            "media",
            "errors",
        ] {
            if let Some(value) = fields.get(name).filter(|v| !v.is_null()) {
                state[name] = value.clone();
            }
        }
    }
}

fn storage(state: &mut Value, window: &str) -> Value {
    if state["storageByWindow"].get(window).is_none() {
        let hash = hash_label(&format!("system-storage:{window}"));
        state["storageByWindow"][window] = json!({"available":true,"health":"ok",
        "bytesUsed":4096*(1+hash%8),"bytesQuota":5*1024*1024,"itemCount":1+hash%40,"persistent":true});
    }
    state["storageByWindow"][window].clone()
}

fn summary(state: &Value, name: &str) -> Value {
    let health = match name {
        "media" => text(&state["media"]["health"]),
        "cache" => text(&state["eventCache"]["health"]),
        _ => "ok",
    };
    json!({"name":name,"available":health!="unavailable","health":health})
}

fn scope(state: &mut Value, name: &str, window: &str, now_ms: u64) -> Value {
    let mut result = summary(state, name);
    result["details"] = match name {
        "storage" => {
            let record = storage(state, window);
            json!({"bytesUsed":record["bytesUsed"],"bytesQuota":record["bytesQuota"],"itemCount":record["itemCount"]})
        }
        "media" => {
            json!({"activeSessions":state["media"]["activeSessions"].as_u64().unwrap_or_default()})
        }
        "relay" => {
            json!({"connected":items(&state["relays"]).iter().filter(|v|v["connected"]==true).count(),"budgetPerMinute":120})
        }
        "cache" => {
            let mut details = json!({});
            for key in ["bytesUsed", "itemCount"] {
                if let Some(value) = state["eventCache"].get(key) {
                    details[key] = value.clone();
                }
            }
            details
        }
        _ => json!({"version":state["version"],"startedAt":state["startedAt"],
            "uptimeMs":now_ms.saturating_sub(state["startedAt"].as_u64().expect("start time"))}),
    };
    result
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let accessor = &c.route["system.".len()..];
    let scopes = items(&FIXTURES["SYSTEM_SCOPE_NAMES"]);
    let name = text(&c.message["name"]);
    let mut error = text(&state["errors"][accessor]).to_owned();
    if error.is_empty() && accessor == "scope" && !scopes.iter().any(|scope| scope == name) {
        error = "unknown scope".into();
    }
    let ok = error.is_empty();
    let mut payload = json!({});
    match accessor {
        "naps" | "services" | "relays" | "scopes" => {
            payload[accessor] = if !ok {
                json!([])
            } else if accessor == "scopes" {
                Value::Array(
                    scopes
                        .iter()
                        .map(|name| summary(state, text(name)))
                        .collect(),
                )
            } else {
                state[accessor].clone()
            };
        }
        "scope" => {
            payload["scope"] = if ok {
                scope(state, name, c.window_id, c.now_ms)
            } else {
                json!({"name":name,"available":false,"health":"unknown","details":{}})
            };
        }
        _ => {
            payload["status"] = if !ok {
                json!({"available":false,"health":"unknown"})
            } else if accessor == "nappletStorage" {
                storage(state, c.window_id)
            } else {
                state[accessor].clone()
            };
        }
    }
    if !ok {
        payload["error"] = json!(error);
    }
    c.reply(payload);
}

pub(super) fn destroy(state: &mut Value, window: &str) {
    state["storageByWindow"]
        .as_object_mut()
        .expect("window storage status")
        .remove(window);
}

impl MockService {
    /// Set or clear a synthetic accessor error, such as a transient relay outage.
    pub fn set_error(&self, accessor: &str, error: Option<&str>) -> bool {
        if self.domain() != "system" || !self.mock.routes().contains(&format!("system.{accessor}"))
        {
            return false;
        }
        let mut engine = self.mock.lock();
        if let Some(error) = error {
            engine.data["errors"][accessor] = json!(error);
        } else {
            engine.data["errors"]
                .as_object_mut()
                .expect("accessor errors")
                .remove(accessor);
        }
        true
    }
}
