//! Exercise the real NIP verifier, runtime, browser bridge and service registry.

#![cfg(feature = "kehto")]

use kehto_conformance::*;
use serde_json::{Value, json};

#[test]
fn signed_publications_cover_names_roots_snapshots_and_requirements() {
    let named = verified_probe(ProbeManifest::Named);
    for kind in [
        ProbeManifest::SecondPublisher,
        ProbeManifest::Root,
        ProbeManifest::Snapshot,
        ProbeManifest::RequiresTheme,
    ] {
        let artifact = verified_probe(kind);
        assert!(artifact.event().verify());
        assert_eq!(artifact.index_html(), PROBE_HTML);
        assert_eq!(artifact.artifact_hash(), named.artifact_hash());
        assert_ne!(artifact.event().id, named.event().id);
        if kind != ProbeManifest::RequiresTheme {
            assert_ne!(artifact.catalog_id(), named.catalog_id());
        }
    }
}

#[test]
fn host_side_checks_pass_in_both_shell_modes() {
    for profile in [ConformanceProfile::Minimal, ConformanceProfile::Full] {
        let mut target = create_kehto_target();
        let run = run_conformance_with(
            &mut target,
            RunOptions {
                profile,
                ..RunOptions::default()
            },
            &[
                nip5d_load_scenario(),
                nip5d_wire_scenario(),
                shell_scenario(),
            ],
            |_| {},
        )
        .unwrap();
        assert_eq!(run.summary.total, 46);
        assert!(run.ok, "{}", format_pretty(&run));
        let present = &run.variants[0].advertised_domains;
        assert!(present.iter().any(|d| d == "shell"));
        assert!(
            !run.variants[1]
                .advertised_domains
                .iter()
                .any(|d| d == "shell")
        );
        assert_eq!(present.len() == 5, profile == ConformanceProfile::Minimal);
        assert!(
            run.transcript
                .iter()
                .any(|e| e.envelope["type"] == "shell.init")
        );
        assert!(
            run.checks
                .iter()
                .filter(|c| c.definition.id == "nip5d/sandbox")
                .all(|c| c.outcome.status == CheckStatus::Skip
                    && c.outcome.detail.contains("--browser"))
        );
    }
}

#[test]
fn the_target_never_routes_host_controls_as_applet_messages() {
    let mut target = create_kehto_target().with_runtime(|runtime, _| {
        runtime.unregister_service("keys");
    });
    let mut session = target
        .boot(TargetVariant {
            profile: ConformanceProfile::Full,
            shell: ShellMode::ShellPresent,
        })
        .unwrap();
    let spec = ProbeSpec::new("trusted", ["theme", "identity", "storage"]);
    assert!(matches!(
        session.load_probe(&spec),
        Ok(ProbeEndpoint::Bound(_))
    ));
    assert!(matches!(
        session.load_probe(&spec),
        Ok(ProbeEndpoint::Rejected(_))
    ));
    let options = RunOptions::default();
    let unknown = json!({"type":"acl.revoke","endpoint":"trusted","capability":"state:write"});
    assert!(session.send("trusted", &unknown, &options).is_empty());
    assert_eq!(session.control("unknown", &unknown), None);
    assert_eq!(session.control("acl.revoke", &unknown), Some(json!(true)));
    let denied = session.send(
        "trusted",
        &json!({"type":"storage.set","key":"k","value":"v","id":"r"}),
        &options,
    );
    assert!(denied[0].envelope["error"].is_string());
    assert_eq!(session.control("acl.grant", &unknown), Some(json!(true)));
    let theme = json!({"colors":{"background":"black","text":"white","primary":"red"}});
    assert_eq!(
        session.trigger("host.theme", &theme).unwrap()[0].envelope["theme"],
        theme
    );
    assert_eq!(
        session.trigger("host.identity", &json!("")).unwrap()[0].endpoint,
        "trusted"
    );
    assert_eq!(session.trigger("unsupported", &Value::Null), None);
    assert!(
        session
            .trigger("keys.press", &json!({"endpoint":"trusted"}))
            .is_none()
    );
    session.destroy_endpoint("trusted");
    assert!(session.trigger("host.theme", &theme).unwrap().is_empty());
    session.release_endpoints();
    session.dispose();
}

#[test]
fn inc_probes_require_active_granted_peers_and_respect_the_filter() {
    for filter in ["inc", "identity"] {
        let options = RunOptions {
            profile: ConformanceProfile::Minimal,
            domains: vec![filter.to_string()],
            ..RunOptions::default()
        };
        let report = run_conformance_with(
            &mut create_kehto_target(),
            options,
            &[inc_scenario()],
            |_| {},
        )
        .unwrap();
        assert!(report.ok, "{}", format_pretty(&report));
        if filter == "inc" {
            assert_eq!(report.summary.pass, 8);
            assert!(
                report
                    .transcript
                    .iter()
                    .any(|e| e.envelope["type"] == "inc.channel.closed"
                        && e.envelope["reason"] == "peer destroyed")
            );
        } else {
            assert_eq!(report.summary.skip, 8);
            assert!(report.transcript.is_empty());
        }
    }
}
