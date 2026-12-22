//! NAP-HASHTREE draft 73 at 67997706. As in @kehto/mocks, the object
//! labels, CHK values, mutable root events and signatures are synthetic.
//! Real SHA-256 digests separately protect the bytes served by this fixture.

mod jobs;
mod read;
mod write;
pub(crate) use jobs::{advance_clock, destroy};
pub(in crate::domains::objects) use read::initial;

use crate::{MockRouteContext, store::text};
use serde_json::{Value, json};

type Outcome<T = Value> = Result<T, &'static str>;

fn options<'a>(c: &MockRouteContext<'a>) -> &'a Value {
    c.options.overrides.get("hashtree").unwrap_or(&Value::Null)
}

fn signed_in(c: &MockRouteContext<'_>) -> bool {
    options(c)["signedIn"] != false
}

fn limit(c: &MockRouteContext<'_>, name: &str) -> u64 {
    options(c)["capabilities"][name].as_u64().unwrap_or(1 << 20)
}

fn capabilities(c: &MockRouteContext<'_>) -> Value {
    let mut defaults = json!({
        "canReadImmutable":true, "canResolveMutable":true,"canWrite":true,
        "canPublishRoots":true, "canPin":true, "canImportRuntimeFiles":true,
        "canExportRuntimeFiles":true, "supportsFips":false,"supportsBlossom":true,
        "supportsLocalStore":true,"maxReadBytes":1<<20,"maxWriteBytes":1<<20
    });
    if let Some(overrides) = options(c)["capabilities"].as_object() {
        for (key, value) in overrides {
            defaults[key] = value.clone();
        }
    }
    defaults
}

fn failure(route: &str, code: &str) -> Value {
    let mut result = match code {
        "invalid-identifier" => json!({"ok":false,"error":"invalid-ref"}),
        "invalid-bytes" => {
            json!({"ok":false,"error":"invalid-request","reason":"data must be bytes"})
        }
        _ => json!({"ok":false,"error":code}),
    };
    if code == "invalid-identifier" && route == "hashtree.resolve" {
        result["reason"] = "identifier must be npub or hex".into();
    }
    if route == "hashtree.list" {
        result["entries"] = json!([]);
    }
    result
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let id = text(&c.message["id"]);
    if id.is_empty() || c.is_pending(id) {
        return;
    }
    let route = c.route;
    match route {
        "hashtree.capabilities" => c.reply(json!({"capabilities":capabilities(c)})),
        "hashtree.pins" => c.reply(json!({"pins":items_for_window(state,c.window_id)})),
        "hashtree.job" | "hashtree.cancel" => jobs::status(c, state),
        "hashtree.importFiles" | "hashtree.exportFiles" => {
            let ack = jobs::start(c, state).unwrap_or_else(|code| failure(route, code));
            c.reply(json!({"ack":ack}));
        }
        _ => {
            let result = match route {
                "hashtree.putBytes" => write::put_bytes(c, state),
                "hashtree.putTree" => write::put_tree(c, state),
                "hashtree.publishRoot" => write::publish_root(c, state),
                "hashtree.pin" => pin(c, state),
                "hashtree.unpin" => unpin(c, state),
                "hashtree.pickFiles" => jobs::pick(c, state),
                "hashtree.parseRef" | "hashtree.resolve" | "hashtree.stat" | "hashtree.list"
                | "hashtree.read" => read::read(c, state),
                _ => Err("unsupported"),
            }
            .unwrap_or_else(|code| failure(route, code));
            c.reply(json!({"result":result}));
        }
    }
}

// NAP-HASHTREE scopes pins to the requesting endpoint. The web mock's
// global pin list would let another window inspect and remove those pins.
fn items_for_window<'a>(state: &'a Value, window: &str) -> &'a [Value] {
    crate::store::items(&state["pins"][window])
}

fn save_pin(c: &MockRouteContext<'_>, state: &mut Value, mut pin: Value) -> Value {
    pin["createdAt"] = (c.now_ms / 1000).into();
    let mut pins = items_for_window(state, c.window_id).to_vec();
    if let Some(existing) = pins.iter_mut().find(|p| p["ref"] == pin["ref"]) {
        *existing = pin.clone();
    } else {
        pins.push(pin.clone());
    }
    state["pins"][c.window_id] = pins.into();
    pin
}

fn pin_at(c: &MockRouteContext<'_>, state: &mut Value, cid: &Value, size: u64) {
    save_pin(
        c,
        state,
        json!({"ref":cid["nhash"],"cid":cid,"bytesStored":size}),
    );
}

fn pin(c: &MockRouteContext<'_>, state: &mut Value) -> Outcome {
    let request = &c.message["request"];
    let location = read::locate(c, state, text(&request["ref"]))?;
    let size = read::size(location.node);
    let mut pin = json!({"ref":request["ref"],"cid":location.root["cid"],"bytesStored":size});
    if !text(&request["label"]).is_empty() {
        pin["label"] = request["label"].clone();
    }
    Ok(json!({"ok":true,"pin":save_pin(c,state,pin)}))
}

fn unpin(c: &MockRouteContext<'_>, state: &mut Value) -> Outcome {
    let pins = state["pins"]
        .get_mut(c.window_id)
        .and_then(Value::as_array_mut)
        .ok_or("not-found")?;
    let index = pins
        .iter()
        .position(|p| p["ref"] == c.message["ref"])
        .ok_or("not-found")?;
    Ok(json!({"ok":true,"pin":pins.remove(index)}))
}

#[cfg(test)]
mod tests;
