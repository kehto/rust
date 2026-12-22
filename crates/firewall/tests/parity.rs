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
struct Change {
    target: PermissionRuleTarget,
    action: Option<PermissionRuleAction>,
    actions: Vec<PermissionRuleAction>,
    serialized: String,
}

#[derive(Deserialize)]
struct Admission {
    policy: PermissionPolicyOptions,
    traces: Vec<Batch>,
}

#[derive(Deserialize)]
struct Batch {
    incoming: Vec<PermissionGrant>,
    keep: Vec<String>,
    retained: Vec<String>,
    evicted: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Vectors {
    admission: Admission,
    rules: Vec<Change>,
    malformed: Vec<Value>,
    serialized: String,
    revoked: String,
    round_trip: Vec<PermissionGrant>,
    other: PermissionPrincipal,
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
        assert_eq!(permission_rule_subject(&principal), row["subject"]);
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

#[test]
fn web_rules_precedence_and_exact_documents() {
    let v = vectors();
    let mut rules = create_permission_rules();
    for change in v.rules {
        let next = set_permission_rule(&rules, &change.target, change.action).unwrap();
        assert_eq!(serialize_permission_rules(&next), change.serialized);
        let parsed = deserialize_permission_rules(&change.serialized).unwrap();
        assert_eq!(parsed, next);
        assert_eq!(serialize_permission_rules(&parsed), change.serialized);
        let mut actions = Vec::new();
        for principal in [&v.request.principal, &v.other] {
            for name in ["link", "resource", "file"] {
                actions.push(resolve_permission_rule(
                    &next,
                    principal,
                    &v.permissions[name],
                ));
            }
        }
        assert_eq!(actions, change.actions);
        rules = next;
    }
}

#[test]
fn web_fair_shares_and_fifo_session_eviction() {
    let v = vectors();
    let mut state = create_permission_state();
    let ids = |grants: &[PermissionGrant]| grants.iter().map(|g| g.id.clone()).collect::<Vec<_>>();
    for step in v.admission.traces {
        let admitted =
            admit_permission_grants(&state, &step.incoming, &v.admission.policy, &step.keep)
                .unwrap();
        assert_eq!(ids(admitted.state.grants()), step.retained);
        assert_eq!(ids(&admitted.evicted), step.evicted);
        state = admitted.state;
    }
}

#[test]
fn web_persistence_round_trip_and_refusal_codes() {
    let v = vectors();
    let mut state = create_permission_state();
    for name in ["access", "network", "session", "once", "extension"] {
        state = put_permission_grant(&state, &v.grants[name], &v.options).unwrap();
    }
    assert_eq!(serialize_permissions(&state).unwrap(), v.serialized);
    assert_eq!(
        deserialize_permissions(&v.serialized, &v.options)
            .unwrap()
            .grants(),
        v.round_trip
    );
    let revoked = revoke_permission_grant(&state, "network");
    assert_eq!(serialize_permissions(&revoked).unwrap(), v.revoked);
    for failure in v.malformed {
        let error =
            deserialize_permissions(failure["raw"].as_str().unwrap(), &v.options).unwrap_err();
        assert_eq!(error.to_string(), failure["reason"]);
    }
}
