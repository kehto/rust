use super::{
    MOCK_CVM_ANNOUNCEMENT_KINDS, MOCK_CVM_SERVERS, run_mock_cvm_tool,
    validation::{INVALID, Policy, Result, server_key, text_array, unsigned, validate_cvm_options},
};
use crate::{
    is_hex,
    store::{items, strings, text},
};
use serde_json::{Value, json};

fn query(message: &Value) -> Result<(&Value, usize)> {
    let Some(value) = message.get("query") else {
        return Ok((&Value::Null, usize::MAX));
    };
    if !value.is_object() || value.get("search").is_some_and(|s| !s.is_string()) {
        return Err(INVALID);
    }
    let limit = match value.get("limit") {
        Some(raw) => unsigned(raw).filter(|n| *n > 0).ok_or(INVALID)?,
        None => u64::MAX,
    };
    Ok((value, usize::try_from(limit).unwrap_or(usize::MAX)))
}

fn announces(fixture: &Value, kind: u64) -> bool {
    kind == 11316
        || (kind == 11317 && !items(&fixture["tools"]).is_empty())
        || (kind == 11318 && !items(&fixture["resources"]).is_empty())
}

pub(super) fn discover(message: &Value) -> Result<Value> {
    let (query, limit) = query(message)?;
    if !query.get("relays").is_none_or(text_array) {
        return Err(INVALID);
    }
    let kinds = match query.get("kinds") {
        Some(raw) => {
            let kinds = raw
                .as_array()
                .ok_or(INVALID)?
                .iter()
                .map(unsigned)
                .collect::<Option<Vec<_>>>()
                .ok_or(INVALID)?;
            if kinds
                .iter()
                .any(|n| !MOCK_CVM_ANNOUNCEMENT_KINDS.contains(n))
            {
                return Err("unsupported kind");
            }
            kinds
        }
        None => MOCK_CVM_ANNOUNCEMENT_KINDS.to_vec(),
    };
    let search = text(&query["search"]).to_lowercase();
    let servers: Vec<_> = MOCK_CVM_SERVERS
        .iter()
        .filter(|fixture| kinds.iter().any(|kind| announces(fixture, *kind)))
        .map(|fixture| &fixture["server"])
        .filter(|server| {
            let capabilities = strings(&server["capabilities"])
                .collect::<Vec<_>>()
                .join(" ");
            [
                text(&server["name"]),
                text(&server["description"]),
                &capabilities,
            ]
            .join(" ")
            .to_lowercase()
            .contains(&search)
        })
        .take(limit)
        .collect();
    Ok(json!({"servers":servers}))
}

struct Selection {
    fixture: &'static Value,
    tools: &'static [Value],
    description: &'static Value,
}

impl Selection {
    fn key(&self) -> &'static str {
        text(&self.fixture["server"]["pubkey"])
    }

    fn entry(&self) -> Value {
        let server = json!({"pubkey":self.key(),"relays":self.fixture["server"]["relays"]});
        let mut seen = std::collections::BTreeSet::new();
        let hashes: Vec<_> = self
            .tools
            .iter()
            .map(|tool| text(&tool["schemaHash"]))
            .filter(|hash| seen.insert(*hash))
            .collect();
        json!({
            "family":self.fixture["family"],"description":self.description,
            "schemaHashes":hashes,"selected":server,"providers":[server],"tools":self.tools
        })
    }

    fn matches(&self, search: &str) -> bool {
        let tools = self
            .tools
            .iter()
            .map(|t| text(&t["name"]))
            .collect::<Vec<_>>()
            .join(" ");
        [
            text(&self.fixture["family"]),
            text(self.description),
            &tools,
        ]
        .join(" ")
        .to_lowercase()
        .contains(search)
    }
}

fn candidates(selector: &Value) -> Result<Vec<Selection>> {
    if selector.get("family").is_some_and(|f| text(f).is_empty())
        || selector
            .get("schemaHash")
            .is_some_and(|h| !is_hex(text(h), 64))
    {
        return Err(INVALID);
    }
    let mut selections = Vec::new();
    for fixture in MOCK_CVM_SERVERS.iter() {
        let tools = items(&fixture["tools"]);
        if let Some(hash) = selector.get("schemaHash") {
            // Portable hashes select a single tool regardless of a local label.
            if let Some(tool) = tools.iter().find(|t| t["schemaHash"] == *hash) {
                selections.push(Selection {
                    fixture,
                    tools: std::slice::from_ref(tool),
                    description: &tool["description"],
                });
            }
        } else if selector
            .get("family")
            .is_none_or(|family| fixture["family"] == *family)
        {
            selections.push(Selection {
                fixture,
                tools,
                description: &fixture["familyDescription"],
            });
        }
    }
    Ok(selections)
}

pub(super) fn list(message: &Value) -> Result<Value> {
    let (query, limit) = query(message)?;
    // The seeded announcements have no CEP-15 category tags. Match web's
    // best-effort behavior by validating category without inventing labels.
    if query.get("category").is_some_and(|s| !s.is_string()) {
        return Err(INVALID);
    }
    let search = text(&query["search"]).to_lowercase();
    let entries: Vec<_> = candidates(query)?
        .iter()
        .filter(|s| s.matches(&search))
        .take(limit)
        .map(Selection::entry)
        .collect();
    Ok(json!({"entries":entries}))
}

fn select(message: &Value) -> Result<Selection> {
    let selector = &message["selector"];
    if selector.get("family").is_none() && selector.get("schemaHash").is_none() {
        return Err(INVALID);
    }
    if message.get("options").is_some_and(|o| !o.is_object()) {
        return Err(INVALID);
    }
    let pin = message["options"]
        .get("server")
        .map(server_key)
        .transpose()?;
    let choices = candidates(selector)?;
    if choices.is_empty() {
        return Err(if selector.get("schemaHash").is_some() {
            "schema mismatch"
        } else {
            "family not found"
        });
    }
    choices
        .into_iter()
        .find(|s| pin.is_none_or(|key| key == s.key()))
        .ok_or("provider unavailable")
}

pub(super) fn describe(message: &Value) -> Result<Value> {
    Ok(json!({"entry":select(message)?.entry()}))
}

pub(super) fn has(message: &Value, policy: &Policy<'_>) -> Result<Value> {
    let has = match select(message) {
        Ok(selected) => !policy.denied(selected.key()),
        Err(INVALID) => return Err(INVALID),
        Err(_) => false,
    };
    Ok(json!({"has":has}))
}

pub(super) fn call(message: &Value, policy: &Policy<'_>) -> Result<(&'static str, Value)> {
    validate_cvm_options(message.get("options"), policy.max_timeout)?;
    let name = text(&message["tool"]);
    if name.is_empty() || message.get("args").is_some_and(|a| !a.is_object()) {
        return Err(INVALID);
    }
    let selected = select(message)?;
    if !selected.tools.iter().any(|tool| tool["name"] == name) {
        return Err("schema mismatch");
    }
    if policy.denied(selected.key()) {
        return Err("policy denied");
    }
    run_mock_cvm_tool(selected.fixture, name, &message["args"])
        .map(|result| (selected.key(), json!({"result":result})))
        .ok_or("schema mismatch")
}
