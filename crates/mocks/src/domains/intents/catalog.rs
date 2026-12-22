//! Shared catalog selection for NAP-INTENT and NAP-CATALOG (draft #95).

use crate::store::{items, strings, text};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::LazyLock;

/// Synthetic, already resolved NIP-5D manifests shared by the default catalog and intent mocks.
pub static MOCK_NAPPLETS: LazyLock<Vec<Value>> =
    LazyLock::new(|| items(&super::super::INITIAL["intent"]["napplets"]).to_vec());

/// Split a stable, queryless convention into its role and action.
///
/// ```
/// assert_eq!(kehto_mocks::parse_mock_convention("napplet:note/open"), Some(("note", "open")));
/// ```
pub fn parse_mock_convention(convention: &str) -> Option<(&str, &str)> {
    let (role, action) = convention.strip_prefix("napplet:")?.split_once('/')?;
    (slug(role) && slug(action)).then_some((role, action))
}

fn slug(part: &str) -> bool {
    !part.is_empty()
        && !part.starts_with('-')
        && part
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Return eligible contracts for an advertised role, preserving manifest order.
pub fn mock_contracts_for<'a>(napplet: &'a Value, archetype: &str) -> Vec<&'a Value> {
    if !strings(&napplet["roles"]).any(|role| role == archetype) {
        return Vec::new();
    }
    items(&napplet["intents"])
        .iter()
        .filter(|contract| {
            parse_mock_convention(text(&contract["convention"]))
                .is_some_and(|(role, _)| role == archetype)
                && contract["params"]
                    .as_array()
                    .is_some_and(|names| names.iter().all(Value::is_string))
        })
        .collect()
}

fn distinct<'a>(values: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut seen = BTreeSet::new();
    values.filter(|value| seen.insert(*value)).collect()
}

/// Return roles with at least one dispatch contract, in discovery order.
pub fn mock_archetypes(napplets: &[Value]) -> Vec<&str> {
    distinct(napplets.iter().flat_map(|app| {
        strings(&app["roles"]).filter(|role| !mock_contracts_for(app, role).is_empty())
    }))
}

/// Resolve an implicit selector. Several eligible candidates without a user default need a chooser.
pub fn resolve_mock_handler<'a>(
    napplets: &'a [Value],
    archetype: &str,
    defaults: &Value,
) -> Option<&'a str> {
    let eligible = napplets
        .iter()
        .filter(|app| !mock_contracts_for(app, archetype).is_empty())
        .filter_map(|app| app["id"].as_str())
        .collect::<Vec<_>>();
    eligible
        .iter()
        .copied()
        .find(|id| defaults[archetype] == *id)
        .or_else(|| {
            if let [only] = &eligible[..] {
                Some(*only)
            } else {
                None
            }
        })
}

/// Return the NIP-01 address of a named manifest. Root and snapshot kinds have no address.
pub fn mock_napplet_address(napplet: &Value) -> Option<String> {
    let tag = text(&napplet["dTag"]);
    (napplet["kind"] == 35129 && !tag.is_empty())
        .then(|| format!("35129:{}:{tag}", text(&napplet["pubkey"])))
}

/// Discover candidates without interpreting advertisement parameters as payload constraints.
pub fn mock_intent_availability(napplets: &[Value], archetype: &str, defaults: &Value) -> Value {
    let mut candidates = Vec::new();
    for app in napplets {
        let contracts = mock_contracts_for(app, archetype);
        if contracts.is_empty() {
            continue;
        }
        let conventions = distinct(
            contracts
                .iter()
                .map(|contract| text(&contract["convention"])),
        );
        let actions = conventions
            .iter()
            .filter_map(|c| parse_mock_convention(c).map(|p| p.1))
            .collect::<Vec<_>>();
        let contracts = contracts
            .iter()
            .map(|c| json!({"convention":c["convention"],"params":c["params"]}))
            .collect::<Vec<_>>();
        let mut candidate = json!({
            "id":app["id"], "actions":actions, "conventions":conventions, "contracts":contracts,
            "isDefault":app["id"] == defaults[archetype],
        });
        with_title(&mut candidate, app);
        candidates.push(candidate);
    }
    json!({
        "archetype":archetype, "available":!candidates.is_empty(),
        "hasDefault":candidates.iter().any(|entry| entry["isDefault"] == true), "candidates":candidates,
    })
}

fn with_title(description: &mut Value, app: &Value) {
    if !text(&app["title"]).is_empty() {
        description["title"] = app["title"].clone();
    }
}

fn describe(app: &Value) -> Value {
    let mut identity = json!({
        "kind":app["kind"], "pubkey":app["pubkey"], "eventId":app["eventId"], "artifactHash":app["artifactHash"],
    });
    if app["kind"] == 35129 {
        identity["dTag"] = app["dTag"].clone();
    }
    let archetypes = strings(&app["roles"])
        .filter(|role| slug(role))
        .map(|role| {
            let intents = mock_contracts_for(app, role).iter().map(|contract| {
            let convention = text(&contract["convention"]);
            let (_, action) = parse_mock_convention(convention).expect("eligible contract");
            json!({"intent":action, "convention":convention, "parameters":contract["params"]})
        }).collect::<Vec<_>>();
            json!({"archetype":role, "intents":intents})
        })
        .collect::<Vec<_>>();
    let mut description = json!({
        "id":app["id"], "identity":identity, "description":app["description"],
        "requires":app["requires"], "optional":app["optional"], "archetypes":archetypes,
    });
    with_title(&mut description, app);
    description
}

pub(super) fn hex_id(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

// Mock inputs stand for host-verified manifests. Reject malformed or duplicate selectors
// before they can appear in either discovery surface. No data here grants capabilities.
pub(super) fn installed(napplets: &[Value]) -> Vec<Value> {
    let mut ids = BTreeSet::new();
    napplets
        .iter()
        .filter(|app| {
            let id = text(&app["id"]);
            !matches!(id, "" | "choose" | "default")
                && matches!(app["kind"].as_u64(), Some(5129 | 15129 | 35129))
                && (app["kind"] != 35129 || !text(&app["dTag"]).is_empty())
                && ["pubkey", "eventId", "artifactHash"]
                    .iter()
                    .all(|key| hex_id(text(&app[key])))
                && !text(&app["description"]).trim().is_empty()
                && ["requires", "optional", "roles"].iter().all(|key| {
                    app[key]
                        .as_array()
                        .is_some_and(|values| values.iter().all(Value::is_string))
                })
                && ids.insert(id)
        })
        .cloned()
        .collect()
}

/// Describe a synthetic NIP-5D catalog and report implicit selection for every advertised role.
pub fn mock_catalog_snapshot(napplets: &[Value], defaults: &Value) -> Value {
    let installed = installed(napplets);
    let roles = distinct(
        installed
            .iter()
            .flat_map(|app| strings(&app["roles"]))
            .filter(|role| slug(role)),
    );
    let handlers = roles.into_iter().map(|role| {
        json!({"archetype":role, "currentHandler":resolve_mock_handler(&installed, role, defaults)})
    }).collect::<Vec<_>>();
    json!({"napplets":installed.iter().map(describe).collect::<Vec<_>>(), "handlers":handlers})
}
