//! Top-level command routing for Kehto. The conformance crate owns probe
//! execution, report rendering, the browser harness and the optional live UI.

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

pub use kehto_conformance::cli::{ConformanceCliIo, ConformanceRunner};
use kehto_conformance::{
    BrowserOptions, ConformanceRun,
    cli::{ConformanceCliOptions, LiveUi, run_conformance_cli, start_live_ui},
    create_kehto_target, run_conformance,
};

/// Usage printed for an empty argument vector, `-h` or `--help`.
pub const HELP_TEXT: &str = "\
Usage
  kehto <command> [options]

Commands
  conformance   Run NIP-5D and NAP checks against the Rust target.

Examples
  kehto conformance --profile minimal
  kehto conformance --browser --reporter junit --out conformance.xml
  kehto conformance --ui

Options
  --help, -h    Show this help.";

/// Local runner for the installed binary. The UI reruns the same executable.
pub struct KehtoRunner {
    executable: PathBuf,
    stopped: Arc<AtomicBool>,
}

impl KehtoRunner {
    /// Select the executable the optional UI should rerun.
    pub fn new(executable: impl Into<PathBuf>) -> Self {
        Self {
            executable: executable.into(),
            stopped: Arc::default(),
        }
    }

    /// Shutdown flag for an embedding host or signal handler.
    pub fn shutdown_flag(&self) -> Arc<AtomicBool> {
        self.stopped.clone()
    }
}

impl ConformanceRunner for KehtoRunner {
    fn execute(&mut self, options: &ConformanceCliOptions) -> Result<ConformanceRun, String> {
        let run = options.run_options();
        let mut target = create_kehto_target();
        if options.browser {
            let mut browser = BrowserOptions::from(&run);
            browser.port = options.port;
            target = target.with_browser(browser);
        }
        run_conformance(&mut target, run).map_err(|error| error.to_string())
    }

    fn serve_ui(
        &mut self,
        options: &ConformanceCliOptions,
        io: &mut ConformanceCliIo<'_>,
    ) -> Result<(), String> {
        let ui = start_live_ui(&self.executable, options)?;
        self.wait_for_ui(ui, io).map_err(|error| error.to_string())
    }
}

impl KehtoRunner {
    fn wait_for_ui(&self, mut ui: LiveUi, io: &mut ConformanceCliIo<'_>) -> std::io::Result<()> {
        writeln!(io.stdout, "Kehto conformance UI: {}", ui.url)?;
        io.stdout.flush()?;
        while !self.stopped.load(Ordering::Acquire) && ui.try_wait()?.is_none() {
            thread::sleep(Duration::from_millis(100));
        }
        let status = ui.close()?;
        if status.success() {
            Ok(())
        } else {
            Err(std::io::Error::other(format!("UI exited with {status}")))
        }
    }
}

/// Run a Kehto command without exiting the host process.
///
/// Pass arguments after the program name. The binary uses [`KehtoRunner`].
/// Embedders can substitute their own [`ConformanceRunner`] and streams.
///
/// ```
/// use kehto_cli::{ConformanceCliIo, KehtoRunner, run_kehto_cli};
/// let (mut output, mut errors) = (Vec::new(), Vec::new());
/// let mut io = ConformanceCliIo { stdout: &mut output, stderr: &mut errors };
/// let mut runner = KehtoRunner::new("kehto");
/// assert_eq!(run_kehto_cli(&["conformance", "--help"], &mut io, &mut runner), 0);
/// assert!(errors.is_empty());
/// ```
pub fn run_kehto_cli(
    args: &[&str],
    io: &mut ConformanceCliIo<'_>,
    runner: &mut dyn ConformanceRunner,
) -> u8 {
    match args {
        [] | ["" | "--help" | "-h", ..] => {
            if writeln!(io.stdout, "{HELP_TEXT}").is_ok() {
                0
            } else {
                2
            }
        }
        ["conformance", rest @ ..] => run_conformance_cli(rest, io, runner),
        [unknown, ..] => {
            let _ = writeln!(
                io.stderr,
                "kehto: unknown command \"{unknown}\". Run kehto --help for usage."
            );
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kehto_conformance::cli::start_harness_server;
    use std::{path::Path, process::Command};

    #[test]
    fn child_failure_after_startup_is_a_harness_error() {
        let options = ConformanceCliOptions::default();
        let mut command = Command::new("node");
        command.args([
            "--eval",
            r#"require('node:readline').createInterface({input:process.stdin}).once('line',()=>{
            process.stdout.write('ready local-test\n')
            process.exitCode = 3
            process.stdin.destroy()
        })"#,
        ]);
        let ui = start_harness_server(&mut command, Path::new("kehto"), &options).unwrap();
        let runner = KehtoRunner::new("kehto");
        let mut io = ConformanceCliIo {
            stdout: &mut Vec::new(),
            stderr: &mut Vec::new(),
        };
        let error = runner.wait_for_ui(ui, &mut io).unwrap_err();
        assert!(error.to_string().contains("UI exited with"));
        let mut healthy = Command::new("node");
        healthy.args([
            "--eval",
            r#"require('node:readline').createInterface({input:process.stdin}).once('line',()=>{
            process.stdout.write('ready local-test\n')
            process.stdin.destroy()
        })"#,
        ]);
        let ui = start_harness_server(&mut healthy, Path::new("kehto"), &options).unwrap();
        runner.wait_for_ui(ui, &mut io).unwrap();
    }
}
