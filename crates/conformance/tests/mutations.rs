//! Negative controls. CI also runs the browser group with the actual signed
//! projection and Chromium. Each fault must produce the web failure set.

#![cfg(feature = "kehto")]

use std::{collections::BTreeSet, process::Command};

use kehto_conformance::*;

fn browser_driver() -> Command {
    let mut command = Command::new("node");
    command
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .args(["--input-type=module", "--eval", BROWSER_HARNESS]);
    command
}

fn verify(spec: &MutationSpec) {
    let fault = create_mutation(&spec.name).unwrap();
    let mut target = create_kehto_target().with_mutation(&fault);
    let options = RunOptions {
        profile: ConformanceProfile::Minimal,
        domains: spec
            .domains
            .clone()
            .unwrap_or_else(|| vec!["storage".into()]),
        ready_timeout_ms: 5000,
        ..RunOptions::default()
    };
    if fault.requires_browser() {
        target = target.with_browser(BrowserOptions {
            driver: browser_driver,
            ..BrowserOptions::from(&options)
        });
    }
    assert_eq!(fault.applied(), 0);
    let run = run_conformance(&mut target, options)
        .unwrap_or_else(|error| panic!("{}: {error}", spec.name));
    let failures: BTreeSet<_> = run
        .checks
        .iter()
        .filter(|check| check.outcome.status == CheckStatus::Fail)
        .map(|check| &check.definition.id)
        .collect();
    let expected: BTreeSet<_> = spec.expect.iter().collect();
    assert!(fault.applied() > 0, "{} never took effect", spec.name);
    assert_eq!(failures, expected, "{} changed other checks", spec.name);
    assert!(run.summary.pass > 10);
}

#[test]
fn web_mutations_change_only_the_predicted_checks() {
    assert_eq!(MUTATIONS.len(), 14);
    assert_eq!(
        create_mutation("other").unwrap_err(),
        "Unknown mutation \"other\""
    );
    let browser = std::env::var_os("KEHTO_TEST_CHROMIUM").is_some();
    let mut exercised = 0;
    for spec in MUTATIONS.iter() {
        if create_mutation(&spec.name).unwrap().requires_browser() && !browser {
            continue;
        }
        verify(spec);
        exercised += 1;
    }
    assert_eq!(exercised, if browser { 14 } else { 8 });
}

#[test]
fn custom_browser_plan_runs_in_an_isolated_signed_document() {
    if std::env::var_os("KEHTO_TEST_CHROMIUM").is_none() {
        return;
    }
    use serde_json::json;
    let options = RunOptions {
        ready_timeout_ms: 5000,
        ..RunOptions::default()
    };
    let mut target = create_kehto_target().with_browser(BrowserOptions {
        driver: browser_driver,
        ..BrowserOptions::from(&options)
    });
    let mut session = target
        .boot(TargetVariant {
            profile: ConformanceProfile::Minimal,
            shell: ShellMode::ShellPresent,
        })
        .unwrap();
    let spec = ProbeSpec::new("held", ["shell", "theme"]);
    let plan = ProbePlan {
        label: "check".into(),
        steps: vec![
            ProbeStep::Mark {
                name: "loaded".into(),
            },
            ProbeStep::WaitSignal { name: "go".into() },
            ProbeStep::Send {
                envelope: json!({"type":"shell.ready"}),
            },
        ],
    };
    let mut probe = ProbeRun::load(&mut *session, &spec, plan, options).unwrap();
    assert!(probe.wait_mark("loaded").unwrap());
    for from in [WindowSource::Parent, WindowSource::Sibling] {
        let forged = probe
            .forge(
                &json!({"type":"shell.init","capabilities":{"domains":["invalid"]},"services":[]}),
                from,
            )
            .unwrap();
        assert_eq!(forged["events"], json!([]));
    }
    probe.signal("go");
    let report = probe.report().unwrap().unwrap();
    assert_eq!(
        report.browser.as_ref().unwrap()["events"][0]["capabilities"]["domains"],
        json!(["shell", "theme"])
    );
    drop(probe);
    let rogue = session
        .load_rogue(&ProbePlan {
            label: "unregistered".into(),
            steps: vec![ProbeStep::Send {
                envelope: json!({"type":"theme.get","id":"probe"}),
            }],
        })
        .unwrap()
        .unwrap();
    assert_eq!(rogue["received"], json!([]));
    assert_eq!(rogue["dispatched"], json!([]));
    let fault = session
        .load_faulted_probe(&spec, BootstrapFault::HelloWithTwoPorts)
        .unwrap()
        .unwrap();
    assert_eq!(fault["revocation"]["reason"], "invalid-hello");
    assert_eq!(fault["wasBound"], false);
    assert_eq!(fault["attempts"], 0);
    let (_, window) = session.open_probe(&spec).unwrap();
    let issue = window
        .unwrap()
        .command(&json!({"op":"unknown"}))
        .unwrap_err();
    assert!(issue.contains("Unknown test window command"));
    session.destroy_endpoint(&spec.label);
}
