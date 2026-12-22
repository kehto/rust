//! NAP-KEYS PR 9 (f3292a1) requires uniqueness across all windows, including rebinds.
use crate::{
    FIXTURES, MockRouteContext, MockService,
    store::{items, text},
};
use serde_json::{Value, json};

fn modifier(part: &str) -> Option<&'static str> {
    match part.to_ascii_lowercase().as_str() {
        "alt" | "option" => Some("Alt"),
        "ctrl" | "control" => Some("Ctrl"),
        "shift" => Some("Shift"),
        "meta" | "cmd" | "command" | "super" | "win" => Some("Meta"),
        _ => None,
    }
}

/// Normalize modifier aliases in the canonical NAP-KEYS order.
pub fn normalize_key_combo(input: &str) -> Option<String> {
    let mut parts = input.split('+').map(str::trim).collect::<Vec<_>>();
    let key = parts.pop()?;
    if key.is_empty() || modifier(key).is_some() {
        return None;
    }
    let modifiers: Vec<_> = parts.into_iter().map(modifier).collect::<Option<_>>()?;
    let mut out = ["Alt", "Ctrl", "Shift", "Meta"]
        .into_iter()
        .filter(|m| modifiers.contains(m))
        .map(String::from)
        .collect::<Vec<_>>();
    out.push(if key.chars().count() == 1 {
        key.to_uppercase()
    } else {
        key.to_owned()
    });
    Some(out.join("+"))
}

fn available(s: &Value, binding: &str, window: &str, id: &str) -> bool {
    let reserved = items(&FIXTURES["KEYS_RESERVED_COMBOS"])
        .iter()
        .chain(items(&s["reservedCombos"]));
    if reserved
        .filter_map(|combo| normalize_key_combo(text(combo)))
        .any(|combo| combo == binding)
    {
        return false;
    }
    !s["actions"]
        .as_object()
        .expect("fixture actions")
        .iter()
        .any(|(owner, actions)| {
            items(actions)
                .iter()
                .any(|a| a["binding"] == binding && (owner != window || a["action"]["id"] != id))
        })
}

fn bindings(s: &Value, window: &str) -> Value {
    let list = items(&s["actions"][window])
        .iter()
        .filter_map(|a| {
            a["binding"]
                .as_str()
                .map(|key| json!({"actionId":a["action"]["id"],"key":key}))
        })
        .collect::<Vec<_>>();
    json!({"type":"keys.bindings","bindings":list})
}

fn register(c: &mut MockRouteContext<'_>, s: &mut Value) {
    let action = &c.message["action"];
    let id = text(&action["id"]);
    let invalid = json!({"actionId":id,"error":"invalid action"});
    if id.is_empty() || !action["label"].is_string() {
        return c.reply(invalid);
    }
    let window = c.window_id;
    if items(&s["actions"][window])
        .iter()
        .any(|a| a["action"]["id"] == id)
    {
        return c.reply(json!({"actionId":id,"error":"duplicate action ID"}));
    }
    let mut result = json!({"actionId":id});
    let mut record = json!({"action":action});
    if let Some(raw) = action.get("defaultKey") {
        let Some(binding) = normalize_key_combo(text(raw)) else {
            return c.reply(invalid);
        };
        if available(s, &binding, window, id) {
            result["binding"] = json!(binding);
            record["binding"] = json!(binding);
        }
    }
    if !s["actions"][window].is_array() {
        s["actions"][window] = json!([]);
    }
    s["actions"][window]
        .as_array_mut()
        .expect("initialized action list")
        .push(record);
    c.reply(result);
    c.push(bindings(s, window));
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, s: &mut Value) {
    let m = c.message;
    match c.route {
        "keys.registerAction" => register(c, s),
        "keys.unregisterAction" => {
            let Some(list) = s["actions"][c.window_id].as_array_mut() else {
                return;
            };
            let before = list.len();
            list.retain(|a| a["action"]["id"] != m["actionId"]);
            if list.len() < before {
                c.push(bindings(s, c.window_id));
            }
        }
        _ => {
            if !m["key"].is_string() || !m["code"].is_string() {
                return;
            }
            let history = s["forwarded"]
                .as_array_mut()
                .expect("forwarded key history");
            let mut item = json!({"windowId":c.window_id,"key":m["key"],"code":m["code"]});
            for key in ["ctrl", "alt", "shift", "meta"] {
                item[key] = json!(m[key] == true);
            }
            history.push(item);
            if history.len() > 256 {
                history.remove(0);
            }
        }
    }
}

pub(super) fn destroy(s: &mut Value, window: &str) {
    s["actions"]
        .as_object_mut()
        .expect("fixture actions")
        .remove(window);
    s["forwarded"]
        .as_array_mut()
        .expect("forwarded key history")
        .retain(|entry| entry["windowId"] != window);
}

impl MockService {
    /// Trigger a normalized shortcut in the selected window and return the delivered actions.
    pub fn press_key(&self, window: &str, combo: &str) -> Vec<String> {
        let Some(combo) = normalize_key_combo(combo) else {
            return vec![];
        };
        let e = self.mock.lock();
        items(&e.data["actions"][window])
            .iter()
            .filter(|record| record["binding"] == combo)
            .map(|record| text(&record["action"]["id"]).to_owned())
            .filter(|id| {
                e.mailbox
                    .push(window, json!({"type":"keys.action","actionId":id}))
            })
            .collect()
    }
    /// Change a binding or clear it with `None`. Reserved or already bound combos are refused.
    pub fn rebind(&self, window: &str, id: &str, combo: Option<&str>) -> bool {
        if self.domain() != "keys" {
            return false;
        }
        let mut e = self.mock.lock();
        let mut new_key = Value::Null;
        if let Some(raw) = combo {
            let Some(binding) = normalize_key_combo(raw) else {
                return false;
            };
            if !available(&e.data, &binding, window, id) {
                return false;
            }
            new_key = json!(binding);
        }
        let Some(entry) = e.data["actions"][window]
            .as_array_mut()
            .and_then(|list| list.iter_mut().find(|item| item["action"]["id"] == id))
        else {
            return false;
        };
        entry["binding"] = new_key;
        e.mailbox.push(window, bindings(&e.data, window))
    }
}
