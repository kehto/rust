//! Check output routing, verdicts and command error boundaries.

use kehto_conformance::{ConformanceRun, cli::*};
use std::fs;

#[derive(Default)]
struct Runner {
    fail: bool,
    harness_error: bool,
}

impl ConformanceRunner for Runner {
    fn execute(&mut self, options: &ConformanceCliOptions) -> Result<ConformanceRun, String> {
        if self.harness_error {
            return Err("target boot failed".into());
        }
        let mut run: ConformanceRun =
            serde_json::from_str(include_str!("web/report.json")).unwrap();
        run.profile = options.profile;
        run.ok = !self.fail;
        Ok(run)
    }

    fn serve_ui(
        &mut self,
        options: &ConformanceCliOptions,
        io: &mut ConformanceCliIo<'_>,
    ) -> Result<(), String> {
        if self.harness_error {
            return Err("port in use".into());
        }
        writeln!(io.stdout, "{}", options.port.unwrap()).unwrap();
        Ok(())
    }
}

fn invoke(args: &[&str], mut runner: Runner) -> (u8, String, String) {
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code = run_conformance_cli(
        args,
        &mut ConformanceCliIo {
            stdout: &mut stdout,
            stderr: &mut stderr,
        },
        &mut runner,
    );
    (
        code,
        String::from_utf8(stdout).unwrap(),
        String::from_utf8(stderr).unwrap(),
    )
}

#[test]
fn command_routes_reports_and_errors_to_separate_streams() {
    let run = |args: &[&str]| invoke(args, Runner::default());
    assert_eq!(
        run(&["--help"]),
        (0, format!("{CONFORMANCE_HELP}\n"), String::new())
    );
    assert_eq!(
        run(&["--ui", "--port", "8910"]),
        (0, "8910\n".into(), String::new())
    );
    let (code, stdout, stderr) = run(&["--profile", "invalid"]);
    assert_eq!((code, stdout.len()), (2, 0));
    assert!(stderr.starts_with("kehto conformance: --profile must be"));
    let (code, stdout, stderr) = run(&["--reporter", "json"]);
    assert_eq!((code, stderr.len()), (0, 0));
    let report: ConformanceRun = serde_json::from_str(&stdout).unwrap();
    assert!(report.ok);

    let (code, stdout, stderr) = invoke(
        &["--profile", "minimal", "--reporter", "junit"],
        Runner {
            fail: true,
            harness_error: false,
        },
    );
    assert_eq!((code, stderr.len()), (1, 0));
    assert_eq!(stdout, include_str!("web/report.junit"));
}

#[test]
fn harness_and_io_errors_have_exit_code_two() {
    for (args, reason) in [
        (&["--browser"], "target boot failed"),
        (&["--ui"], "port in use"),
    ] {
        let (code, stdout, stderr) = invoke(
            args,
            Runner {
                fail: false,
                harness_error: true,
            },
        );
        assert_eq!((code, stdout.len()), (2, 0));
        assert_eq!(
            stderr,
            format!("kehto conformance: harness error: {reason}\n")
        );
    }
    let (code, stdout, stderr) = invoke(&["--out", "."], Runner::default());
    assert_eq!((code, stdout.len()), (2, 0));
    assert!(stderr.contains("cannot write report"));
    let mut buffer = [];
    let mut errors = Vec::new();
    let mut io = ConformanceCliIo {
        stdout: &mut buffer.as_mut_slice(),
        stderr: &mut errors,
    };
    assert_eq!(
        run_conformance_cli(&["--help"], &mut io, &mut Runner::default()),
        2
    );
    assert_eq!(run_conformance_cli(&[], &mut io, &mut Runner::default()), 2);
}

#[test]
fn out_writes_the_full_report_to_a_file_and_prints_a_summary() {
    let path = std::env::temp_dir().join(format!("kehto-report-{}.xml", std::process::id()));
    let path = path.to_str().unwrap();
    let (code, stdout, stderr) = invoke(
        &["--profile", "minimal", "--out", path, "--reporter", "junit"],
        Runner {
            fail: true,
            harness_error: false,
        },
    );
    let content = fs::read_to_string(path).unwrap();
    fs::remove_file(path).unwrap();
    assert_eq!((code, stderr.len()), (1, 0));
    assert_eq!(content, include_str!("web/report.junit"));
    assert!(stdout.starts_with("NOT conformant:"));
    assert!(stdout.ends_with(&format!("Wrote junit report to {path}\n")));
}

#[test]
fn the_ui_reports_startup_failures_without_returning_a_dead_handle() {
    use std::{path::Path, process::Command};
    for (mode, reason) in [
        ("failed", "port in use"),
        ("closed", "exited during startup"),
        ("bad-encoding", "startup pipe failed"),
    ] {
        let mut command = Command::new("node");
        command.args([
            "--eval",
            r#"require('node:readline').createInterface({input:process.stdin}).once('line',()=>{
            if(process.argv[1]==='failed') process.stdout.write('port in use\n')
            if(process.argv[1]==='bad-encoding') process.stdout.write(Buffer.from([0xff,10]))
            process.stdin.destroy()
        })"#,
            mode,
        ]);
        let result = start_harness_server(
            &mut command,
            Path::new("kehto"),
            &ConformanceCliOptions::default(),
        )
        .unwrap_err();
        assert!(result.contains(reason), "{result}");
    }
}

#[test]
fn file_output_reports_a_failed_terminal_write_even_when_the_file_is_complete() {
    let path = std::env::temp_dir().join(format!("kehto-silent-{}.xml", std::process::id()));
    let mut errors = Vec::new();
    let mut io = ConformanceCliIo {
        stdout: &mut [].as_mut_slice(),
        stderr: &mut errors,
    };
    let status = run_conformance_cli(
        &["--reporter", "junit", "--out", path.to_str().unwrap()],
        &mut io,
        &mut Runner::default(),
    );
    let saved = fs::read_to_string(&path).unwrap();
    fs::remove_file(path).unwrap();
    assert_eq!(status, 2);
    assert!(saved.starts_with("<?xml"));
    assert!(
        String::from_utf8(errors)
            .unwrap()
            .contains("cannot write report")
    );
}
