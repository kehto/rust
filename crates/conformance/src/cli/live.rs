//! Manage the loopback report UI and any trusted companion command.

use serde_json::json;
use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
};

use super::ConformanceCliOptions;

/// Static, self-contained page for the conformance UI. Report strings are
/// rendered with text nodes and the server supplies a fresh request token.
pub fn render_ui_page() -> &'static str {
    include_str!("ui.html")
}

/// A live loopback server. Closing the handle also stops its companion command.
#[derive(Debug)]
pub struct LiveUi {
    /// Local page URL, including the selected profile and domain filter.
    pub url: String,
    process: Child,
}

impl LiveUi {
    /// Nonblocking shutdown check for hosts with their own event loop.
    pub fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        self.process.try_wait()
    }

    /// Stop the UI and wait for resource cleanup. Safe to call more than once.
    pub fn close(&mut self) -> std::io::Result<ExitStatus> {
        self.process.stdin.take();
        self.process.wait()
    }
}

impl Drop for LiveUi {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

fn startup_error(error: std::io::Error) -> String {
    format!("UI startup pipe failed: {error}")
}

/// Start the trusted loopback service with a host-supplied Node command.
/// The command receives startup configuration over a private pipe, including
/// the path of the executable to rerun when the user requests fresh results.
///
/// The server binds to loopback only. A nonempty `options.exec` is a trusted
/// local shell command and is never read from HTTP parameters.
pub fn start_harness_server(
    command: &mut Command,
    executable: &Path,
    options: &ConformanceCliOptions,
) -> Result<LiveUi, String> {
    let process = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|error| format!("Cannot start the UI server. Install Node. {error}"))?;
    let mut server = LiveUi {
        url: String::new(),
        process,
    };
    let config = json!({"executable":executable.to_string_lossy(),"options":options,"html":render_ui_page()});
    writeln!(
        server
            .process
            .stdin
            .as_mut()
            .expect("piped startup configuration"),
        "{config}"
    )
    .map_err(startup_error)?;
    let stream = server.process.stdout.take().expect("piped server status");
    let status = BufReader::new(stream)
        .lines()
        .next()
        .transpose()
        .map_err(startup_error)?
        .ok_or("UI server exited during startup")?;
    let Some(url) = status.strip_prefix("ready ") else {
        return Err(status);
    };
    server.url = url.into();
    Ok(server)
}

/// Launch the bundled Node UI using a specific installed `kehto` executable.
pub fn start_live_ui(executable: &Path, options: &ConformanceCliOptions) -> Result<LiveUi, String> {
    start_harness_server(
        Command::new("node").args(["--input-type=module", "--eval", include_str!("ui.mjs")]),
        executable,
        options,
    )
}
