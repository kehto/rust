//! Browser policy and signed-document vectors from kehto/web cce65053.
//! Regenerate with `projection-web.mjs` beside this file.
use kehto_firewall::PermissionRequirement;
use kehto_nip::{NostrEvent, ResolveNappletOptions, resolve_napplet, verify_artifact};
use kehto_shell::projection::*;
use serde::Deserialize;

#[derive(Deserialize)]
struct Document {
    event: NostrEvent,
    html: String,
    error: Option<String>,
    expected: Option<String>,
    #[serde(rename = "cspOnly")]
    csp_only: Option<String>,
}

#[derive(Deserialize)]
struct Policy {
    options: NappletCspOptions,
    csp: String,
    meta: String,
}

#[derive(Deserialize)]
struct Admitted {
    isolated: String,
    direct: String,
    development: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Vectors {
    documents: Vec<Document>,
    legacy: NostrEvent,
    policies: Vec<Policy>,
    sources: Vec<BrowserRemoteSource>,
    requirements: Vec<PermissionRequirement>,
    host_meta: String,
    host_base: String,
    referrer_meta: String,
    bindings: std::collections::BTreeMap<String, serde_json::Value>,
    admitted: Admitted,
}

fn vectors() -> Vectors {
    serde_json::from_str(include_str!("projection-vectors.json")).unwrap()
}

#[test]
fn typed_inc_is_an_explicit_value_model_on_a_checked_document() {
    let defaults = TypedInc::default();
    assert_eq!(defaults.max_payload_bytes(), 1 << 20);
    assert_eq!(TypedInc::new(0), None);
    assert_eq!(TypedInc::new(u32::MAX), None);
    let model = TypedInc::new(2 << 20).unwrap();
    let options = NappletCompatOptions {
        intent_over_inc: false,
    };
    let domains = ["inc".into()];
    let prelude = model.render_prelude(&domains, &options).unwrap();
    assert!(prelude.contains(r#""typedIncLimit":2097152"#));
    assert!(prelude.contains(r#""intentOverInc":false"#));
    assert!(WEB_INC_JS.contains("export function prepareIncMessage"));
    assert!(!prelude.contains("export function prepareIncMessage"));
    let strict = render_napplet_namespace_prelude_with_options(&domains, &options).unwrap();
    assert!(!strict.contains(r#""typedIncLimit":"#));
    for doc in vectors().documents {
        let artifact = verify_artifact(&doc.event, doc.html.as_bytes()).unwrap();
        let prepared = model.prepare_srcdoc(&artifact, &domains, &[], &options);
        if doc.expected.is_some() {
            let html = prepared.unwrap();
            let expected =
                prepare_napplet_srcdoc_with_options(&artifact, &domains, &[], &options).unwrap();
            assert_eq!(html.replace(&prelude, &strict), expected);
            assert_eq!(artifact.bytes(), doc.html.as_bytes());
        } else {
            assert!(prepared.is_err());
        }
    }
}

#[test]
fn signed_documents_match_the_reference_outside_the_independently_verified_binding() {
    let domains = ["theme".to_string()];
    let binding = render_napplet_namespace_prelude(&domains).unwrap();
    for doc in vectors().documents {
        let artifact = verify_artifact(&doc.event, doc.html.as_bytes()).unwrap();
        let projected = prepare_napplet_srcdoc(&artifact, &domains);
        match doc.error.as_deref() {
            Some("frame") => assert_eq!(projected, Err(ProjectionError::NestedContext)),
            Some("hint") => assert_eq!(projected, Err(ProjectionError::ResourceHint)),
            None => {
                let srcdoc = projected.unwrap();
                let protected =
                    inject_napplet_csp(&artifact, &NappletCspOptions::default()).unwrap();
                assert_eq!(protected.to_html(), doc.csp_only.unwrap());
                assert_eq!(
                    inject_napplet_namespace_prelude(&protected, &domains).unwrap(),
                    srcdoc
                );
                assert_eq!(srcdoc.matches(&binding).count(), 1);
                assert!(
                    srcdoc
                        .to_ascii_lowercase()
                        .contains("<head><meta http-equiv=\"content-security-policy\"")
                );
                assert!(srcdoc.find("Content-Security-Policy") < srcdoc.find(&binding));
                assert_eq!(srcdoc.replace(&binding, ""), doc.expected.unwrap());
                assert_eq!(artifact.bytes(), doc.html.as_bytes());
            }
            other => panic!("unexpected web result {other:?}"),
        }
    }
}

#[test]
fn a_verified_legacy_aggregate_still_cannot_be_projected() {
    let fixture = vectors();
    let artifact = resolve_napplet(ResolveNappletOptions::new(&fixture.legacy, |_, _| {
        Ok(fixture.documents[0].html.as_bytes().to_vec())
    }))
    .unwrap();
    assert_eq!(
        prepare_napplet_srcdoc(&artifact, &[]),
        Err(ProjectionError::LegacyManifest)
    );
    assert_eq!(
        prepare_napplet_srcdoc_with_sources(&artifact, &[], &fixture.sources),
        Err(ProjectionError::LegacyManifest)
    );
}

#[test]
fn only_real_bindings_can_be_granted() {
    let domains = SUPPORTED_DOMAINS
        .iter()
        .map(|s| s.to_string())
        .collect::<Vec<_>>();
    let binding = render_napplet_namespace_prelude(&domains).unwrap();
    assert_eq!(domains, vectors().bindings.into_keys().collect::<Vec<_>>());
    assert_eq!(binding.matches("</script>").count(), 1);
    assert!(!binding.contains("__KEHTO_DOMAINS__"));
    let expected = render_napplet_namespace_prelude(&["theme".into()]).unwrap();
    assert_eq!(
        expected,
        render_napplet_namespace_prelude(&["theme".into(), "theme".into()]).unwrap()
    );
    for name in [
        "",
        " shell",
        "perm:theme",
        "llm",
        "toString",
        "</script><script>",
    ] {
        assert_eq!(
            render_napplet_namespace_prelude(&[name.into()]),
            Err(ProjectionError::UnsupportedDomain)
        );
    }
}

#[test]
fn host_can_reserve_intent_delivery_for_the_canonical_handler() {
    let doc = vectors().documents.remove(0);
    let artifact = verify_artifact(&doc.event, doc.html.as_bytes()).unwrap();
    assert_eq!(validate_napplet_markup(&artifact), Ok(()));
    let domains = ["intent".to_owned(), "inc".to_owned()];
    let defaults: NappletCompatOptions = serde_json::from_str("{}").unwrap();
    assert!(defaults.intent_over_inc);
    let strict = NappletCompatOptions {
        intent_over_inc: false,
    };
    assert_eq!(
        serde_json::to_string(&strict).unwrap(),
        r#"{"intentOverInc":false}"#
    );
    let compatible =
        prepare_napplet_srcdoc_with_options(&artifact, &domains, &[], &defaults).unwrap();
    let canonical = prepare_napplet_srcdoc_with_options(&artifact, &domains, &[], &strict).unwrap();
    assert_eq!(
        compatible,
        prepare_napplet_srcdoc_with_sources(&artifact, &domains, &[]).unwrap()
    );
    assert!(compatible.contains(r#"{"intentOverInc":true});</script>"#));
    assert_eq!(
        canonical,
        compatible.replace(r#"{"intentOverInc":true}"#, r#"{"intentOverInc":false}"#)
    );
    assert_ne!(canonical, compatible);
}

#[test]
fn host_scans_decode_html_entities_but_skip_non_markup() {
    for name in [
        "iframe",
        "frame",
        "frameset",
        "object",
        "embed",
        "portal",
        "fencedframe",
    ] {
        let markup = format!("<template><{name}/></template>");
        assert!(napplet_markup_has_frame(&markup));
        assert_eq!(
            assert_napplet_has_no_frame(&markup),
            Err(ProjectionError::NestedContext)
        );
    }
    for markup in [
        "<div title='<iframe>'>",
        "<!-- <frame> -->",
        "<script>const text = '<iframe>'</script>",
        "<style>/* <iframe> */</style>",
        "<textarea><iframe></textarea>",
        "<title>frame</title>",
        "🔥",
    ] {
        assert!(!napplet_markup_has_frame(markup), "{markup}");
    }
    for rel in ["ICON\nPrEconNecT", "pre&#x72;ender", "dns-prefetch"] {
        let markup = format!("<template><link data-label='>' rel='{rel}'></template>");
        assert!(napplet_markup_has_resource_hint(&markup));
        assert_eq!(
            assert_napplet_has_no_resource_hint(&markup),
            Err(ProjectionError::ResourceHint)
        );
    }
    assert!(!napplet_markup_has_resource_hint(
        "<link rel=icon href='?x=3&amp;y=1'>"
    ));
}

#[test]
fn permissions_and_policies_match_web_outputs() {
    let vectors = vectors();
    assert_eq!(render_napplet_frame_policy_meta(), vectors.host_meta);
    assert_eq!(render_napplet_host_base(), vectors.host_base);
    assert_eq!(render_napplet_referrer_policy_meta(), vectors.referrer_meta);
    assert_eq!(
        classify_browser_remote_sources(&vectors.sources).unwrap(),
        vectors.requirements
    );
    for policy in vectors.policies {
        assert_eq!(build_napplet_csp(&policy.options).unwrap(), policy.csp);
        assert_eq!(
            render_napplet_csp_meta(&policy.options).unwrap(),
            policy.meta
        );
    }
}

#[test]
fn approved_directives_are_independent_and_modes_cannot_mix() {
    use BrowserLaunchMode::*;
    let fixtures = vectors();
    let input = &fixtures.documents[0];
    let artifact = verify_artifact(&input.event, input.html.as_bytes()).unwrap();
    let closed = prepare_napplet_srcdoc_with_sources(&artifact, &[], &[]).unwrap();
    for mode in [Isolated, MediatedResource] {
        let csp = build_approved_napplet_csp(mode, &[]).unwrap();
        assert_eq!(
            format!("{csp}; {TRUSTED_TYPES_DIRECTIVES}"),
            fixtures.admitted.isolated
        );
        assert!(closed.contains(&csp));
        assert!(csp.contains("connect-src 'none'"));
        assert!(!csp.contains("https://"));
        assert_eq!(
            build_approved_napplet_csp(mode, &fixtures.sources),
            Err(ProjectionError::LaunchModeMismatch)
        );
    }
    assert_eq!(
        build_approved_napplet_csp(DirectNetwork, &[]),
        Err(ProjectionError::LaunchModeMismatch)
    );
    let granted = build_approved_napplet_csp(DirectNetwork, &fixtures.sources).unwrap();
    assert_eq!(
        format!("{granted}; {TRUSTED_TYPES_DIRECTIVES}"),
        fixtures.admitted.direct
    );
    for directive in [
        "connect-src",
        "script-src",
        "style-src",
        "font-src",
        "img-src",
        "worker-src",
        "media-src",
    ] {
        let rule = granted
            .split("; ")
            .find(|item| item.starts_with(&format!("{directive} ")))
            .unwrap();
        assert!(rule.contains(&format!("https://{directive}.example.test")));
    }
    assert!(granted.contains("script-src-attr 'none'"));
    assert!(granted.contains("frame-src 'none'"));
    assert!(
        prepare_napplet_srcdoc_with_sources(&artifact, &[], &fixtures.sources)
            .unwrap()
            .contains(&granted)
    );
    let with_base =
        |base| build_approved_napplet_csp_with_base(DirectNetwork, &fixtures.sources, Some(base));
    let development = with_base("https://script-src.example.test").unwrap();
    assert_eq!(
        format!("{development}; {TRUSTED_TYPES_DIRECTIVES}"),
        fixtures.admitted.development
    );
    assert!(development.contains("base-uri https://script-src.example.test"));
    for origin in [
        "wss://relay.example.test",
        "https://other.example.test",
        "https://script-src.example.test/",
        "https://script-src.example.test/blocked",
    ] {
        assert_eq!(with_base(origin), Err(ProjectionError::InvalidOrigin));
    }
}

#[test]
fn deny_unreviewed_or_malformed_browser_origins() {
    let source = |directive: &str, origin: &str| BrowserRemoteSource {
        directive: directive.into(),
        origin: origin.into(),
    };
    let grant = source("connect-src", "https://a.example");
    assert_eq!(
        classify_browser_remote_sources(&vec![grant; 129]),
        Err(ProjectionError::TooManySources)
    );
    assert_eq!(
        classify_browser_remote_sources(&[source("frame-src", "https://a.example")]),
        Err(ProjectionError::UnsupportedDirective)
    );
    assert_eq!(
        classify_browser_remote_sources(&[source("img-src", "wss://relay.example")]),
        Err(ProjectionError::InvalidOrigin)
    );
    for origin in [
        "*",
        "https:",
        "https://*.example",
        "data:",
        "ftp://files.example",
        "blob:https://a.example/id",
        "https://a.example/path",
        "https://a.example/path/..",
        "https://a.example?query",
        "https://a.example#hash",
        "https://user:pass@a.example",
        "https://a.example:*",
        "https://a.example\n",
        "https://a.example;script-src",
        "https://a.example%3Bscript-src",
        "https://a.example\\",
    ] {
        assert_eq!(
            classify_browser_remote_sources(&[source("connect-src", origin)]),
            Err(ProjectionError::InvalidOrigin),
            "{origin:?}"
        );
    }
}

#[test]
fn document_and_policy_helpers_propagate_grant_failures() {
    let doc = vectors().documents.remove(0);
    let artifact = verify_artifact(&doc.event, doc.html.as_bytes()).unwrap();
    let error = ProjectionError::InvalidOrigin;
    let origin = "https://site.test/path".to_owned();
    let invalid = BrowserRemoteSource {
        origin: origin.clone(),
        directive: "img-src".into(),
    };
    assert_eq!(
        prepare_napplet_srcdoc(&artifact, &["unsupported".into()]),
        Err(ProjectionError::UnsupportedDomain)
    );
    assert_eq!(
        prepare_napplet_srcdoc_with_sources(&artifact, &[], &[invalid]),
        Err(error)
    );
    let mut options = NappletCspOptions {
        connect_origins: vec![origin.clone()],
        ..Default::default()
    };
    assert_eq!(render_napplet_csp_meta(&options), Err(error));
    assert!(matches!(
        inject_napplet_csp(&artifact, &options),
        Err(ProjectionError::InvalidOrigin)
    ));
    options.connect_origins.clear();
    options
        .directives
        .insert("connect-src".into(), vec![origin]);
    assert_eq!(build_napplet_csp(&options), Err(error));
}

#[test]
fn custom_policy_refuses_injection_and_bootstrap_suppression() {
    let policy = |name: &str, sources: &[&str]| {
        let mut options = NappletCspOptions::default();
        options
            .directives
            .insert(name.into(), sources.iter().map(|s| s.to_string()).collect());
        build_napplet_csp(&options)
    };
    for key in [
        "sandbox",
        "frame-ancestors",
        "report-to",
        "trusted-types",
        "script-src ",
    ] {
        assert_eq!(
            policy(key, &["'none'"]),
            Err(ProjectionError::UnsupportedDirective)
        );
    }
    for item in [
        "",
        "data:;connect-src *",
        "data: blob:",
        "<script>",
        "\"",
        "x'y",
        "'bogus'",
        "'sha256-!'",
        "'unsafe-eval'",
        "a,b",
    ] {
        assert_eq!(
            policy("img-src", &[item]),
            Err(ProjectionError::InvalidSource)
        );
    }
    assert_eq!(policy("img-src", &[]), Err(ProjectionError::InvalidSource));
    assert_eq!(
        policy("img-src", &["data:", "data:"]),
        policy("img-src", &["data:"])
    );
    assert_eq!(
        policy("img-src", &["'none'", "blob:"]),
        Err(ProjectionError::InvalidSource)
    );
    assert_eq!(
        policy("connect-src", &["https://ungranted.example"]),
        Err(ProjectionError::UngrantedConnection)
    );
    for key in ["script-src", "script-src-elem"] {
        assert_eq!(
            policy(key, &["'none'"]),
            Err(ProjectionError::BootstrapBlocked)
        );
        for blocked in ["'nonce-YWJj'", "'sha256-YWJj'", "'strict-dynamic'"] {
            assert_eq!(
                policy(key, &["'unsafe-inline'", blocked]),
                Err(ProjectionError::BootstrapBlocked)
            );
        }
    }
}
