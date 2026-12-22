//! NAP-CONFIG PR 14 (bed9cb5b). The mock keeps ephemeral document-scoped
//! values and discards them at teardown. It never trusts a caller-supplied
//! identity, consults a URL or writes to persistent host storage.
use super::{forget, remember};
use crate::{
    FIXTURES, MockRouteContext, MockService,
    store::{items, text},
};
use serde_json::{Value, json};

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

fn invalid(code: &str, error: impl Into<String>) -> Value {
    json!({"ok":false,"code":code,"error":error.into()})
}

fn valid_version(v: &Value) -> bool {
    v.as_u64().is_some_and(|n| n <= MAX_SAFE_INTEGER)
}

fn validate_node(node: &Value, depth: usize, path: &str) -> Result<(), Value> {
    let Some(fields) = node.as_object() else {
        return Err(invalid(
            "invalid-schema",
            format!("{path} must be an object schema"),
        ));
    };
    for field in fields.keys() {
        let code = match field.as_str() {
            "$ref" | "$defs" | "definitions" => "ref-not-allowed",
            "pattern" => "pattern-not-allowed",
            "oneOf"
            | "anyOf"
            | "allOf"
            | "not"
            | "if"
            | "then"
            | "else"
            | "patternProperties"
            | "propertyNames"
            | "dependencies"
            | "dependentSchemas"
            | "unevaluatedProperties" => "invalid-schema",
            _ => continue,
        };
        return Err(invalid(
            code,
            format!("JSON Schema `{field}` keyword is not permitted in the Core Subset at {path}"),
        ));
    }
    let kind = text(&node["type"]);
    if !matches!(
        kind,
        "object" | "array" | "string" | "boolean" | "integer" | "number"
    ) {
        return Err(invalid(
            "invalid-schema",
            format!("{path} has an unsupported or missing type"),
        ));
    }
    if node["x-napplet-secret"] == true && node.get("default").is_some() {
        return Err(invalid(
            "secret-with-default",
            format!("{path} combines x-napplet-secret with default"),
        ));
    }
    if kind == "object" {
        if depth > 4 {
            return Err(invalid(
                "schema-too-deep",
                format!("{path} exceeds the four-level object depth limit"),
            ));
        }
        if let Some(properties) = node.get("properties") {
            let Some(properties) = properties.as_object() else {
                return Err(invalid(
                    "invalid-schema",
                    format!("{path}.properties must be an object"),
                ));
            };
            for (key, child) in properties {
                validate_node(child, depth + 1, &format!("{path}.{key}"))?;
            }
        }
    }
    if kind == "array" {
        if !node["items"].is_object() {
            return Err(invalid(
                "invalid-schema",
                format!("{path}.items must be one homogeneous schema"),
            ));
        }
        if matches!(text(&node["items"]["type"]), "object" | "array") {
            return Err(invalid(
                "invalid-schema",
                format!("{path} arrays may contain primitives only"),
            ));
        }
        validate_node(&node["items"], depth, &format!("{path}[]"))?;
    }
    Ok(())
}

fn draft_supported(v: &Value) -> bool {
    let url = text(v);
    let Some(("http" | "https", resource)) = url.split_once("://") else {
        return false;
    };
    let Some(name) = resource.strip_prefix("json-schema.org/") else {
        return false;
    };
    matches!(
        name.strip_suffix('#').unwrap_or(name),
        "draft-7/schema" | "draft-07/schema" | "draft/2019-09/schema" | "draft/2020-12/schema"
    )
}

/// Validate the bounded schema subset and return a registration result without its type or ID.
pub fn validate_mock_config_schema(schema: &Value) -> Value {
    if schema["type"] != "object" {
        return invalid("invalid-schema", "schema root must be of type `object`");
    }
    if schema.get("$schema").is_some_and(|v| !draft_supported(v)) {
        return invalid("unsupported-draft", "schema draft is not supported");
    }
    if schema.get("$version").is_some_and(|v| !valid_version(v)) {
        return invalid("invalid-schema", "$version must be a non-negative integer");
    }
    match validate_node(schema, 0, "$") {
        Ok(()) => json!({"ok":true}),
        Err(error) => error,
    }
}

fn within(n: f64, min: &Value, max: &Value) -> bool {
    min.as_f64().is_none_or(|x| n >= x) && max.as_f64().is_none_or(|x| n <= x)
}

fn conforms(node: &Value, value: &Value) -> bool {
    if node["enum"]
        .as_array()
        .is_some_and(|array| !array.contains(value))
    {
        return false;
    }
    match text(&node["type"]) {
        "string" => value.as_str().is_some_and(|s| {
            within(
                s.encode_utf16().count() as f64,
                &node["minLength"],
                &node["maxLength"],
            )
        }),
        "number" | "integer" => value.as_f64().is_some_and(|n| {
            (node["type"] == "number" || n.fract() == 0.0 && n.abs() <= MAX_SAFE_INTEGER as f64)
                && within(n, &node["minimum"], &node["maximum"])
        }),
        "boolean" => value.is_boolean(),
        "array" => value.as_array().is_some_and(|a| {
            within(a.len() as f64, &node["minItems"], &node["maxItems"])
                && a.iter().all(|v| conforms(&node["items"], v))
        }),
        _ => false,
    }
}

fn resolve(node: &Value, input: &Value, inherited: &Value) -> Value {
    let mut output = json!({});
    for (key, child) in node["properties"].as_object().into_iter().flatten() {
        let prior = node["default"].get(key).or_else(|| inherited.get(key));
        if child["type"] == "object" {
            if child["x-napplet-secret"] == true && !input[key].is_object() {
                continue;
            }
            let nested = resolve(child, &input[key], prior.unwrap_or(&Value::Null));
            if items(&child["required"])
                .iter()
                .all(|k| nested.get(text(k)).is_some())
            {
                output[key] = nested;
            }
        } else if let Some(valid) = input.get(key).filter(|v| conforms(child, v)) {
            output[key] = valid.clone();
        } else if child["x-napplet-secret"] != true
            && let Some(value) = child
                .get("default")
                .or(prior)
                .filter(|v| conforms(child, v))
        {
            output[key] = value.clone();
        }
    }
    output
}

/// Resolve validated values, then declared defaults, then inherited defaults.
/// Unset secrets and properties outside the current schema are omitted.
pub fn resolve_mock_config_values(schema: &Value, persisted: &Value) -> Value {
    if validate_mock_config_schema(schema)["ok"] != true {
        return json!({});
    }
    resolve(schema, persisted, &Value::Null)
}

fn has_section(schema: &Value, section: &str) -> bool {
    schema["properties"]
        .as_object()
        .into_iter()
        .flatten()
        .any(|(_, child)| {
            child["x-napplet-section"] == section
                || (child["type"] == "object" && has_section(child, section))
        })
}

fn register(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let window = c.window_id;
    let schema = &c.message["schema"];
    let result = validate_mock_config_schema(schema);
    if result["ok"] != true {
        return c.reply(result);
    }
    let version = c
        .message
        .get("version")
        .filter(|v| !v.is_null())
        .or_else(|| schema.get("$version"));
    if version.is_some_and(|v| !valid_version(v)) {
        return c.reply(invalid(
            "invalid-schema",
            "version must be a non-negative integer",
        ));
    }
    let mut record = json!({"schema":schema});
    if let Some(version) = version {
        if state["schemas"][window]["version"].as_u64() > version.as_u64() {
            return c.reply(invalid(
                "version-conflict",
                "schema version cannot move backwards",
            ));
        }
        record["version"] = version.clone();
    }
    state["schemas"][window] = record;
    // Discard orphaned secrets when registering a new schema. Defaults are
    // resolved on each read and are never treated as explicit secret values.
    if let Some(store) = state["stores"].get_mut(window) {
        retain_explicit(schema, store);
    }
    c.reply(result);
    if items(&state["subscribers"]).iter().any(|id| id == window) {
        values(c, state, false);
    }
}

fn retain_explicit(schema: &Value, values: &mut Value) {
    if let Some(map) = values.as_object_mut() {
        map.retain(|name, value| {
            let node = &schema["properties"][name];
            if node["type"] == "object" && value.is_object() {
                retain_explicit(node, value);
                true
            } else {
                conforms(node, value)
            }
        });
    }
}

fn values(c: &mut MockRouteContext<'_>, state: &mut Value, correlated: bool) {
    let window = c.window_id;
    if state["stores"].get(window).is_none() {
        let store = c
            .options
            .overrides
            .get("config")
            .and_then(|v| v.get("values"))
            .unwrap_or(&FIXTURES["MOCK_CONFIG_VALUES"]);
        state["stores"][window] = store.clone();
    }
    let resolved = resolve(
        &state["schemas"][window]["schema"],
        &state["stores"][window],
        &Value::Null,
    );
    let mut message = json!({"type":"config.values","values":resolved});
    if correlated {
        message["id"] = json!(text(&c.message["id"]));
    }
    c.push(message);
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    let window = c.window_id;
    match c.route {
        "config.registerSchema" => return register(c, state),
        "config.unsubscribe" => return forget(&mut state["subscribers"], window),
        "config.subscribe" => {
            remember(&mut state["subscribers"], window);
        }
        _ => {}
    }
    let schema = &state["schemas"][window]["schema"];
    if schema.is_null() {
        return c.push(json!({"type":"config.schemaError","code":"no-schema","error":"no configuration schema is registered"}));
    }
    if c.route == "config.openSettings" {
        let mut event = json!({"windowId":window,"at":c.now_ms});
        if let Some(section) = c.message["section"]
            .as_str()
            .filter(|s| has_section(schema, s))
        {
            event["section"] = json!(section);
        }
        state["settingsOpened"]
            .as_array_mut()
            .expect("settings history")
            .push(event);
    } else {
        values(c, state, c.route == "config.get");
    }
}

pub(super) fn destroy(state: &mut Value, window: &str) {
    for field in ["stores", "schemas"] {
        state[field]
            .as_object_mut()
            .expect("per-window records")
            .remove(window);
    }
    forget(&mut state["subscribers"], window);
}

impl MockService {
    /// Apply settings as the host and notify a live subscriber.
    pub fn commit(&self, window: &str, values: &Value) -> Option<Value> {
        if self.domain() != "config" {
            return None;
        }
        let mut e = self.mock.lock();
        let schema = e.data["schemas"].get(window)?.get("schema")?;
        let resolved = resolve(schema, values, &Value::Null);
        let mut explicit = values.clone();
        retain_explicit(schema, &mut explicit);
        e.data["stores"][window] = explicit;
        if items(&e.data["subscribers"]).iter().any(|w| w == window) {
            e.mailbox
                .push(window, json!({"type":"config.values","values":resolved}));
        }
        Some(resolved)
    }
}
