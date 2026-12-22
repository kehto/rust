use super::message::{hex_key, server_ref};
use super::schema::verified_tools;
use super::transport::Call;
use super::{
    CvmRegistryEntry, CvmRegistryFamily, CvmRegistryTool, CvmResult, CvmServerRef, CvmTransport,
    CvmTransportError::*,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use uuid::Uuid;

pub(super) fn recognized(kind: &str) -> bool {
    matches!(
        kind,
        "cvm.registry.has" | "cvm.registry.list" | "cvm.registry.describe" | "cvm.registry.call"
    )
}

fn optional_text<'a>(value: &'a Value, key: &str) -> CvmResult<Option<&'a str>> {
    value
        .get(key)
        .map(|v| v.as_str().ok_or(InvalidRequest))
        .transpose()
}

struct Selection<'a> {
    hash: Option<&'a str>,
    family: Option<&'a str>,
    server: Option<CvmServerRef>,
    search: Option<String>,
    category: Option<&'a str>,
    limit: usize,
}

impl<'a> Selection<'a> {
    fn parse(message: &'a Value) -> CvmResult<Self> {
        let listing = message["type"] == "cvm.registry.list";
        let selector = if listing {
            message.get("query")
        } else {
            message.get("selector")
        };
        if selector.is_some_and(|v| !v.is_object()) {
            return Err(InvalidRequest);
        }
        let selector = selector.unwrap_or(&Value::Null);
        let hash = optional_text(selector, "schemaHash")?;
        let family = optional_text(selector, "family")?;
        if hash.is_some_and(|s| !hex_key(s))
            || family.is_some_and(|s| s.trim().is_empty())
            || (!listing && hash.is_none() && family.is_none())
        {
            return Err(InvalidRequest);
        }
        let opts = &message["options"];
        let server = opts.get("server").map(server_ref).transpose()?;
        if opts
            .get("cache")
            .is_some_and(|v| !matches!(v.as_str(), Some("default" | "reload" | "no-store")))
        {
            return Err(CachePolicyDenied);
        }
        if message["type"] == "cvm.registry.call"
            && (message["tool"].as_str().is_none_or(str::is_empty)
                || message.get("args").is_some_and(|v| !v.is_object()))
        {
            return Err(InvalidRequest);
        }
        let mut parsed = Self {
            hash,
            family,
            server,
            search: None,
            category: None,
            limit: usize::MAX,
        };
        if listing {
            parsed.search = optional_text(selector, "search")?.map(str::to_lowercase);
            parsed.category = optional_text(selector, "category")?;
            if let Some(limit) = selector.get("limit") {
                parsed.limit = limit
                    .as_u64()
                    .and_then(|v| usize::try_from(v).ok())
                    .filter(|n| *n > 0)
                    .ok_or(InvalidRequest)?;
            }
        }
        Ok(parsed)
    }

    fn accepts(&self, family: &CvmRegistryFamily) -> bool {
        (self.hash.is_some() || self.family.is_none_or(|f| f == family.family))
            && self
                .server
                .as_ref()
                .is_none_or(|s| s.pubkey == family.server.pubkey)
            && self
                .category
                .is_none_or(|category| family.categories.iter().any(|c| c == category))
            && self.search.as_ref().is_none_or(|s| {
                format!(
                    "{} {}",
                    family.family,
                    family.description.as_deref().unwrap_or("")
                )
                .to_lowercase()
                .contains(s)
            })
    }
}

fn result(message: &Value) -> CvmResult<&Value> {
    if let Some(error) = message.get("error") {
        return Err(Remote(
            error["message"]
                .as_str()
                .unwrap_or("provider unavailable")
                .to_owned(),
        ));
    }
    Ok(&message["result"])
}

fn select(
    family: &CvmRegistryFamily,
    tools: &[CvmRegistryTool],
    hash: Option<&str>,
) -> Option<Vec<CvmRegistryTool>> {
    if let Some(hash) = hash {
        return tools
            .iter()
            .find(|t| t.pin.schema_hash == hash)
            .map(|t| vec![t.clone()]);
    }
    if family.tools.is_empty() {
        return None;
    }
    family
        .tools
        .iter()
        .map(|pin| tools.iter().find(|t| t.pin == *pin).cloned())
        .collect()
}

async fn entries<T: CvmTransport>(
    call: &Call<T>,
    families: &[CvmRegistryFamily],
    query: &Selection<'_>,
) -> CvmResult<Vec<CvmRegistryEntry>> {
    let mut matches = Vec::new();
    let mut inventories = HashMap::<CvmServerRef, Vec<CvmRegistryTool>>::new();
    for family in families.iter().filter(|f| query.accepts(f)) {
        let server = query.server.as_ref().unwrap_or(&family.server);
        let inventory = match inventories.entry(server.clone()) {
            std::collections::hash_map::Entry::Occupied(value) => value.into_mut(),
            std::collections::hash_map::Entry::Vacant(slot) => {
                let message =
                    json!({"jsonrpc":"2.0","id":Uuid::new_v4().to_string(),"method":"tools/list"});
                let response = call.request(server, &message).await?;
                slot.insert(verified_tools(result(&response)?)?)
            }
        };
        if let Some(tools) = select(family, inventory, query.hash) {
            let mut hashes = Vec::new();
            for tool in &tools {
                if !hashes.contains(&tool.pin.schema_hash) {
                    hashes.push(tool.pin.schema_hash.clone());
                }
            }
            matches.push(CvmRegistryEntry {
                family: family.family.clone(),
                description: family.description.clone(),
                selected: server.clone(),
                schema_hashes: hashes,
                providers: vec![server.clone()],
                tools,
            });
            if query.hash.is_some() || matches.len() >= query.limit {
                break;
            }
        }
    }
    Ok(matches)
}

pub(super) async fn registry<T: CvmTransport>(
    call: &Call<T>,
    message: &Value,
    families: &[CvmRegistryFamily],
) -> CvmResult<Value> {
    let query = Selection::parse(message)?;
    let has = message["type"] == "cvm.registry.has";
    if families.is_empty() && !has {
        return Err(UnsupportedMethod);
    }
    let entries = entries(call, families, &query).await;
    if has {
        return Ok(json!({"has":entries.is_ok_and(|list|!list.is_empty())}));
    }
    let entries = entries?;
    if message["type"] == "cvm.registry.list" {
        return Ok(json!({"entries":entries}));
    }
    let Some(entry) = entries.first() else {
        return Err(if query.server.is_some() {
            ProviderUnavailable
        } else if query.hash.is_some() {
            SchemaMismatch
        } else {
            FamilyNotFound
        });
    };
    if message["type"] == "cvm.registry.describe" {
        return Ok(json!({"entry":entry}));
    }
    if !entry.tools.iter().any(|t| t.pin.name == message["tool"]) {
        return Err(SchemaMismatch);
    }
    let request = json!({
        "jsonrpc":"2.0","id":Uuid::new_v4().to_string(),"method":"tools/call",
        "params":{"name":message["tool"],"arguments":message.get("args").cloned().unwrap_or_else(||json!({}))},
    });
    let response = call.request(&entry.selected, &request).await?;
    Ok(json!({"result":result(&response)?}))
}
