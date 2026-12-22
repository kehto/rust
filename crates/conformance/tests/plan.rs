//! Exercise a controlled browser driver through the public plan API.
#![cfg(feature = "kehto")]

use kehto_conformance::*;
use serde_json::json;
use std::process::Command;

const VARIANT: TargetVariant = TargetVariant {
    profile: ConformanceProfile::Minimal,
    shell: ShellMode::ShellPresent,
};

fn process(mode: &str) -> Command {
    let mut command = Command::new("node");
    command.args([
        "--input-type=module",
        "--eval",
        include_str!("driver.mjs"),
        mode,
    ]);
    command
}

fn target(driver: fn() -> Command) -> KehtoTarget {
    create_kehto_target().with_browser(BrowserOptions {
        driver,
        port: Some(1934),
        settle_ms: 40,
        ready_timeout_ms: 1234,
    })
}

fn plan() -> ProbePlan {
    serde_json::from_value(json!({"label":"marked","steps":[
        {"op":"mark","name":"ready"},
        {"op":"waitSignal","name":"go"},
        {"op":"send","envelope":{"type":"storage.get","id":"check","key":"missing"}},
        {"op":"expect","as":"missing","match":{"id":"other"}},
        {"op":"expect","as":"reply","match":{"id":"check","type":"storage.get.result"}},
        {"op":"send","envelope":{"type":"shell.ready"}},
        {"op":"quiet","as":"init"},
        {"op":"mark","name":"done"}
    ]}))
    .unwrap()
}

fn marked(session: &mut dyn TargetSession, browser: bool) {
    let spec = ProbeSpec::new("held", ["storage", "shell"]);
    let mut probe = ProbeRun::load(session, &spec, plan(), RunOptions::default()).unwrap();
    assert_eq!(probe.evidence().artifact, render_probe_artifact());
    assert!(probe.wait_mark("ready").unwrap());
    assert!(probe.wait_mark("ready").unwrap());
    assert!(!probe.wait_mark("done").unwrap());
    assert!(probe.report().unwrap().is_none());
    let attempt = probe.forge(&json!({"type":"shell.init"}), WindowSource::Parent);
    if browser {
        assert_eq!(attempt.unwrap()["events"], json!([]));
    } else {
        assert!(attempt.unwrap_err().contains("browser"));
    }
    probe.signal("go");
    assert!(probe.wait_mark("done").unwrap());
    let report = probe.report().unwrap().unwrap().clone();
    assert_eq!(report.label, "marked");
    assert_eq!(report.marks, ["ready", "done"]);
    assert_eq!(report.values["missing"], json!(null));
    assert_eq!(report.values["reply"]["id"], "check");
    assert_eq!(report.values["init"][0]["type"], "shell.init");
    assert_eq!(report.browser.is_some(), browser);
    assert_eq!(probe.report().unwrap(), Some(&report));
}

#[test]
fn unsupported_steps_and_fields_are_rejected_before_admission() {
    for step in [
        json!({"op":"invoke"}),
        json!({"op":"quiet","as":"ok","since":"last"}),
    ] {
        let value = json!({"label":"unsupported","steps":[step]});
        assert!(serde_json::from_value::<ProbePlan>(value).is_err());
    }
}

#[test]
fn signals_can_arrive_before_their_mark() {
    let mut target = create_kehto_target();
    let mut session = target.boot(VARIANT).unwrap();
    let spec = ProbeSpec::new("early", ["storage", "shell"]);
    let mut held = ProbeRun::load(&mut *session, &spec, plan(), RunOptions::default()).unwrap();
    held.signal("go");
    let report = held.report().unwrap().unwrap();
    assert_eq!(report.marks, ["ready", "done"]);
    assert_eq!(report.values["reply"]["id"], "check");
}

#[test]
fn interactive_start_errors_retire_only_the_disposable_document() {
    type Driver = fn() -> Command;
    let cases: [(Driver, &str); 3] = [
        (|| process("bad-start"), "authenticated document handoff"),
        (|| process("bad-record"), "expected value"),
        (|| process("controller-error"), "controller fault"),
    ];
    for (driver, detail) in cases {
        let mut host = target(driver);
        let mut session = host.boot(VARIANT).unwrap();
        let spec = ProbeSpec::new("control-start", ["theme"]);
        let Err(error) = session.open_probe(&spec) else {
            panic!("unexpected controller")
        };
        assert!(error.contains(detail), "{error}");
        assert_eq!(
            session.revocations().last().unwrap().endpoint,
            "control-start"
        );
        assert!(matches!(
            session.load_probe(&spec),
            Ok(ProbeEndpoint::Bound(_))
        ));
    }
}

#[test]
fn host_side_plan_does_not_fabricate_browser_evidence() {
    let mut target = create_kehto_target();
    let mut session = target.boot(VARIANT).unwrap();
    marked(&mut *session, false);
    assert_eq!(session.revocations()[0].endpoint, "held");
    let spec = ProbeSpec::new("refused", ["storage"]).with_manifest(ProbeManifest::RequiresTheme);
    assert!(ProbeRun::load(&mut *session, &spec, plan(), RunOptions::default()).is_err());
    assert!(
        session
            .load_faulted_probe(&spec, BootstrapFault::HelloWithTwoPorts)
            .unwrap()
            .is_none()
    );
    assert!(session.load_rogue(&plan()).unwrap().is_none());
}

#[test]
fn trusted_driver_synchronizes_events_and_observes_unregistered_requests() {
    let mut target = target(|| process("trace"));
    let mut session = target.boot(VARIANT).unwrap();
    marked(&mut *session, true);
    let spec = ProbeSpec::new("fault", ["theme"]);
    let event = session
        .load_faulted_probe(&spec, BootstrapFault::HelloWithTwoPorts)
        .unwrap()
        .unwrap();
    assert_eq!(event["revocation"]["endpoint"], "fault");
    assert_eq!(event["revocation"]["frameRemoved"], true);
    assert_eq!(event["wasBound"], false);
    assert!(session.load_rogue(&plan()).is_err());
    let plan = ProbePlan {
        label: "rogue".into(),
        steps: vec![
            ProbeStep::Send {
                envelope: json!({"type":"shell.ready"}),
            },
            ProbeStep::Quiet {
                key: "result".into(),
            },
        ],
    };
    let rogue = session.load_rogue(&plan).unwrap().unwrap();
    assert_eq!(rogue["requests"], json!([{"type":"shell.ready"}]));
    let duplicate = ProbeSpec::new("occupied", ["theme"]);
    session.load_probe(&duplicate).unwrap();
    assert!(session.open_probe(&duplicate).is_err());
    assert!(
        session
            .load_faulted_probe(&duplicate, BootstrapFault::WindowMessage)
            .is_err()
    );
}

#[test]
fn rejected_controller_messages_release_the_prepared_document() {
    let spec = ProbeSpec::new("fault", ["theme"]);
    let mut bad = target(|| process("bad-reason"));
    let mut session = bad.boot(VARIANT).unwrap();
    assert!(
        session
            .load_faulted_probe(&spec, BootstrapFault::HelloWithoutPort)
            .is_err()
    );
    assert_eq!(session.revocations().last().unwrap().endpoint, "fault");
    let mut wrong = target(|| process("bad-response"));
    let mut host = wrong.boot(VARIANT).unwrap();
    let mut held = ProbeRun::load(&mut *host, &spec, plan(), RunOptions::default()).unwrap();
    let err = held
        .forge(&json!({"type":"shell.init"}), WindowSource::Sibling)
        .unwrap_err();
    assert!(err.contains("observation"));
}
