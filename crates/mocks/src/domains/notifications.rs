//! Notification ownership follows the authenticated document, including channel names.
use super::{forget, increment, remember};
use crate::{
    MockRouteContext, MockService,
    store::{items, text},
};
use serde_json::{Value, json};

const PRIORITIES: [&str; 4] = ["low", "normal", "high", "urgent"];

fn register(c: &MockRouteContext<'_>, state: &mut Value) {
    let m = c.message;
    let (Some(channel), Some(label)) = (m["channelId"].as_str(), m["label"].as_str()) else {
        return;
    };
    let mut entry = json!({"channelId":channel,"label":label});
    if m["description"].is_string() {
        entry["description"] = m["description"].clone();
    }
    if PRIORITIES.contains(&text(&m["defaultPriority"])) {
        entry["defaultPriority"] = m["defaultPriority"].clone();
    }
    state["channels"][c.window_id][channel] = entry;
}

fn actions(message: &Value) -> Option<Vec<Value>> {
    let Some(value) = message.get("actions") else {
        return Some(vec![]);
    };
    let mut parsed = Vec::new();
    for action in value.as_array()? {
        let id = action["id"].as_str()?;
        let label = action["label"].as_str()?;
        if parsed.len() < 3 {
            parsed.push(json!({"id":id,"label":label}));
        }
    }
    Some(parsed)
}

fn send(c: &mut MockRouteContext<'_>, state: &mut Value, granted: bool) {
    if !granted {
        return c.fail("permission denied");
    }
    let m = c.message;
    let priority = m.get("priority").map_or("normal", text);
    if text(&m["title"]).is_empty() || !PRIORITIES.contains(&priority) {
        return c.fail("invalid notification");
    }
    let Some(actions) = actions(m) else {
        return c.fail("invalid notification");
    };
    if let Some(value) = m.get("channel")
        && !value
            .as_str()
            .is_some_and(|id| state["channels"][c.window_id].get(id).is_some())
    {
        return c.fail("invalid channel");
    }
    let id = format!("shell-{}", increment(&mut state["counter"]));
    let mut record = json!({
        "notificationId": id,
        "windowId": c.window_id,
        "title": m["title"],
        "actions": actions,
        "priority": priority,
        "createdAt": c.now_ms
    });
    for field in ["body", "icon", "channel"] {
        if m[field].is_string() {
            record[field] = m[field].clone();
        }
    }
    state["notifications"][&id] = record;
    c.reply(json!({"notificationId":id}));
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let opts = c.options.overrides.get("notify").unwrap_or(&Value::Null);
    let granted = opts["grantPermission"] != false;
    if remember(&mut state["controlsSent"], c.window_id) {
        let controls = opts
            .get("controls")
            .cloned()
            .unwrap_or_else(|| json!(["toasts", "badges", "actions", "channels"]));
        c.push(json!({"type":"notify.controls","controls":controls}));
    }
    match c.route {
        "notify.send" => send(c, state, granted),
        "notify.dismiss" => {
            let id = text(&c.message["notificationId"]);
            if state["notifications"][id]["windowId"] == c.window_id {
                state["notifications"]
                    .as_object_mut()
                    .expect("notification map")
                    .remove(id);
            }
        }
        "notify.badge" => {
            let count = &c.message["count"];
            let number = count.as_f64().or_else(|| text(count).parse::<f64>().ok());
            if let Some(n) = number.filter(|x| x.is_finite()) {
                state["badges"][c.window_id] = json!(n as u64);
            }
        }
        "notify.channel.register" => register(c, state),
        _ => c.push(json!({
            "type": "notify.permission.result",
            "id": text(&c.message["id"]),
            "granted": granted
        })),
    }
}

pub(super) fn destroy(state: &mut Value, window: &str) {
    state["notifications"]
        .as_object_mut()
        .expect("notification map")
        .retain(|_, entry| entry["windowId"] != window);
    for field in ["badges", "channels"] {
        state[field]
            .as_object_mut()
            .expect("per-window records")
            .remove(window);
    }
    forget(&mut state["controlsSent"], window);
}

impl MockService {
    /// Simulate a click, an action ID or a dismissal. A structured dismissal may include a reason.
    pub fn interact(&self, notification_id: &str, interaction: impl Into<Value>) -> bool {
        self.interact_with(notification_id, interaction.into())
    }

    fn interact_with(&self, notification_id: &str, action: Value) -> bool {
        if self.domain() != "notify" {
            return false;
        }
        let mut engine = self.mock.lock();
        let entry = &engine.data["notifications"][notification_id];
        let Some(window) = entry["windowId"].as_str().map(str::to_owned) else {
            return false;
        };
        let kind = match action.as_str() {
            Some(value @ ("clicked" | "dismissed")) => value,
            Some(_) => "action",
            None => text(&action["type"]),
        };
        let mut message = json!({"type":format!("notify.{kind}"),"notificationId":notification_id});
        match kind {
            "clicked" => {}
            "action" => {
                let id = action.as_str().unwrap_or_else(|| text(&action["actionId"]));
                if !items(&entry["actions"]).iter().any(|a| a["id"] == id) {
                    return false;
                }
                message["actionId"] = json!(id);
            }
            "dismissed" => {
                if action["reason"].is_string() {
                    message["reason"] = action["reason"].clone();
                }
                engine.data["notifications"]
                    .as_object_mut()
                    .expect("notification map")
                    .remove(notification_id);
            }
            _ => return false,
        }
        engine.mailbox.push(&window, message)
    }
}
