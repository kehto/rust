use super::{
    MockRouteContext, MockService, Value, bytes, create_session, disconnect, items, json, options,
    text,
};
use crate::FIXTURES;

fn uuid(value: &Value) -> String {
    let number = if let Some(s) = value.as_str() {
        let name = s.trim().to_lowercase();
        match name.as_str() {
            "generic_access" => 0x1800,
            "device_information" => 0x180a,
            "battery_service" => 0x180f,
            "battery_level" => 0x2a19,
            "client_characteristic_configuration" => 0x2902,
            _ => {
                let hex = name.strip_prefix("0x").unwrap_or(&name);
                if hex.len() != 4 || !hex.bytes().all(|n| n.is_ascii_hexdigit()) {
                    return name;
                }
                u32::from_str_radix(hex, 16).expect("four hex digits")
            }
        }
    } else if let Some(n) = value.as_u64().and_then(|n| u32::try_from(n).ok()) {
        n
    } else {
        return value.to_string();
    };
    format!("{number:08x}-0000-1000-8000-00805f9b34fb")
}

/// Resolve Bluetooth assigned numbers, known names and UUID strings.
/// Unknown names are trimmed and lowercased so they fail device lookup.
///
/// ```
/// use kehto_mocks::canonical_ble_uuid;
/// assert_eq!(canonical_ble_uuid("battery_level"), canonical_ble_uuid(0x2a19));
/// ```
pub fn canonical_ble_uuid(value: impl Into<Value>) -> String {
    uuid(&value.into())
}

fn canonical_id(value: &Value) -> Option<String> {
    let id = uuid(value);
    let valid = id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        });
    valid.then_some(id)
}

fn fixture_characteristic(ch: &Value) -> Option<Value> {
    let id = canonical_id(&ch["uuid"])?;
    let mut props = json!({});
    for key in [
        "read",
        "write",
        "writeWithoutResponse",
        "notify",
        "indicate",
    ] {
        if let Some(flag) = ch["properties"][key].as_bool() {
            props[key] = json!(flag);
        }
    }
    let data = bytes(&ch["value"]).unwrap_or_default();
    Some(json!({"uuid": id, "properties": props, "value": data}))
}

// A custom GATT fixture is host input. Canonicalize UUIDs and retain only
// the characteristic properties and bytes that NAP-BLE can report.
pub(super) fn configure(device: &mut Value, input: &Value) {
    let services: Vec<_> = items(&input["services"])
        .iter()
        .filter_map(|service| {
            let id = canonical_id(&service["uuid"])?;
            let characteristics: Vec<_> = items(&service["characteristics"])
                .iter()
                .filter_map(fixture_characteristic)
                .collect();
            Some(json!({"uuid": id, "characteristics": characteristics}))
        })
        .collect();
    device["services"] = json!(services);
    for key in ["id", "name"] {
        if let Some(s) = input[key].as_str() {
            device[key] = json!(s);
        }
    }
}

fn matches(device: &Value, f: &Value) -> bool {
    f.is_object()
        && items(&f["manufacturerData"]).is_empty()
        && items(&f["serviceData"]).is_empty()
        && f.get("name").is_none_or(|name| name == &device["name"])
        && f.get("namePrefix").is_none_or(|p| {
            p.as_str()
                .is_some_and(|s| text(&device["name"]).starts_with(s))
        })
        && f.get("services").is_none_or(Value::is_array)
        && items(&f["services"]).iter().all(|v| {
            items(&device["services"])
                .iter()
                .any(|s| s["uuid"] == uuid(v))
        })
}

pub(super) fn open(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let req = &c.message["request"];
    let all = req["acceptAllDevices"] == true;
    let include = items(&req["filters"]);
    let exclude = items(&req["exclusionFilters"]);
    if ["filters", "exclusionFilters", "optionalServices"]
        .iter()
        .any(|k| req.get(k).is_some_and(|v| !v.is_array()))
        || (all && (req.get("filters").is_some() || req.get("exclusionFilters").is_some()))
        || (!all && include.is_empty())
    {
        return c.fail("open failed");
    }
    // The test chooser grants this device's full synthetic GATT table, including optional services.
    let d = &state["device"];
    if (!all && !include.iter().any(|f| matches(d, f))) || exclude.iter().any(|f| matches(d, f)) {
        return c.fail("device unavailable");
    }
    let services: Vec<_> = items(&d["services"]).iter().map(|s| &s["uuid"]).collect();
    let device = json!({"id":d["id"],"name":d["name"],"services":services});
    let id = create_session(c, state, "ble", json!({"subscriptions":[],"values":{}}));
    c.reply(json!({"session":{"id":id,"state":"open","device":device}}));
}

fn services(device: &Value) -> Value {
    items(&device["services"])
        .iter()
        .map(|s| {
            let chars: Vec<_> = items(&s["characteristics"])
                .iter()
                .map(|ch| json!({"uuid":ch["uuid"],"properties":ch["properties"]}))
                .collect();
            json!({"uuid":s["uuid"],"characteristics":chars})
        })
        .collect()
}

const UNSUPPORTED: &str = "operation not supported";

struct Target {
    wire: Value,
    characteristic: Value,
}

impl Target {
    fn resolve(device: &Value, target: &Value) -> Result<Self, &'static str> {
        let service = uuid(&target["service"]);
        let characteristic = uuid(&target["characteristic"]);
        let gatt = items(&device["services"])
            .iter()
            .find(|s| s["uuid"] == service)
            .ok_or("service not found")?;
        let ch = items(&gatt["characteristics"])
            .iter()
            .find(|ch| ch["uuid"] == characteristic)
            .ok_or("characteristic not found")?;
        let mut result = Self {
            wire: json!({"service":service,"characteristic":characteristic}),
            characteristic: ch.clone(),
        };
        if let Some(value) = target.get("descriptor") {
            let descriptor = uuid(value);
            if FIXTURES["MOCK_BLE_UUIDS"]["cccd"] != descriptor || !result.notifies() {
                return Err("descriptor not found");
            }
            result.wire["descriptor"] = json!(descriptor);
        }
        Ok(result)
    }

    fn key(&self) -> &str {
        text(&self.wire["characteristic"])
    }

    fn notifies(&self) -> bool {
        let p = &self.characteristic["properties"];
        p["notify"] == true || p["indicate"] == true
    }

    fn writable(&self, mode: &Value) -> bool {
        if self.wire.get("descriptor").is_some() {
            return false;
        }
        let p = &self.characteristic["properties"];
        match text(mode) {
            "with-response" => p["write"] == true,
            "without-response" => p["writeWithoutResponse"] == true,
            _ => p["write"] == true || p["writeWithoutResponse"] == true,
        }
    }
}

fn notify(id: &str, service: &Value, characteristic: &Value, data: &[u8]) -> Value {
    let target = json!({"service":service,"characteristic":characteristic});
    json!({"type":"ble.event","event":{"type":"notification","sessionId":id,"target":target,"data":data}})
}

fn write(c: &mut MockRouteContext<'_>, record: &mut Value, t: &Target) {
    let Some(data) = bytes(&c.message["data"]) else {
        return c.fail("invalid data");
    };
    let mode = &c.message["options"]["response"];
    if !t.writable(mode) {
        return c.fail(UNSUPPORTED);
    }
    let mut entry = json!({"target":t.wire,"data":data});
    if mode.is_string() {
        entry["response"] = mode.clone();
    }
    record["writes"]
        .as_array_mut()
        .expect("BLE write log")
        .push(entry);
    record["values"][t.key()] = json!(data);
    c.reply(json!({}));
    let ids = &FIXTURES["MOCK_BLE_UUIDS"];
    if options(c.options, "ble")["echo"] != false
        && ids["uartTx"] == t.key()
        && items(&record["subscriptions"]).contains(&ids["uartRx"])
    {
        c.push(notify(
            text(&record["id"]),
            &t.wire["service"],
            &ids["uartRx"],
            &data,
        ));
    }
}

pub(super) fn attribute(c: &mut MockRouteContext<'_>, state: &mut Value, id: &str) {
    if c.route == "ble.services" {
        return c.reply(json!({"services":services(&state["device"])}));
    }
    let target = &c.message["target"];
    if c.route == "ble.subscribe" && target.get("descriptor").is_some() {
        return c.fail(UNSUPPORTED);
    }
    let t = match Target::resolve(&state["device"], target) {
        Ok(t) => t,
        Err(reason) => return c.fail(reason),
    };
    let record = &mut state["sessions"][id];
    let subs = record["subscriptions"]
        .as_array_mut()
        .expect("BLE subscriptions");
    let subscribed = subs.contains(&t.wire["characteristic"]);
    match c.route {
        "ble.read" => {
            if t.wire.get("descriptor").is_some() {
                return c.reply(json!({"data":[u8::from(subscribed),0]}));
            }
            if t.characteristic["properties"]["read"] != true {
                return c.fail(UNSUPPORTED);
            }
            let data = record["values"]
                .get(t.key())
                .unwrap_or(&t.characteristic["value"]);
            c.reply(json!({"data":data}));
        }
        "ble.write" => write(c, record, &t),
        "ble.subscribe" => {
            if !t.notifies() {
                return c.fail(UNSUPPORTED);
            }
            if !subscribed {
                subs.push(t.wire["characteristic"].clone());
            }
            c.reply(json!({}));
        }
        _ => {
            subs.retain(|v| v != t.key());
            c.reply(json!({}));
        }
    }
}

fn characteristic(device: &Value, value: &Value) -> Option<Value> {
    if value.is_object() {
        return Some(Target::resolve(device, value).ok()?.wire);
    }
    let id = uuid(value);
    items(&device["services"])
        .iter()
        .find(|s| {
            items(&s["characteristics"])
                .iter()
                .any(|ch| ch["uuid"] == id)
        })
        .map(|s| json!({"service":s["uuid"],"characteristic":id}))
}

impl MockService {
    /// Emit a subscribed notification by characteristic UUID or full GATT target.
    pub fn ble_notify(&self, session_id: &str, attribute: impl Into<Value>, data: &[u8]) -> bool {
        if self.domain() != "ble" {
            return false;
        }
        let e = self.mock.lock();
        let record = &e.data["sessions"][session_id];
        let Some(t) = characteristic(&e.data["device"], &attribute.into()) else {
            return false;
        };
        let uuid = &t["characteristic"];
        record["state"] == "open"
            && items(&record["subscriptions"]).contains(uuid)
            && e.mailbox.push(
                text(&record["windowId"]),
                notify(session_id, &t["service"], uuid, data),
            )
    }
    /// Close a BLE session, clear subscriptions and notify the owner once.
    pub fn ble_disconnect(&self, session_id: &str, reason: Option<&str>) -> bool {
        disconnect(self, "ble", session_id, reason)
    }
}
