//! The host can expose only one optional service or none.

use kehto_conformance::*;
use serde_json::json;

#[test]
fn anchor_priority_and_requests_follow_the_web_fixture() {
    let choices = ["identity", "theme", "storage"];
    assert_eq!(pick_anchor(&choices), Some(AnchorDomain::Storage));
    assert_eq!(pick_anchor(&choices[..2]), Some(AnchorDomain::Theme));
    assert_eq!(pick_anchor(&choices[..1]), Some(AnchorDomain::Identity));
    assert_eq!(pick_anchor(&["shell", "relay"]), None);
    assert_eq!(
        AnchorDomain::Storage.request("read"),
        json!({"type":"storage.get","id":"read","key":"conformance-anchor"})
    );
    assert_eq!(
        AnchorDomain::Theme.request("read"),
        json!({"type":"theme.get","id":"read"})
    );
    assert_eq!(
        AnchorDomain::Identity.request("read"),
        json!({"type":"identity.getPublicKey","id":"read"})
    );
}

#[cfg(feature = "kehto")]
#[test]
fn each_anchor_works_with_and_without_shell_and_without_a_storage_grant() {
    struct Narrow(&'static str);
    impl KehtoTamper for Narrow {
        fn hooks(&self, options: &mut kehto_shell::ShellBridgeOptions) {
            for name in ["storage", "theme", "identity", "inc"] {
                if name != self.0 {
                    options.capabilities.disabled_domains.push(name.into());
                }
            }
        }
    }
    for name in ["theme", "identity", "none"] {
        let mut target = create_kehto_target().with_tamper(Narrow(name));
        let report = run_conformance_with(
            &mut target,
            RunOptions {
                profile: ConformanceProfile::Minimal,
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
        assert!(report.ok, "{name}: {}", format_pretty(&report));
        for row in report
            .checks
            .iter()
            .filter(|row| row.definition.id == "nip5d/readiness-independent")
        {
            if name == "none" {
                assert_eq!(row.outcome.status, CheckStatus::Skip);
                assert!(row.outcome.detail.contains("anchor"));
            } else {
                assert_eq!(row.outcome.status, CheckStatus::Pass);
                assert_eq!(row.outcome.diagnostics.as_ref().unwrap()["anchor"], name);
            }
        }
        assert!(
            !report
                .transcript
                .iter()
                .any(|entry| entry.envelope["type"] == "storage.set")
        );
    }
}
