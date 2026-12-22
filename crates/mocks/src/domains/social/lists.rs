//! NAP-LISTS (draft PR 68, 7cf00cd). This simulated store supports the
//! advertised public items. It never writes private values as cleartext.

use super::{publish, result};
use crate::{
    FIXTURES, MockRouteContext,
    store::{items, text},
};
use serde_json::{Value, json};

struct List<'a> {
    row: &'static Value,
    identifier: Option<&'a str>,
}

fn error(code: &str, reason: impl AsRef<str>) -> Value {
    json!({"ok":false,"error":code,"reason":reason.as_ref()})
}

fn resolve(reference: &Value) -> Result<List<'_>, Value> {
    if !reference.is_object() {
        return Err(error(
            "invalid-list-ref",
            "list must be an object with kind or type",
        ));
    }
    let (label, kind, name) = match (reference.get("kind"), reference.get("type")) {
        (Some(kind), None) => {
            if !kind.is_i64() && !kind.is_u64() {
                return Err(error("invalid-list-ref", "kind must be an integer"));
            }
            (format!("kind {kind}"), kind.as_u64(), None)
        }
        (None, Some(value)) => {
            let name = value
                .as_str()
                .ok_or_else(|| error("invalid-list-ref", "type must be a string"))?;
            (
                format!("type {name}"),
                (name == "read-write-relays").then_some(10002),
                Some(name),
            )
        }
        _ => {
            return Err(error(
                "invalid-list-ref",
                "exactly one of kind or type is required",
            ));
        }
    };
    let support = &FIXTURES["MOCK_LIST_SUPPORT"];
    let rows: Vec<_> = items(support)
        .iter()
        .filter(|row| kind == row["kind"].as_u64() || name == row["type"].as_str())
        .collect();
    let row = match rows.as_slice() {
        [one] => *one,
        [] => {
            let mut failure = error("unsupported-list", format!("list {label} is not supported"));
            failure["supported"] = support.clone();
            return Err(failure);
        }
        _ => {
            let mut failure = error(
                "ambiguous-list",
                format!("{label} maps to several kinds; retry with kind"),
            );
            failure["supported"] = json!(rows);
            return Err(failure);
        }
    };
    let identifier = if row["addressable"] == true {
        let identifier = text(&reference["identifier"]);
        if identifier.is_empty() {
            return Err(error(
                "missing-identifier",
                format!(
                    "{} is addressable and requires identifier",
                    text(&row["type"])
                ),
            ));
        }
        Some(identifier)
    } else {
        None
    };
    Ok(List { row, identifier })
}

fn tag_name<'a>(row: &Value, item_type: &'a str) -> &'a str {
    match item_type {
        "pubkey" => "p",
        "event" => "e",
        "address" => "a",
        "hashtag" => "t",
        "url" => "r",
        "relay" if row["kind"] == 10002 => "r",
        name => name,
    }
}

fn relay_url(value: &str) -> bool {
    value.split_once("://").is_some_and(|(scheme, host)| {
        (scheme.eq_ignore_ascii_case("ws") || scheme.eq_ignore_ascii_case("wss"))
            && !host.is_empty()
            && !host.contains(char::is_whitespace)
    })
}

fn item_tag(row: &Value, item: &Value) -> Result<Value, Value> {
    if !item.is_object() {
        return Err(error("invalid-item", "item must be an object"));
    }
    let kind = text(&item["itemType"]);
    if !items(&row["supportedItemTypes"]).contains(&item["itemType"]) {
        let label = match item.get("itemType") {
            Some(Value::String(value)) => value.clone(),
            Some(value) => value.to_string(),
            None => "undefined".to_owned(),
        };
        return Err(error(
            "unsupported-item",
            format!("{} does not accept itemType {label}", text(&row["type"])),
        ));
    }
    let value = text(&item["value"]);
    if value.is_empty() {
        return Err(error("invalid-item", "value must be a non-empty string"));
    }
    if item["visibility"] == "private" {
        return Err(error(
            "private-items-unsupported",
            "the mock cannot NIP-44 encrypt private items",
        ));
    }
    if item.get("visibility").is_some_and(|v| v != "public") {
        return Err(error(
            "invalid-item",
            "visibility must be public or private",
        ));
    }
    if kind == "relay" && !relay_url(value) {
        return Err(error(
            "invalid-item",
            "relay items must be ws:// or wss:// URLs",
        ));
    }
    let marker = text(&item["marker"]);
    if item.get("marker").is_some()
        && (kind != "relay" || !matches!(marker, "read" | "write" | "read-write"))
    {
        return Err(error(
            "invalid-item",
            "marker is only valid for relay items",
        ));
    }
    if item.get("relay").is_some_and(|hint| !hint.is_string()) {
        return Err(error("invalid-item", "relay hint must be a string"));
    }

    // Public mock identity is tag name plus value. Only person, event and
    // address references carry a relay hint. Label is advisory in this mock.
    let name = tag_name(row, kind);
    let hint = text(&item["relay"]);
    Ok(
        if row["kind"] == 10002 && matches!(marker, "read" | "write") {
            json!([name, value, marker])
        } else if matches!(name, "p" | "e" | "a") && !hint.is_empty() {
            json!([name, value, hint])
        } else {
            json!([name, value])
        },
    )
}

fn initial_tags(list: &List<'_>, options: &Value) -> Vec<Value> {
    let mut tags = vec![];
    if let Some(id) = list.identifier {
        tags.push(json!(["d", id]));
    }
    for key in ["title", "description", "image"] {
        if let Some(value) = options[key].as_str() {
            tags.push(json!([key, value]));
        }
    }
    tags
}

fn apply(tags: &mut Vec<Value>, tag: Value, add: bool, relay_list: bool) -> bool {
    let matches = |existing: &Value| existing[0] == tag[0] && existing[1] == tag[1];
    if add {
        if tags.iter().any(matches) {
            return false;
        }
        tags.push(tag);
        return true;
    }

    let mut changed = false;
    tags.retain_mut(|existing| {
        if !matches(existing) {
            return true;
        }
        if relay_list && let Some(marker) = tag[2].as_str() {
            if existing.get(2).is_none() {
                let opposite = if marker == "read" { "write" } else { "read" };
                *existing = json!(["r", tag[1], opposite]);
                changed = true;
                return true;
            }
            if existing[2] != marker {
                return true;
            }
        }
        changed = true;
        false
    });
    changed
}

pub(super) fn handle(c: &MockRouteContext<'_>, state: &mut Value) -> Result<Value, Value> {
    if c.route == "lists.supported" {
        return Ok(json!({"lists":FIXTURES["MOCK_LIST_SUPPORT"]}));
    }
    let author = text(&state["user"]);
    if author.is_empty() {
        return Err(error("not-signed-in", "no shell user is connected"));
    }
    let list = resolve(&c.message["list"])?;
    let raw = items(&c.message["items"]);
    if raw.is_empty() {
        return Err(error("invalid-item", "items must be a non-empty array"));
    }
    // Validate the entire batch before allocating a replacement event.
    let edits = raw
        .iter()
        .map(|item| item_tag(list.row, item))
        .collect::<Result<Vec<_>, _>>()?;
    let kind = list.row["kind"].as_u64().expect("bundled list kind");
    let current = c.store.latest(kind, author, list.identifier);
    let add = c.route == "lists.add";
    let options = &c.message["options"];
    let mut tags = match &current {
        Some(event) => items(&event["tags"]).to_vec(),
        None if add && options["create"] == true => initial_tags(&list, options),
        None => {
            let hint = if add {
                "; pass options.create to create it"
            } else {
                ""
            };
            return Err(error(
                "list-not-found",
                format!("{} does not exist{hint}", text(&list.row["type"])),
            ));
        }
    };
    let mut changed = 0;
    for tag in edits {
        changed += usize::from(apply(&mut tags, tag, add, kind == 10002));
    }
    let existing = current.unwrap_or_default();
    let mut response = if changed == 0 {
        result(&existing)
    } else {
        result(&publish(c, state, kind, tags, text(&existing["content"])))
    };
    response[if add { "added" } else { "removed" }] = json!(changed);
    response["skipped"] = json!(raw.len() - changed);
    Ok(response)
}
