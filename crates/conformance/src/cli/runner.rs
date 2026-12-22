//! Connect parsed options to an engine, live UI and report destination.

use std::{
    fs,
    io::{self, Write},
};

use super::{CONFORMANCE_HELP, ConformanceCliOptions, parse_conformance_args};
use crate::{ConformanceRun, format_report};

/// Output destinations supplied by an embedding command.
pub struct ConformanceCliIo<'a> {
    /// Reports and help.
    pub stdout: &'a mut dyn Write,
    /// Usage and harness diagnostics.
    pub stderr: &'a mut dyn Write,
}

/// Host-specific command execution. Runners may use an in-process target or
/// a live browser without changing how the CLI renders reports or exits.
pub trait ConformanceRunner {
    /// Boot both variants and return their combined report.
    fn execute(&mut self, options: &ConformanceCliOptions) -> Result<ConformanceRun, String>;

    /// Run the UI until the host requests shutdown, printing its URL to stdout.
    fn serve_ui(
        &mut self,
        options: &ConformanceCliOptions,
        io: &mut ConformanceCliIo<'_>,
    ) -> Result<(), String>;
}

fn render(
    options: &ConformanceCliOptions,
    run: &ConformanceRun,
    stdout: &mut dyn Write,
) -> io::Result<u8> {
    let report = format_report(run, options.reporter);
    if let Some(path) = &options.out {
        fs::write(path, report)?;
        writeln!(
            stdout,
            "{}\nWrote {} report to {path}",
            run.statement,
            options.reporter.as_str()
        )?;
    } else {
        stdout.write_all(report.as_bytes())?;
    }
    Ok(u8::from(!run.ok))
}

fn dispatch(
    args: &[&str],
    io: &mut ConformanceCliIo<'_>,
    runner: &mut dyn ConformanceRunner,
) -> Result<u8, String> {
    let Some(options) = parse_conformance_args(args).map_err(|error| error.to_string())? else {
        writeln!(io.stdout, "{CONFORMANCE_HELP}").map_err(|error| error.to_string())?;
        return Ok(0);
    };
    if options.ui {
        runner.serve_ui(&options, io).map_err(harness_error)?;
        return Ok(0);
    }
    let run = runner.execute(&options).map_err(harness_error)?;
    render(&options, &run, io.stdout).map_err(|error| format!("cannot write report: {error}"))
}

fn harness_error(error: String) -> String {
    format!("harness error: {error}")
}

/// Execute `kehto conformance` with an injected runner.
///
/// Returns 0 on success, 1 for an error-severity failure and 2 for usage,
/// harness or report-writing errors. No process-wide exit or logging occurs.
pub fn run_conformance_cli(
    args: &[&str],
    io: &mut ConformanceCliIo<'_>,
    runner: &mut dyn ConformanceRunner,
) -> u8 {
    match dispatch(args, io, runner) {
        Ok(exit) => exit,
        Err(message) => {
            let _ = writeln!(io.stderr, "kehto conformance: {message}");
            2
        }
    }
}
