use super::{CvmRegistryTool, CvmResult, CvmToolPin, CvmTransportError::*};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Compute the [CEP-15](https://docs.contextvm.org/reference/ceps/cep-15/)
/// SHA-256 digest of a self-contained tool schema, using RFC 8785 JSON.
///
/// No references are fetched. The host should bundle external schemas first.
/// Local JSON Pointer references must resolve in the normalized document.
///
/// ```
/// use kehto_services::compute_cvm_tool_schema_hash;
/// let tool = serde_json::json!({"name":"echo", "inputSchema":{"type":"object"}});
/// assert_eq!(compute_cvm_tool_schema_hash(&tool).unwrap(),
///     "a85008edb2a361a39358ef9a40ccff45a3a4938fd90bb7d55450a050284e4723");
/// ```
pub fn compute_cvm_tool_schema_hash(tool: &Value) -> CvmResult<String> {
    let name = tool["name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(SchemaMismatch)?;
    let mut payload = json!({"name":name, "inputSchema":schema(&tool["inputSchema"])?});
    if let Some(output) = tool.get("outputSchema") {
        payload["outputSchema"] = schema(output)?;
    }
    let bytes = serde_json_canonicalizer::to_vec(&payload).map_err(|_| SchemaMismatch)?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

fn schema(value: &Value) -> CvmResult<Value> {
    if !value.is_object() {
        return Err(SchemaMismatch);
    }
    let mut refs = Vec::new();
    let normalized = normalize(value, 0, &mut refs)?;
    if refs.iter().any(|path| normalized.pointer(path).is_none()) {
        return Err(SchemaMismatch);
    }
    Ok(normalized)
}

fn normalize<'a>(value: &'a Value, depth: u8, refs: &mut Vec<&'a str>) -> CvmResult<Value> {
    if depth > 64 {
        return Err(SchemaMismatch);
    }
    match value {
        Value::Array(values) => values
            .iter()
            .map(|v| normalize(v, depth + 1, refs))
            .collect::<CvmResult<Vec<_>>>()
            .map(Value::Array),
        Value::Object(object) => {
            let mut out = serde_json::Map::new();
            for (key, nested) in object {
                if matches!(
                    key.as_str(),
                    "title"
                        | "description"
                        | "default"
                        | "examples"
                        | "deprecated"
                        | "readOnly"
                        | "writeOnly"
                ) || key.starts_with("x-")
                {
                    continue;
                }
                if key == "$ref" {
                    refs.push(
                        nested
                            .as_str()
                            .and_then(|s| s.strip_prefix('#'))
                            .ok_or(SchemaMismatch)?,
                    );
                }
                out.insert(key.clone(), normalize(nested, depth + 1, refs)?);
            }
            Ok(Value::Object(out))
        }
        _ => Ok(value.clone()),
    }
}

pub(super) fn verified_tools(result: &Value) -> CvmResult<Vec<CvmRegistryTool>> {
    let inventory = result["tools"]
        .as_array()
        .filter(|t| t.len() <= 256)
        .ok_or(SchemaMismatch)?;
    if result.get("nextCursor").is_some() {
        return Err(ProviderUnavailable);
    }
    let mut tools: Vec<CvmRegistryTool> = Vec::new();
    for tool in inventory {
        let schema_hash = compute_cvm_tool_schema_hash(tool)?;
        let name = tool["name"].as_str().unwrap_or_default().to_owned();
        if tool["_meta"]["io.contextvm/common-schema"]
            .get("schemaHash")
            .is_some_and(|v| v != &schema_hash)
            || tools.iter().any(|t| t.pin.name == name)
        {
            return Err(SchemaMismatch);
        }
        tools.push(CvmRegistryTool {
            pin: CvmToolPin { name, schema_hash },
            input_schema: tool["inputSchema"].clone(),
            output_schema: tool.get("outputSchema").cloned(),
            description: tool["description"].as_str().map(str::to_owned),
        });
    }
    Ok(tools)
}
