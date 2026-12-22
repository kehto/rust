//! Validation of NAP-CONFIG's bounded schema vocabulary.
//!
//! No reference resolution, regular expressions, or format callbacks occur here.

use super::values::{conforms, default_contains_secret, primitive};
use serde_json::Value;
use std::collections::HashSet;

/// Safe diagnostics for a rejected schema or unavailable settings.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{error}")]
pub struct ConfigSchemaError {
    /// A NAP-CONFIG error code.
    pub code: &'static str,
    /// Host-controlled text. Do not include stored configuration values.
    pub error: String,
}

impl ConfigSchemaError {
    /// A schema-policy error safe to send to the requesting applet.
    pub fn new(code: &'static str, error: impl Into<String>) -> Self {
        Self {
            code,
            error: error.into(),
        }
    }

    pub(super) fn invalid(error: impl Into<String>) -> Self {
        Self::new("invalid-schema", error)
    }
}

/// Result returned by core validation and optional host policy.
pub type ConfigSchemaValidation = Result<(), ConfigSchemaError>;

fn invalid(error: impl Into<String>) -> ConfigSchemaValidation {
    Err(ConfigSchemaError::invalid(error))
}

pub(super) fn counter(value: &Value) -> Option<u64> {
    let n = value.as_f64()?;
    (n.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(&n)).then_some(n as u64)
}

fn supported_draft(value: &str) -> bool {
    let url = value.strip_suffix('#').unwrap_or(value);
    let path = url
        .split_once("://")
        .filter(|(scheme, _)| matches!(*scheme, "http" | "https"))
        .and_then(|(_, rest)| rest.strip_prefix("json-schema.org/"));
    matches!(
        path,
        Some(
            "draft-07/schema" | "draft-7/schema" | "draft/2019-09/schema" | "draft/2020-12/schema"
        )
    )
}

/// Check a JSON schema against the NAP-CONFIG core subset. Validation preserves
/// unknown `x-napplet-*` annotations and never treats `format` as a constraint.
///
/// ```
/// use kehto_services::validate_config_schema;
/// use serde_json::json;
/// let schema = json!({"type":"object","properties":{"port":{"type":"integer","minimum":1}}});
/// validate_config_schema(&schema).unwrap();
/// ```
pub fn validate_config_schema(schema: &Value) -> ConfigSchemaValidation {
    if !schema.is_object() {
        return invalid("schema root must be an object");
    }
    if schema["type"] != "object" {
        return invalid("schema root must have type: \"object\"");
    }
    if let Some(draft) = schema.get("$schema")
        && !draft.as_str().is_some_and(supported_draft)
    {
        return Err(ConfigSchemaError::new(
            "unsupported-draft",
            "schema draft is not supported",
        ));
    }
    if schema
        .get("$version")
        .is_some_and(|version| counter(version).is_none())
    {
        return invalid("$version must be a non-negative integer");
    }
    validate_node(schema, 0, "$")
}

fn validate_node(schema: &Value, depth: u8, path: &str) -> ConfigSchemaValidation {
    let kind = schema["type"].as_str().unwrap_or_default();
    if kind == "object" && depth > 4 {
        return Err(ConfigSchemaError::new(
            "schema-too-deep",
            format!("{path} exceeds the four-level object depth limit"),
        ));
    }
    for key in schema.as_object().into_iter().flat_map(|map| map.keys()) {
        validate_keyword(key, kind, path)?;
    }
    if !matches!(
        kind,
        "object" | "array" | "number" | "integer" | "boolean" | "string"
    ) {
        return invalid(format!("{path} has an unsupported or missing type"));
    }
    if schema["x-napplet-secret"] == true && schema.get("default").is_some() {
        return Err(secret_default(path));
    }
    validate_annotations(schema, path)?;
    validate_constraints(schema, kind, path)?;
    match kind {
        "object" => validate_object(schema, depth, path)?,
        "array" => {
            let item = &schema["items"];
            if !item.is_object() {
                return invalid(format!("{path}.items must be one homogeneous schema"));
            }
            if item["type"] == "object" || item["type"] == "array" {
                return invalid(format!("{path} arrays may contain primitives only"));
            }
            validate_node(item, depth, &format!("{path}[]"))?;
        }
        _ => {}
    }
    if let Some(value) = schema.get("default") {
        if default_contains_secret(schema, value) {
            return Err(secret_default(path));
        }
        if !conforms(schema, value, depth == 0 && kind == "object") {
            return invalid(format!(
                "{path}.default does not validate against its schema"
            ));
        }
    }
    Ok(())
}

fn secret_default(path: &str) -> ConfigSchemaError {
    ConfigSchemaError::new(
        "secret-with-default",
        format!("{path} combines x-napplet-secret with default"),
    )
}

fn validate_keyword(key: &str, kind: &str, path: &str) -> ConfigSchemaValidation {
    let forbidden = match key {
        "$ref" | "$defs" | "definitions" => "ref-not-allowed",
        "pattern" => "pattern-not-allowed",
        "patternProperties"
        | "propertyNames"
        | "dependencies"
        | "dependentSchemas"
        | "unevaluatedProperties"
        | "oneOf"
        | "anyOf"
        | "allOf"
        | "not"
        | "if"
        | "then"
        | "else" => "invalid-schema",
        "$schema" | "$version" if path != "$" => {
            return invalid(format!("{key} is only valid at the schema root"));
        }
        "properties" | "additionalProperties" | "required" if kind != "object" => {
            return invalid(format!("{path}.{key} does not apply to {kind}"));
        }
        "items" if kind != "array" => {
            return invalid(format!("{path}.items does not apply to {kind}"));
        }
        "$schema"
        | "$version"
        | "type"
        | "properties"
        | "required"
        | "items"
        | "additionalProperties"
        | "default"
        | "title"
        | "description"
        | "enum"
        | "enumDescriptions"
        | "minimum"
        | "maximum"
        | "minLength"
        | "maxLength"
        | "minItems"
        | "maxItems"
        | "format"
        | "deprecationMessage"
        | "markdownDescription" => return Ok(()),
        _ if key.starts_with("x-napplet-") => return Ok(()),
        _ => {
            return invalid(format!(
                "{key} is outside the NAP-CONFIG Core Subset at {path}"
            ));
        }
    };
    Err(ConfigSchemaError::new(
        forbidden,
        format!("{key} is not permitted in the Core Subset at {path}"),
    ))
}

fn validate_object(schema: &Value, depth: u8, path: &str) -> ConfigSchemaValidation {
    if schema
        .get("properties")
        .is_some_and(|props| !props.is_object())
    {
        return invalid(format!("{path}.properties must be an object"));
    }
    let properties = &schema["properties"];
    if let Some(required) = schema.get("required") {
        let mut keys = HashSet::new();
        if !required.as_array().is_some_and(|names| {
            names
                .iter()
                .all(|name| name.as_str().is_some_and(|key| keys.insert(key)))
        }) {
            return invalid(format!("{path}.required must contain unique strings"));
        }
        if keys.iter().any(|key| properties.get(*key).is_none()) {
            return invalid(format!("{path}.required references an undeclared property"));
        }
    }
    if schema
        .get("additionalProperties")
        .is_some_and(|v| !v.is_boolean())
    {
        return invalid(format!("{path}.additionalProperties must be boolean"));
    }
    for (name, child) in properties.as_object().into_iter().flatten() {
        if !child.is_object() {
            return invalid(format!("{path}.{name} must be an object schema"));
        }
        validate_node(
            child,
            depth + u8::from(child["type"] == "object"),
            &format!("{path}.{name}"),
        )?;
    }
    Ok(())
}

fn validate_constraints(schema: &Value, kind: &str, path: &str) -> ConfigSchemaValidation {
    for (lo, hi, applies) in [
        ("minimum", "maximum", matches!(kind, "number" | "integer")),
        ("minLength", "maxLength", kind == "string"),
        ("minItems", "maxItems", kind == "array"),
    ] {
        for key in [lo, hi] {
            let Some(limit) = schema.get(key) else {
                continue;
            };
            if !applies {
                return invalid(format!("{path}.{key} does not apply to {kind}"));
            }
            if lo == "minimum" {
                if !limit.is_number() {
                    return invalid(format!("{path}.{key} must be a finite number"));
                }
            } else if counter(limit).is_none() {
                return invalid(format!("{path}.{key} must be a non-negative integer"));
            }
        }
        if let (Some(a), Some(b)) = (schema[lo].as_f64(), schema[hi].as_f64())
            && a > b
        {
            return invalid(format!("{path}.{lo} cannot exceed {hi}"));
        }
    }
    if let Some(choices) = schema.get("enum") {
        let Some(options) = choices.as_array().filter(|v| !v.is_empty()) else {
            return invalid(format!("{path}.enum must be a non-empty array"));
        };
        let mut distinct = HashSet::new();
        for entry in options {
            if !primitive(kind, entry) {
                return invalid(format!(
                    "{path}.enum contains a value outside its declared type"
                ));
            }
            // JSON numbers have one identity in JavaScript, including 1 and 1.0.
            let key = entry
                .as_f64()
                .map_or_else(|| entry.to_string(), |n| (n + 0.0).to_string());
            if !distinct.insert(key) {
                return invalid(format!("{path}.enum values must be unique"));
            }
        }
    }
    Ok(())
}

fn validate_annotations(schema: &Value, path: &str) -> ConfigSchemaValidation {
    for key in [
        "title",
        "description",
        "format",
        "x-napplet-section",
        "deprecationMessage",
        "markdownDescription",
    ] {
        if schema.get(key).is_some_and(|v| !v.is_string()) {
            return invalid(format!("{path}.{key} must be a string"));
        }
    }
    if schema
        .get("x-napplet-secret")
        .is_some_and(|v| !v.is_boolean())
    {
        return invalid(format!("{path}.x-napplet-secret must be boolean"));
    }
    if schema["x-napplet-secret"] == true && schema["type"] != "string" {
        return invalid(format!("{path}.x-napplet-secret applies only to strings"));
    }
    if schema
        .get("x-napplet-order")
        .is_some_and(|v| !v.as_f64().is_some_and(|n| n >= 0.0))
    {
        return invalid(format!(
            "{path}.x-napplet-order must be a non-negative number"
        ));
    }
    if let Some(descriptions) = schema.get("enumDescriptions")
        && !descriptions.as_array().is_some_and(|v| {
            v.iter().all(Value::is_string)
                && schema["enum"]
                    .as_array()
                    .is_some_and(|a| a.len() == v.len())
        })
    {
        return invalid(format!("{path}.enumDescriptions must parallel enum"));
    }
    Ok(())
}
