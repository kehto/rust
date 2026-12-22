use serde_json::{Map, Value};

pub(super) fn primitive(kind: &str, value: &Value) -> bool {
    match kind {
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => value
            .as_f64()
            .is_some_and(|n| n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0),
        "boolean" => value.is_boolean(),
        _ => false,
    }
}

fn within(n: f64, lo: &Value, hi: &Value) -> bool {
    lo.as_f64().is_none_or(|minimum| n >= minimum) && hi.as_f64().is_none_or(|maximum| n <= maximum)
}

fn allows_extra(schema: &Value, top_level: bool) -> bool {
    schema["additionalProperties"]
        .as_bool()
        .unwrap_or(!top_level)
}

fn required_present(schema: &Value, values: &Value) -> bool {
    schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .all(|key| key.as_str().is_some_and(|k| values.get(k).is_some()))
}

pub(super) fn conforms(schema: &Value, value: &Value, top_level: bool) -> bool {
    if let Some(options) = schema["enum"].as_array()
        && !options.iter().any(|entry| {
            entry == value || entry.as_f64().is_some_and(|n| Some(n) == value.as_f64())
        })
    {
        return false;
    }
    match schema["type"].as_str() {
        Some("object") => value.as_object().is_some_and(|entries| {
            required_present(schema, value)
                && entries.iter().all(|(name, child)| {
                    schema["properties"].get(name).map_or_else(
                        || allows_extra(schema, top_level),
                        |child_schema| conforms(child_schema, child, false),
                    )
                })
        }),
        Some("array") => value.as_array().is_some_and(|items| {
            within(items.len() as f64, &schema["minItems"], &schema["maxItems"])
                && items
                    .iter()
                    .all(|item| conforms(&schema["items"], item, false))
        }),
        Some("string") => value.as_str().is_some_and(|s| {
            within(
                s.encode_utf16().count() as f64,
                &schema["minLength"],
                &schema["maxLength"],
            )
        }),
        Some(kind @ ("number" | "integer")) => {
            primitive(kind, value)
                && value
                    .as_f64()
                    .is_some_and(|n| within(n, &schema["minimum"], &schema["maximum"]))
        }
        Some("boolean") => value.is_boolean(),
        _ => false,
    }
}

pub(super) fn default_contains_secret(schema: &Value, value: &Value) -> bool {
    schema["x-napplet-secret"] == true
        || value.as_object().is_some_and(|entries| {
            entries.iter().any(|(name, child)| {
                schema["properties"]
                    .get(name)
                    .is_some_and(|next| default_contains_secret(next, child))
            })
        })
        || value.as_array().is_some_and(|items| {
            items
                .iter()
                .any(|item| default_contains_secret(&schema["items"], item))
        })
}

/// Validate a complete delivery against a previously checked configuration schema.
/// Missing required properties fail validation even if other fields are valid.
pub fn config_values_conform(schema: &Value, values: &Value) -> bool {
    conforms(schema, values, true)
}

/// Resolve a snapshot without mutating persisted values. A declared property
/// default takes precedence over an ancestor's defaults (NAP-CONFIG #14,
/// bed9cb5). Secret defaults are never used. Check [`config_values_conform`]
/// before delivering the result, as required fields may be missing.
pub fn resolve_config_values(schema: &Value, values: &Value) -> Value {
    resolve_object(schema, values, &[], true)
}

fn resolve_object(schema: &Value, values: &Value, inherited: &[&Value], top_level: bool) -> Value {
    let mut result = Map::new();
    let properties = &schema["properties"];
    let defaults: Vec<_> = schema
        .get("default")
        .into_iter()
        .chain(inherited.iter().copied())
        .collect();
    for (name, child) in properties.as_object().into_iter().flatten() {
        let ancestors: Vec<_> = defaults.iter().filter_map(|data| data.get(name)).collect();
        if let Some(resolved) = resolve_field(child, values.get(name), &ancestors) {
            result.insert(name.clone(), resolved);
        }
    }
    if allows_extra(schema, top_level) {
        for source in defaults.into_iter().rev().chain([values]) {
            for (name, value) in source.as_object().into_iter().flatten() {
                if properties.get(name).is_none() {
                    result.insert(name.clone(), value.clone());
                }
            }
        }
    }
    Value::Object(result)
}

fn resolve_field(schema: &Value, candidate: Option<&Value>, ancestors: &[&Value]) -> Option<Value> {
    if schema["type"] == "object" {
        if candidate.is_none_or(|v| !v.is_object())
            && schema.get("default").is_none()
            && ancestors.is_empty()
        {
            return None;
        }
        let value = resolve_object(schema, candidate.unwrap_or(&Value::Null), ancestors, false);
        return required_present(schema, &value).then_some(value);
    }
    if let Some(value) = candidate {
        if conforms(schema, value, false) {
            return Some(value.clone());
        }
        if schema["type"] == "array"
            && let Some(items) = value.as_array()
        {
            let item = &schema["items"];
            let resolved: Option<Vec<_>> = items
                .iter()
                .map(|value| resolve_field(item, Some(value), &[]))
                .collect();
            if let Some(items) = resolved {
                let array = Value::Array(items);
                if conforms(schema, &array, false) {
                    return Some(array);
                }
            }
        }
    }
    schema
        .get("default")
        .into_iter()
        .chain(ancestors.iter().copied())
        .find(|default| {
            !default_contains_secret(schema, default) && conforms(schema, default, false)
        })
        .cloned()
}

/// Preserve only explicit choices, so a resolved default can never turn into
/// a user-supplied secret on a later registration. Remove old properties even
/// when additional properties would otherwise be allowed.
pub(super) fn retain_explicit(schema: &Value, prior: &Value, input: &Value, top: bool) -> Value {
    let mut result = Map::new();
    for (name, value) in input.as_object().into_iter().flatten() {
        let old = prior["properties"].get(name);
        let Some(child) = schema["properties"].get(name) else {
            if old.is_none() && allows_extra(schema, top) {
                result.insert(name.clone(), value.clone());
            }
            continue;
        };
        if child["type"] == "object" && value.is_object() {
            let nested = retain_explicit(child, old.unwrap_or(&Value::Null), value, false);
            result.insert(name.clone(), nested);
        } else if conforms(child, value, false) {
            result.insert(name.clone(), value.clone());
        }
    }
    Value::Object(result)
}
