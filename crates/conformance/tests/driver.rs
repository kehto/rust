//! Test a trusted process driver without depending on a browser installation.

#![cfg(feature = "kehto")]

use std::process::Command;

use kehto_conformance::*;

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

fn trace(driver: fn() -> Command) -> Result<ConformanceRun, ConformanceHarnessError> {
    let options = RunOptions {
        profile: ConformanceProfile::Minimal,
        ready_timeout_ms: 1234,
        settle_ms: 40,
        ..RunOptions::default()
    };
    let browser = BrowserOptions {
        driver,
        port: Some(1934),
        ..BrowserOptions::from(&options)
    };
    let mut target = create_kehto_target().with_browser(browser);
    run_conformance_with(
        &mut target,
        options,
        &[
            nip5d_load_scenario(),
            nip5d_wire_scenario(),
            shell_scenario(),
        ],
        |_| {},
    )
}

#[test]
fn the_transport_records_actual_boot_traffic_and_requires_evidence() {
    assert_eq!(
        render_probe_artifact().as_bytes(),
        verified_probe(ProbeManifest::Named).bytes()
    );
    let run = trace(|| process("trace")).unwrap();
    // The test driver performs real round trips but sends no DOM observations.
    // The engine must never report a successful sandbox check on that basis.
    assert!(!run.ok);
    assert!(
        run.checks
            .iter()
            .filter(|row| row.definition.id == "nip5d/sandbox")
            .all(|row| row.outcome.status == CheckStatus::Fail)
    );
    let boot: Vec<_> = run
        .transcript
        .iter()
        .filter(|row| row.endpoint == "browser")
        .collect();
    assert_eq!(boot.len(), 6);
    assert_eq!(boot[0].tap, Tap::Frame);
    assert_eq!(boot[0].receivers, Some(1));
    assert_eq!(boot[0].direction, WireDirection::ToRuntime);
    assert_eq!(boot[1].envelope["type"], "shell.init");
    assert_eq!(boot[1].tap, Tap::Host);
    assert_eq!(boot[1].withheld, Some(true));
    assert_eq!(boot[2].receivers, Some(2));
    assert_eq!(boot[3].envelope["id"], "driver");
    assert_eq!(boot[4].variant, "minimal/shell-absent");
    assert_eq!(boot[5].direction, WireDirection::ToNapplet);
    for (index, entry) in run.transcript.iter().enumerate() {
        assert_eq!(entry.seq, index + 1);
        assert!(entry.at >= 0.0);
    }
    assert!(
        run.transcript
            .windows(2)
            .all(|pair| pair[0].at <= pair[1].at)
    );
}

#[test]
fn incomplete_or_invalid_parent_protocol_stops_the_run() {
    type Driver = fn() -> Command;
    let cases: [(Driver, &str); 8] = [
        (
            || Command::new("missing-kehto-browser-driver"),
            "Cannot launch",
        ),
        (|| process("error"), "driver fault"),
        (|| process("early"), "without a bound document"),
        (|| process("malformed"), "Invalid browser response"),
        (|| process("silent"), "without returning observations"),
        (|| process("failed"), "exited with"),
        (|| process("binary"), "UTF-8"),
        (|| process("disconnect"), "Target failed to boot"),
    ];
    for (driver, reason) in cases {
        let error = trace(driver).unwrap_err();
        assert!(error.0.contains(reason), "{error}");
    }
}
