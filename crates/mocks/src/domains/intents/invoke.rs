use super::{
    catalog::hex_id, mock_archetypes, mock_contracts_for, mock_intent_availability,
    mock_napplet_address, parse_mock_convention,
};
use crate::{
    MockRouteContext, MockService,
    handler::Mailbox,
    store::{items, text},
};
use serde_json::{Value, json};

fn valid_hint(hint: &Value) -> bool {
    let coordinate = text(&hint["address"])
        .strip_prefix("35129:")
        .and_then(|part| part.split_once(':'));
    coordinate
        .is_some_and(|(key, tag)| hex_id(key) && !tag.is_empty() && !tag.contains(['\n', '\r']))
        && hint.get("relays").is_none_or(|v| {
            v.as_array()
                .is_some_and(|relays| relays.iter().all(Value::is_string))
        })
}

fn valid_request(request: &Value) -> bool {
    let allowed = [
        "archetype",
        "action",
        "convention",
        "payload",
        "handler",
        "handlerHint",
        "behavior",
    ];
    request
        .as_object()
        .is_some_and(|map| map.keys().all(|key| allowed.contains(&key.as_str())))
        && parse_mock_convention(text(&request["convention"])).is_some_and(|(role, action)| {
            request["archetype"] == role && request["action"] == action
        })
        && request.get("handler").is_none_or(|v| !text(v).is_empty())
        && request.get("handlerHint").is_none_or(valid_hint)
        && request.get("behavior").is_none_or(|behavior| {
            behavior.as_object().is_some_and(|fields| {
                fields.iter().all(|(key, value)| {
                    matches!(key.as_str(), "focus" | "reuse") && value.is_boolean()
                })
            })
        })
}

// The deterministic chooser picks the first compatible row. A recommendation
// cannot override an explicit selector, the chooser or a compatible default.
fn resolve<'a>(request: &Value, state: &'a Value) -> Result<&'a str, &'static str> {
    if !valid_request(request) {
        return Err("invalid convention");
    }
    let role = text(&request["archetype"]);
    let mut supporting = Vec::new();
    let mut known = false;
    for app in items(&state["napplets"]) {
        let contracts = mock_contracts_for(app, role);
        known |= !contracts.is_empty();
        if contracts
            .iter()
            .any(|contract| contract["convention"] == request["convention"])
        {
            supporting.push(app);
        }
    }
    let Some(first) = supporting.first() else {
        return Err(if known {
            "unsupported convention"
        } else {
            "no handler"
        });
    };
    let by_id = |id: &Value| supporting.iter().find(|app| &app["id"] == id);
    let target = match request["handler"].as_str() {
        Some("choose") => first,
        Some("default") | None => by_id(&state["defaults"][role])
            .or_else(|| {
                let address = request["handlerHint"]["address"].as_str()?;
                supporting
                    .iter()
                    .find(|app| mock_napplet_address(app).as_deref() == Some(address))
            })
            .unwrap_or(first),
        Some(_) => by_id(&request["handler"]).ok_or("invoke rejected")?,
    };
    Ok(text(&target["id"]))
}

fn deliver(mailbox: &Mailbox, window: &str, record: &mut Value) {
    let event = json!({"type":"intent.deliver", "delivery":record["delivery"]});
    record["delivered"] = json!(mailbox.push(window, event));
}

fn invoke(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let request = &c.message["request"];
    let handler = match resolve(request, state) {
        Ok(id) => id,
        Err(error) => return c.reply(json!({"result":{"ok":false, "error":error}})),
    };
    c.reply(json!({"result":{
        "ok":true, "handler":handler, "archetype":request["archetype"],
        "action":request["action"], "convention":request["convention"],
    }}));
    // The test host attests the sender through bind_window. For an unbound
    // standalone sender Web synthesizes a catalog id from the host window id.
    let sender = state["windows"][c.window_id]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| format!("catalog-window-{}", c.window_id));
    let mut delivery = json!({
        "sender":sender, "archetype":request["archetype"], "action":request["action"],
        "convention":request["convention"],
    });
    if let Some(payload) = request.get("payload") {
        delivery["payload"] = payload.clone();
    }
    let mut record = json!({"target":handler, "delivery":delivery, "delivered":false});
    if let Some((window, _)) = state["windows"]
        .as_object()
        .expect("window bindings")
        .iter()
        .find(|(_, bound)| *bound == handler)
    {
        deliver(c.mailbox, window, &mut record);
    }
    state["deliveries"]
        .as_array_mut()
        .expect("intent deliveries")
        .push(record);
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let seen = state["seen"].as_array_mut().expect("known windows");
    if !seen.iter().any(|id| id == c.window_id) {
        seen.push(json!(c.window_id));
    }
    let napplets = items(&state["napplets"]);
    let availability = |role: &str| mock_intent_availability(napplets, role, &state["defaults"]);
    match c.route {
        "intent.available" => {
            let role = text(&c.message["archetype"]);
            let mut response = json!({"availability":availability(role)});
            if role.is_empty() {
                response["error"] = json!("invalid archetype");
            }
            c.reply(response);
        }
        "intent.handlers" => {
            let handlers = mock_archetypes(napplets)
                .into_iter()
                .map(availability)
                .collect::<Vec<_>>();
            c.reply(json!({"handlers":handlers}));
        }
        _ => invoke(c, state),
    }
}

impl MockService {
    /// Bind an intent recipient and flush its undelivered invocations through the current endpoint.
    /// Hosts must supply a trusted catalog selector for this registration.
    pub fn bind_window(&self, window_id: &str, catalog_id: &str) {
        if self.domain() != "intent" {
            return;
        }
        let mut engine = self.mock.lock();
        engine.data["windows"][window_id] = json!(catalog_id);
        let mailbox = engine.mailbox.clone();
        let deliveries = engine.data["deliveries"]
            .as_array_mut()
            .expect("intent deliveries");
        for record in deliveries {
            if record["delivered"] == false && record["target"] == catalog_id {
                deliver(&mailbox, window_id, record);
            }
        }
    }

    /// Set or clear a host preference. Intent broadcasts and returns the new
    /// availability. Catalog updates only subsequent snapshots and returns `None`.
    pub fn set_default(&self, archetype: &str, catalog_id: Option<&str>) -> Option<Value> {
        if !matches!(self.domain(), "catalog" | "intent") {
            return None;
        }
        let mut engine = self.mock.lock();
        let state = &mut engine.data;
        match catalog_id {
            Some(id) => state["defaults"][archetype] = json!(id),
            None => {
                state["defaults"]
                    .as_object_mut()
                    .expect("user preferences")
                    .remove(archetype);
            }
        }
        if self.domain() == "catalog" {
            return None;
        }
        let availability =
            mock_intent_availability(items(&state["napplets"]), archetype, &state["defaults"]);
        let event = json!({"type":"intent.changed", "availability":availability});
        for window in engine.mailbox.targets() {
            engine.mailbox.push(&window, event.clone());
        }
        Some(availability)
    }
}
