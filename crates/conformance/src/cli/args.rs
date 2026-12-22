//! Parse arguments following `kehto conformance`.

use std::fmt;

use serde::Serialize;

use crate::{ConformanceProfile, REPORTERS, ReporterName, RunOptions};

/// Options shared by the standalone command and embedded runners.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConformanceCliOptions {
    /// Service set under test.
    pub profile: ConformanceProfile,
    /// Bare domain names. Empty selects every advertised domain.
    pub domains: Vec<String>,
    /// Output renderer.
    pub reporter: ReporterName,
    /// Optional file destination. The default destination is stdout.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub out: Option<String>,
    /// Override the default timeout per probe step.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ready_timeout_ms: Option<u64>,
    /// Override the default quiet window for negative checks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settle_ms: Option<u64>,
    /// Include Playwright probes of a real browser document.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub browser: bool,
    /// Serve the live report on loopback.
    pub ui: bool,
    /// Launch the default browser for the UI.
    pub open: bool,
    /// Trusted shell command that runs alongside the live UI.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exec: Option<String>,
    /// Port of the UI or browser harness. The OS assigns one by default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
}

impl Default for ConformanceCliOptions {
    fn default() -> Self {
        Self {
            profile: ConformanceProfile::Full,
            domains: Vec::new(),
            reporter: ReporterName::Pretty,
            out: None,
            ready_timeout_ms: None,
            settle_ms: None,
            browser: false,
            ui: false,
            open: true,
            exec: None,
            port: None,
        }
    }
}

impl ConformanceCliOptions {
    /// Apply engine defaults to any unspecified timings.
    pub fn run_options(&self) -> RunOptions {
        let defaults = RunOptions::default();
        RunOptions {
            profile: self.profile,
            domains: self.domains.clone(),
            ready_timeout_ms: self.ready_timeout_ms.unwrap_or(defaults.ready_timeout_ms),
            settle_ms: self.settle_ms.unwrap_or(defaults.settle_ms),
        }
    }
}

/// Invalid command-line usage. The standalone command returns status 2.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConformanceUsageError(pub String);

impl fmt::Display for ConformanceUsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConformanceUsageError {}

fn positive(flag: &str, value: &str) -> Result<u64, ConformanceUsageError> {
    let port = flag == "--port";
    let unit = if port {
        "a port number"
    } else {
        "milliseconds"
    };
    value
        .parse::<u64>()
        .ok()
        .filter(|&n| n > 0 && (!port || n <= u16::MAX as u64))
        .ok_or_else(|| ConformanceUsageError(format!("{flag} needs a positive integer ({unit})")))
}

/// Parse options following the `conformance` subcommand. `None` requests help.
///
/// ```
/// use kehto_conformance::cli::parse_conformance_args;
/// let options = parse_conformance_args(&["--domain", "storage", "--reporter", "json"])?
///     .expect("an invocation without --help");
/// assert_eq!(options.domains, ["storage"]);
/// # Ok::<(), kehto_conformance::cli::ConformanceUsageError>(())
/// ```
pub fn parse_conformance_args(
    args: &[&str],
) -> Result<Option<ConformanceCliOptions>, ConformanceUsageError> {
    let mut options = ConformanceCliOptions::default();
    let mut args = args.iter().copied();
    while let Some(flag) = args.next() {
        let mut value = || {
            args.next()
                .filter(|s| !s.starts_with("--"))
                .ok_or_else(|| ConformanceUsageError(format!("{flag} needs a value")))
        };
        match flag {
            "-h" | "--help" => return Ok(None),
            "--ui" => options.ui = true,
            "--no-open" => options.open = false,
            "--browser" => options.browser = true,
            "--profile" => {
                options.profile = match value()? {
                    "minimal" => ConformanceProfile::Minimal,
                    "full" => ConformanceProfile::Full,
                    _ => {
                        return Err(ConformanceUsageError(
                            "--profile must be one of minimal, full".into(),
                        ));
                    }
                }
            }
            "--reporter" => {
                let name = value()?;
                options.reporter = REPORTERS
                    .into_iter()
                    .find(|r| r.as_str() == name)
                    .ok_or_else(|| {
                        ConformanceUsageError(
                            "--reporter must be one of pretty, json, junit".into(),
                        )
                    })?;
            }
            "--domain" => options.domains.push(value()?.into()),
            "--out" => options.out = Some(value()?.into()).filter(|s: &String| !s.is_empty()),
            "--ready-timeout" => options.ready_timeout_ms = Some(positive(flag, value()?)?),
            "--settle" => options.settle_ms = Some(positive(flag, value()?)?),
            "--exec" => options.exec = Some(value()?.into()),
            "--port" => options.port = Some(positive(flag, value()?)? as u16),
            _ => {
                return Err(ConformanceUsageError(format!(
                    "Unknown option \"{flag}\". Run kehto conformance --help for usage."
                )));
            }
        }
    }
    if !options.ui && (options.exec.is_some() || !options.open) {
        return Err(ConformanceUsageError(
            "--exec and --no-open need --ui".into(),
        ));
    }
    if options.ui && options.out.is_some() {
        return Err(ConformanceUsageError(
            "--out writes a headless report; it cannot be combined with --ui".into(),
        ));
    }
    options.exec = options.exec.filter(|s| !s.is_empty());
    Ok(Some(options))
}

/// Help shown by `kehto conformance --help`.
pub const CONFORMANCE_HELP: &str = "\
Usage
  kehto conformance [options]

Exercise the Rust runtime and shell with signed probes.
Add --browser to include iframe checks in Chromium.

Options
  --profile <minimal|full>       Choose the service set. Defaults to full.
  --domain <name>                Select a domain. Repeat to combine domains.
                                 Core and shell checks always run.
  --reporter <pretty|json|junit> Choose a report format. Defaults to pretty.
  --out <file>                   Write the report to a file.
  --ready-timeout <ms>           Wait for a probe response. Defaults to 2000.
  --settle <ms>                  Observe a quiet window. Defaults to 120.
  --browser                      Run DOM probes with Node and Playwright.
  --ui                           Serve the live report on loopback with Node.
  --exec <command>               Run a trusted command alongside the UI.
  --port <number>                Choose the UI or browser harness port.
  --no-open                      Print the UI URL without opening a browser.
  --help, -h                     Show this help.

Exit codes
  0  No error-severity failures, or UI closed
  1  One or more error-severity checks failed
  2  Usage or harness error";
