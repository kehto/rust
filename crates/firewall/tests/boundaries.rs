//! Boundary checks built by mutating the web-derived authorization fixtures.

use std::collections::BTreeMap;

use kehto_firewall::PermissionError::*;
use kehto_firewall::PermissionRuleAction::*;
use kehto_firewall::*;
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
struct Web {
    request: PermissionRequest,
    other: PermissionPrincipal,
    permissions: BTreeMap<String, PermissionRequirement>,
    grants: BTreeMap<String, PermissionGrant>,
    options: PermissionPolicyOptions,
    serialized: String,
}

fn web() -> Web {
    serde_json::from_str(include_str!("web-vectors.json")).unwrap()
}

#[test]
fn validate_each_configured_limit_and_clamp_the_share() {
    let limits = permission_limits(&PermissionPolicyOptions {
        max_requirements: Some(MAX_PERMISSION_REQUIREMENTS_CEILING),
        max_grants: Some(12),
        max_grants_per_principal: Some(MAX_PERMISSION_GRANTS_CEILING),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(limits.max_requirements, 1024);
    assert_eq!(limits.max_grants_per_principal, limits.max_grants);
    for (name, ceiling) in [
        ("maxGrants", MAX_PERMISSION_GRANTS_CEILING),
        ("maxGrantsPerPrincipal", MAX_PERMISSION_GRANTS_CEILING),
        ("maxRequirements", MAX_PERMISSION_REQUIREMENTS_CEILING),
    ] {
        for invalid in [0, ceiling + 1] {
            let options = serde_json::from_value(json!({name: invalid})).unwrap();
            assert_eq!(
                permission_limits(&options),
                Err(InvalidLimit { name, ceiling })
            );
        }
    }
}

#[test]
fn principal_keys_require_catalog_and_artifact_facts() {
    let input = web();
    let PermissionPrincipal::Verified {
        manifest_key,
        artifact_hash,
    } = input.request.principal
    else {
        panic!("expected the signed fixture")
    };
    for bad in [
        "my-napplet".to_owned(),
        manifest_key.replace("35129", "5129"),
        manifest_key.replace("35129", "00000"),
        manifest_key.replace("my-napplet", ""),
        manifest_key.replace("my-napplet", "line\u{2028}break"),
        format!("nip5d:15129:{}", artifact_hash.to_uppercase()),
    ] {
        let principal = PermissionPrincipal::Verified {
            manifest_key: bad,
            artifact_hash: artifact_hash.clone(),
        };
        assert_eq!(permission_principal_key(&principal), Err(InvalidPrincipal));
    }
    let principal = PermissionPrincipal::Verified {
        manifest_key,
        artifact_hash: artifact_hash.to_uppercase(),
    };
    assert_eq!(permission_principal_key(&principal), Err(InvalidArtifact));
    let dev = PermissionPrincipal::Development {
        target: String::new(),
        artifact_hash,
    };
    assert_eq!(permission_principal_key(&dev), Err(InvalidPrincipal));
}

#[test]
fn host_tokens_are_bounded_by_utf16_length_and_grant_lifetime() {
    let w = web();
    let initial = create_permission_state();
    let put = |grant| put_permission_grant(&initial, &grant, &w.options);
    let mut grant = w.grants["once"].clone();
    grant.id = "🌍".repeat(128);
    assert!(put(grant.clone()).is_ok());
    grant.id.push('!');
    assert_eq!(put(grant), Err(InvalidGrant));
    let malformed = |name: &str, session_id: Option<&str>, request_id: Option<&str>| {
        put(PermissionGrant {
            session_id: session_id.map(str::to_owned),
            request_id: request_id.map(str::to_owned),
            ..w.grants[name].clone()
        })
    };
    assert_eq!(malformed("session", None, None), Err(InvalidSession));
    assert_eq!(malformed("session", Some("s\0"), None), Err(InvalidSession));
    assert_eq!(
        malformed("session", Some("s"), Some("q")),
        Err(UnexpectedRequest)
    );
    assert_eq!(malformed("once", Some("s"), None), Err(MissingRequest));
    assert_eq!(malformed("once", Some("s"), Some("")), Err(MissingRequest));
    assert_eq!(
        malformed("access", Some("s"), None),
        Err(InvalidPersistentGrant)
    );
    assert_eq!(
        malformed("access", None, Some("q")),
        Err(InvalidPersistentGrant)
    );
    assert_eq!(
        put(PermissionGrant {
            principal: w.other,
            ..w.grants["access"].clone()
        }),
        Err(InvalidPersistentGrant)
    );
}

#[test]
fn request_validation_rejects_empty_unbound_and_oversize_inputs() {
    let w = web();
    let state = create_permission_state();
    let evaluate = |request| evaluate_permissions(&state, &request, &w.options);
    for request in [
        PermissionRequest {
            session_id: String::new(),
            ..w.request.clone()
        },
        PermissionRequest {
            request_id: "r".repeat(257),
            ..w.request.clone()
        },
        PermissionRequest {
            requirements: vec![],
            ..w.request.clone()
        },
        PermissionRequest {
            requirements: vec![w.permissions["link"].clone(); MAX_PERMISSION_REQUIREMENTS + 1],
            ..w.request.clone()
        },
    ] {
        assert_eq!(evaluate(request), Err(InvalidRequest));
    }
    let mut valid = w.request;
    valid.requirements = vec![w.permissions["link"].clone(); MAX_PERMISSION_REQUIREMENTS];
    assert_eq!(
        evaluate(valid).unwrap().missing.len(),
        MAX_PERMISSION_REQUIREMENTS
    );
}

#[test]
fn host_categories_constrain_domain_operation_and_matching() {
    let w = web();
    let requirement = |name: &str| w.permissions[name].clone();
    let normalize = |req| normalize_requirement(&req, &w.options);
    for name in ["", "FS", "-link", "link.open", "9", "fs\0"] {
        assert_eq!(
            normalize(PermissionRequirement::interface(name)),
            Err(InvalidOperation)
        );
    }
    assert_eq!(
        normalize(PermissionRequirement {
            operation: "a".repeat(129),
            ..requirement("link")
        }),
        Err(InvalidOperation)
    );
    assert_eq!(
        normalize(PermissionRequirement {
            scope: PermissionScope::exact("other"),
            ..requirement("link")
        }),
        Err(InvalidInterface)
    );
    assert_eq!(
        normalize(PermissionRequirement {
            operation: "link.open".into(),
            ..requirement("link")
        }),
        Err(InvalidInterface)
    );
    for operation in ["link", "link.", "other.open"] {
        assert_eq!(
            normalize(PermissionRequirement {
                operation: operation.into(),
                ..requirement("network")
            }),
            Err(OperationMismatch)
        );
    }
    assert_eq!(
        normalize(PermissionRequirement {
            scope: PermissionScope::directory("/"),
            ..requirement("network")
        }),
        Err(InvalidNetwork)
    );
    assert_eq!(
        normalize(PermissionRequirement {
            scope: PermissionScope::origin("https://example.com"),
            ..requirement("resource")
        }),
        Err(InvalidResource)
    );
    assert_eq!(
        normalize(PermissionRequirement {
            scope: PermissionScope::ice("turn:relay.example"),
            ..requirement("extension")
        }),
        Err(UnknownCategory)
    );
    assert_eq!(
        normalize_requirement(&requirement("extension"), &Default::default()),
        Err(UnknownCategory)
    );
    assert_eq!(String::from(requirement("resource").category), "resource");
    assert_eq!(
        PermissionCategory::try_from("payment".to_owned()),
        Err(UnknownCategory)
    );
    assert_eq!(
        normalize_permission_scope(&PermissionScope::exact("🌍".repeat(2049))),
        Err(InvalidScope)
    );
}

#[test]
fn ice_matching_is_independent_of_origins_and_transport() {
    let w = web();
    let mut endpoint = w.permissions["network"].clone();
    endpoint.scope = PermissionScope::ice("TURN:RELAY.EXAMPLE?transport=udp");
    let mut state = create_permission_state();
    for grant in [&w.grants["access"], &w.grants["network"]] {
        state = put_permission_grant(&state, grant, &w.options).unwrap();
    }
    let mut request = w.request;
    request.requirements = vec![endpoint.clone()];
    let decide = |state: &PermissionState, req: &PermissionRequest| {
        evaluate_permissions(state, req, &w.options)
            .unwrap()
            .decision
    };
    assert_eq!(decide(&state, &request), Ask);
    let grant = PermissionGrant {
        id: "ice".into(),
        permission: endpoint,
        ..w.grants["network"].clone()
    };
    state = put_permission_grant(&state, &grant, &w.options).unwrap();
    assert_eq!(decide(&state, &request), Allow);
    for value in [
        "turn:relay.example:3478?transport=tcp",
        "turn:other.example:3478?transport=udp",
        "turns:relay.example:5349",
    ] {
        request.requirements[0].scope = PermissionScope::ice(value);
        assert_eq!(decide(&state, &request), Ask);
    }
}

#[test]
fn directory_access_is_limited_to_virtual_descendants() {
    let w = web();
    let mut state = create_permission_state();
    for grant in [&w.grants["fs"], &w.grants["directory"]] {
        state = put_permission_grant(&state, grant, &w.options).unwrap();
    }
    let mut request = w.request;
    request.requirements = vec![w.permissions["file"].clone()];
    request.requirements[0].scope = PermissionScope::exact("/shared");
    assert_eq!(
        evaluate_permissions(&state, &request, &w.options)
            .unwrap()
            .decision,
        Allow
    );
    request.requirements[0].scope = PermissionScope::exact("/shared/./child");
    assert_eq!(
        evaluate_permissions(&state, &request, &w.options),
        Err(InvalidSegment)
    );
    let mut root = w.grants["directory"].clone();
    root.permission.scope = PermissionScope::directory("/");
    state = put_permission_grant(&state, &root, &w.options).unwrap();
    request.requirements[0].scope = PermissionScope::exact("/other");
    assert_eq!(
        evaluate_permissions(&state, &request, &w.options)
            .unwrap()
            .decision,
        Allow
    );
    request.requirements[0].scope = PermissionScope::exact("opaque:other");
    assert_eq!(
        evaluate_permissions(&state, &request, &w.options)
            .unwrap()
            .decision,
        Ask
    );
}

#[test]
fn admission_protects_persistent_once_and_pinned_session_grants() {
    let w = web();
    let limits = PermissionPolicyOptions {
        max_grants: Some(2),
        ..Default::default()
    };
    let initial = create_permission_state();
    let stored = [w.grants["access"].clone(), w.grants["once"].clone()];
    let state = admit_permission_grants(&initial, &stored, &limits, &[])
        .unwrap()
        .state;
    let session = w.grants["session"].clone();
    let other = PermissionGrant {
        principal: w.other,
        id: "other".into(),
        ..session.clone()
    };
    let incoming = [session.clone(), other.clone()];
    assert_eq!(
        admit_permission_grants(&state, &incoming, &limits, &[]),
        Err(MixedPrincipals)
    );
    for grant in incoming {
        assert_eq!(
            admit_permission_grants(&state, &[grant], &limits, &[]),
            Err(GrantLimitExceeded)
        );
    }
    assert_eq!(
        put_permission_grant(&state, &session, &limits),
        Err(GrantLimitExceeded)
    );
    let replacement = put_permission_grant(&state, &stored[0], &limits).unwrap();
    assert_eq!(replacement.grants()[1], stored[0]);
    assert_eq!(state.grants(), stored);
    let one = PermissionPolicyOptions {
        max_grants: Some(1),
        ..Default::default()
    };
    assert_eq!(
        admit_permission_grants(&initial, &stored, &one, &[]),
        Err(GrantLimitExceeded)
    );
    let pinned = put_permission_grant(&initial, &session, &one).unwrap();
    assert_eq!(
        admit_permission_grants(&pinned, &[other], &one, &[session.id]),
        Err(GrantLimitExceeded)
    );
}

#[test]
fn storage_refuses_a_document_with_any_damaged_or_unregistered_entry() {
    let w = web();
    assert_eq!(
        deserialize_permissions(&w.serialized, &Default::default()),
        Err(InvalidState)
    );
    let limited = PermissionPolicyOptions {
        max_grants: Some(2),
        ..w.options.clone()
    };
    assert_eq!(
        deserialize_permissions(&w.serialized, &limited),
        Err(InvalidState)
    );
    for raw in [
        "{",
        "null",
        r#"{"version":1,"grants":[null]}"#,
        r#"{"version":1,"grants":[{"permission":{"scope":[]},"principal":{}}]}"#,
    ] {
        assert_eq!(deserialize_permissions(raw, &w.options), Err(InvalidState));
    }
    let invalid = " ".repeat(2 * 1024 * 1024) + &w.serialized;
    assert_eq!(
        deserialize_permissions(&invalid, &w.options),
        Err(InvalidState)
    );
}

#[test]
fn durable_storage_budget_applies_on_write_as_well_as_load() {
    let w = web();
    let mut template = w.grants["resource"].clone();
    template.permission.scope = PermissionScope::exact("x".repeat(4096));
    let grants: Vec<_> = (0..512)
        .map(|id| PermissionGrant {
            id: id.to_string(),
            ..template.clone()
        })
        .collect();
    let admitted =
        admit_permission_grants(&create_permission_state(), &grants, &w.options, &[]).unwrap();
    assert_eq!(
        serialize_permissions(&admitted.state),
        Err(DocumentTooLarge)
    );
}

#[test]
fn malformed_rule_tables_and_ambiguous_targets_are_rejected() {
    let rules = create_permission_rules();
    let target = PermissionRuleTarget {
        domain: Some("link".into()),
        operation: Some("link.open".into()),
        ..Default::default()
    };
    assert_eq!(
        set_permission_rule(&rules, &target, Some(Deny)),
        Err(AmbiguousTarget)
    );
    let invalid = PermissionRuleTarget {
        napplet: Some(String::new()),
        ..Default::default()
    };
    assert_eq!(
        set_permission_rule(&rules, &invalid, Some(Allow)),
        Err(InvalidSubject)
    );
    let mut global = PermissionRuleScope::default();
    for domain in ["Not A Domain", "_first", "a.b", ""] {
        global.domains = [(domain.into(), Allow)].into();
        assert_eq!(
            PermissionRules::from_scopes(global.clone(), Default::default()),
            Err(InvalidRule)
        );
    }
    global.domains.clear();
    for name in ["link", "link.", ".open", "link._", "link.open!"] {
        global.operations = [(name.into(), Ask)].into();
        assert_eq!(
            PermissionRules::from_scopes(global.clone(), Default::default()),
            Err(InvalidRule)
        );
    }
    global.operations = (0..513).map(|n| (format!("test.a{n}"), Ask)).collect();
    assert_eq!(
        PermissionRules::from_scopes(global, Default::default()),
        Err(RuleLimitExceeded)
    );
    let napplets = (0..257)
        .map(|n| (format!("subject-{n}"), PermissionRuleScope::default()))
        .collect();
    assert_eq!(
        PermissionRules::from_scopes(Default::default(), napplets),
        Err(RuleLimitExceeded)
    );
    assert_eq!(rules.global().default, Some(Ask));
    assert!(rules.napplets().is_empty());
}

#[test]
fn damaged_rule_store_fails_as_a_unit() {
    for raw in [
        "{",
        "[]",
        r#"{"version":1}"#,
        r#"{"version":1,"default":"allow","domains":{"fs":"sometimes"}}"#,
        r#"{"version":1,"default":"allow","napplets":{"bad":[]}}"#,
        r#"{"version":1,"default":"allow","napplets":{"bad":{"operations":{"link":"allow"}}}}"#,
        r#"{"version":1,"default":"deny","napplets":{"test":{"default":null}}}"#,
        r#"{"version":1,"default":"allow","napplets":{"":{"domains":{"link":"allow"}}}}"#,
    ] {
        assert_eq!(deserialize_permission_rules(raw), Err(InvalidRules));
    }
    let foreign = r#"{"version":2,"default":"allow"}"#;
    assert_eq!(
        deserialize_permission_rules(foreign),
        Err(UnsupportedVersion)
    );
    let raw = r#"{"version":1,"default":"ask","napplets":{"empty":{}}}"#;
    assert_eq!(
        deserialize_permission_rules(raw).unwrap(),
        create_permission_rules()
    );
    assert_eq!(
        deserialize_permission_rules(&(" ".repeat(512 * 1024) + raw)),
        Err(InvalidRules)
    );
}

#[test]
fn invalid_options_cannot_install_load_or_use_grants() {
    let w = web();
    let state = create_permission_state();
    let grants = [&w.grants["access"]];
    let policy = PermissionPolicyOptions {
        max_grants: Some(0),
        ..w.options
    };
    let expected = InvalidLimit {
        name: "maxGrants",
        ceiling: MAX_PERMISSION_GRANTS_CEILING,
    };
    assert_eq!(
        put_permission_grant(&state, grants[0], &policy),
        Err(expected)
    );
    assert_eq!(
        admit_permission_grants(&state, &[], &policy, &[]),
        Err(expected)
    );
    assert_eq!(
        deserialize_permissions(&w.serialized, &policy),
        Err(InvalidState)
    );
    assert_eq!(
        consume_permission_grants(&state, &w.request, &policy),
        Err(expected)
    );
}

#[test]
fn invalid_principals_invalidate_the_whole_transaction() {
    let mut w = web();
    let state = create_permission_state();
    let principal = PermissionPrincipal::Development {
        target: "dev".into(),
        artifact_hash: String::new(),
    };
    w.request.principal = principal.clone();
    let grant = PermissionGrant {
        principal,
        ..w.grants["session"].clone()
    };
    assert_eq!(
        admit_permission_grants(&state, &[grant], &w.options, &[]),
        Err(InvalidArtifact)
    );
    assert_eq!(
        evaluate_permissions(&state, &w.request, &w.options),
        Err(InvalidArtifact)
    );
}
