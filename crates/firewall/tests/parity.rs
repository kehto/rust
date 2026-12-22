//! Kehto web runs the same grants, requests and comparisons in web-vectors.mjs.

use std::collections::BTreeMap;

use kehto_firewall::*;
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct Trace {
    names: Vec<String>,
    needs: Vec<String>,
    overrides: Value,
    decision: PermissionDecision,
    retained: Vec<String>,
}

#[derive(Deserialize)]
struct Normalization {
    input: PermissionScope,
    output: Option<PermissionScope>,
}

#[derive(Deserialize)]
struct Vectors {
    options: PermissionPolicyOptions,
    grants: BTreeMap<String, PermissionGrant>,
    permissions: BTreeMap<String, PermissionRequirement>,
    request: PermissionRequest,
    normalization: Vec<Normalization>,
    cases: Vec<Trace>,
    subjects: Vec<Value>,
    bounds: Value,
    implicit: PermissionDecision,
}

fn vectors() -> Vectors {
    serde_json::from_str(include_str!("web-vectors.json")).unwrap()
}

#[test]
fn web_scope_normalization() {
    for case in vectors().normalization {
        assert_eq!(
            normalize_permission_scope(&case.input).ok(),
            case.output,
            "{:?}",
            case.input
        );
    }
}

#[test]
fn web_composition_and_consumption() {
    let v = vectors();
    for case in v.cases {
        let mut state = create_permission_state();
        for name in &case.names {
            state = put_permission_grant(&state, &v.grants[name], &v.options).unwrap();
        }
        let mut req = serde_json::to_value(&v.request).unwrap();
        req.as_object_mut()
            .unwrap()
            .extend(case.overrides.as_object().unwrap().clone());
        let mut request: PermissionRequest = serde_json::from_value(req).unwrap();
        request.requirements = case
            .needs
            .iter()
            .map(|name| v.permissions[name].clone())
            .collect();

        let decision = evaluate_permissions(&state, &request, &v.options).unwrap();
        assert_eq!(decision, case.decision, "{:?}", case.names);
        let consumed = consume_permission_grants(&state, &request, &v.options).unwrap();
        assert_eq!(consumed.decision, decision);
        let ids: Vec<_> = consumed
            .state
            .grants()
            .iter()
            .map(|grant| &grant.id)
            .collect();
        assert_eq!(ids, case.retained.iter().collect::<Vec<_>>());
        assert_eq!(state.grants().len(), case.names.len());
    }
}

#[test]
fn web_principal_keys() {
    for row in vectors().subjects {
        let principal = serde_json::from_value(row["input"].clone()).unwrap();
        assert_eq!(permission_principal_key(&principal).unwrap(), row["key"]);
    }
}

#[test]
fn web_capacity_check_precedes_implicit_interface() {
    let v = vectors();
    let mut options = PermissionPolicyOptions::default();
    let limits = permission_limits(&options).unwrap();
    assert_eq!(serde_json::to_value(limits).unwrap(), v.bounds);
    options.max_requirements = Some(1);
    let initial = create_permission_state();
    let result = evaluate_permissions(&initial, &v.request, &options).unwrap();
    assert_eq!(result, v.implicit);
}
