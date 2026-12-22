//! Optional live projection. The trusted parent drives the same Rust bridge
//! as native probes. The child never sees a Rust handle or process stream.

use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    time::Instant,
};

use kehto_shell::{FrameId, NappletRevocationReason, PreparedNapplet, WEB_PROJECTION_JS};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    ProbeManifest, RunOptions, ShellMode, Tap, TargetSession, TranscriptEntry, WireDirection,
};

use super::{KehtoSession, verified_probe};

/// HTML for the deterministic signed probe, before trusted host injection.
///
/// Use [`verified_probe`] to get the corresponding manifest and exact bytes.
pub fn render_probe_artifact() -> &'static str {
    super::PROBE_HTML
}

/// Early Playwright observation script. Only counts receivers and records
/// outbound request types. No port or browser event escapes its closure.
pub fn render_wire_tap() -> &'static str {
    include_str!("tap.js")
}

/// The trusted Node module bundled with the executable for `--browser`.
/// The consuming project supplies Playwright and its Chromium installation.
pub const BROWSER_HARNESS: &str = include_str!("browser.mjs");

/// Timing, server port and process factory for a live browser probe.
#[derive(Clone, Debug)]
pub struct BrowserOptions {
    /// Maximum wait for a ready signal or response.
    pub ready_timeout_ms: u64,
    /// Quiet window for negative checks.
    pub settle_ms: u64,
    /// Loopback harness port. `None` uses an OS-assigned port.
    pub port: Option<u16>,
    /// Trusted executable that exchanges newline-separated JSON records with Rust.
    pub driver: fn() -> Command,
}

impl From<&RunOptions> for BrowserOptions {
    fn from(options: &RunOptions) -> Self {
        Self {
            ready_timeout_ms: options.ready_timeout_ms,
            settle_ms: options.settle_ms,
            port: None,
            driver: node_driver,
        }
    }
}

fn node_driver() -> Command {
    let mut command = Command::new("node");
    command.args(["--input-type=module", "--eval", BROWSER_HARNESS]);
    command
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
enum Request {
    Hello,
    Prepare {
        trial: String,
    },
    Retire {
        reason: NappletRevocationReason,
        #[serde(rename = "frameRemoved")]
        frame_removed: bool,
    },
    Send {
        message: Value,
        receivers: Option<usize>,
    },
    Complete {
        evidence: Value,
    },
    Error {
        message: String,
    },
}

fn driver_error(error: std::io::Error) -> String {
    error.to_string()
}

fn transmit(stream: &mut dyn Write, value: &Value) -> Result<(), String> {
    writeln!(stream, "{value}").map_err(driver_error)
}

impl KehtoSession {
    pub(super) fn observe_browser(
        &mut self,
        shell: ShellMode,
        options: &BrowserOptions,
    ) -> Result<(), String> {
        let grants = if shell == ShellMode::ShellPresent {
            vec!["shell", "storage", "theme"]
        } else {
            vec!["storage", "theme"]
        };
        let document = self
            .bridge
            .prepare_napplet("browser", &verified_probe(ProbeManifest::Named), grants)
            .map_err(|error| error.to_string())?;
        let mut child = (options.driver)()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|error| {
                format!("Cannot launch the browser harness. Install Node and Playwright. {error}")
            })?;
        let output = child.stdout.take().expect("piped driver output");
        let input = child.stdin.take().expect("piped driver input");
        let result = self.exchange(document, options, &mut BufReader::new(output), input);
        self.destroy_endpoint("browser");
        if result.is_err() {
            let _ = child.kill();
        }
        let status = child.wait().map_err(driver_error)?;
        let evidence = result?;
        if !status.success() {
            return Err(format!("Browser harness exited with {status}"));
        }
        self.browser = Some(evidence);
        Ok(())
    }

    fn record_browser_traffic(
        &mut self,
        endpoint: &str,
        start: Instant,
        direction: WireDirection,
        envelope: &Value,
        receivers: Option<usize>,
    ) {
        let outbound = direction == WireDirection::ToRuntime;
        self.boot_transcript.push(TranscriptEntry {
            seq: self.boot_transcript.len() + 1,
            at: start.elapsed().as_secs_f64() * 1000.0,
            variant: String::new(),
            endpoint: endpoint.into(),
            direction,
            tap: if outbound { Tap::Frame } else { Tap::Host },
            envelope: envelope.clone(),
            withheld: (!outbound && envelope["type"] == "shell.init").then_some(true),
            receivers,
        });
    }

    fn prepare_trial(&mut self, trial: &str) -> Result<PreparedNapplet, String> {
        if !matches!(
            trial,
            "hello-without-port"
                | "hello-with-two-ports"
                | "window-message"
                | "second-hello"
                | "after-window-message"
                | "navigation"
        ) {
            return Err(format!("Unknown browser trial: {trial}"));
        }
        let label = format!("browser-{trial}");
        let mut document = self
            .bridge
            .prepare_napplet(&label, &verified_probe(ProbeManifest::Named), ["theme"])
            .map_err(|error| error.to_string())?;
        self.tamper.srcdoc(
            &mut document.srcdoc,
            &crate::ProbeSpec::new(label, ["theme"]),
        );
        Ok(document)
    }

    pub(super) fn retire_trial(
        &mut self,
        frame: FrameId,
        endpoint: &str,
        reason: NappletRevocationReason,
        removed: bool,
    ) -> Value {
        let was_bound = self.bridge.is_bound(frame);
        self.bridge.revoke_napplet(frame, reason);
        let revocation = self.revocations.record_removal(endpoint, removed);
        let still_bound = self
            .bridge
            .origin_registry()
            .get_frame_id(endpoint)
            .is_some()
            || self
                .bridge
                .runtime()
                .session_registry()
                .get_entry_by_window_id(endpoint)
                .is_some();
        json!({"wasBound":was_bound, "stillBound":still_bound, "revocation":revocation})
    }

    pub(super) fn exchange(
        &mut self,
        mut document: PreparedNapplet,
        options: &BrowserOptions,
        output: &mut dyn BufRead,
        mut input: impl Write,
    ) -> Result<Value, String> {
        let start = Instant::now();
        let projection = self.tamper.project(&mut document.srcdoc, WEB_PROJECTION_JS);
        self.tamper.srcdoc(
            &mut document.srcdoc,
            &crate::ProbeSpec::new("browser", &document.environment.capabilities.domains),
        );
        let hello = json!({
            "srcdoc": document.srcdoc,
            "domains": document.environment.capabilities.domains,
            "projection": projection, "tap": render_wire_tap(),
            "timeout":options.ready_timeout_ms, "settle":options.settle_ms, "port":options.port
        });
        transmit(&mut input, &hello)?;
        let mut active: Option<(FrameId, String)> = None;
        for line in output.lines() {
            let line = line.map_err(driver_error)?;
            let request = serde_json::from_str(&line)
                .map_err(|error| format!("Invalid browser response: {error}"))?;
            let (frame, endpoint) = active
                .as_ref()
                .map_or((document.frame_id, "browser"), |(id, label)| {
                    (*id, label.as_str())
                });
            match request {
                Request::Prepare { trial } => {
                    if active.is_some() || !self.bridge.is_bound(document.frame_id) {
                        return Err("Browser trial requested out of order".into());
                    }
                    let next = self.prepare_trial(&trial)?;
                    active = Some((next.frame_id, format!("browser-{trial}")));
                    transmit(&mut input, &json!({"srcdoc":next.srcdoc}))?;
                }
                Request::Retire {
                    reason,
                    frame_removed,
                } => {
                    let (frame, label) = active.take().ok_or("No active browser trial")?;
                    let event = self.retire_trial(frame, &label, reason, frame_removed);
                    transmit(&mut input, &event)?;
                }
                Request::Hello => {
                    let accepted = self.bridge.accept_hello(frame);
                    transmit(&mut input, &json!(accepted))
                        .map_err(|error| format!("Cannot acknowledge browser hello: {error}"))?;
                }
                Request::Send { message, receivers } => {
                    self.record_browser_traffic(
                        endpoint,
                        start,
                        WireDirection::ToRuntime,
                        &message,
                        receivers,
                    );
                    let delivered = self.bridge.handle_message(frame, &message);
                    let replies: Vec<_> = self
                        .messages(delivered)
                        .into_iter()
                        .filter(|reply| reply.endpoint == endpoint)
                        .map(|reply| reply.envelope)
                        .collect();
                    for message in &replies {
                        self.record_browser_traffic(
                            endpoint,
                            start,
                            WireDirection::ToNapplet,
                            message,
                            None,
                        );
                    }
                    transmit(&mut input, &json!(replies))?;
                }
                Request::Complete { evidence }
                    if active.is_none() && self.bridge.is_bound(document.frame_id) =>
                {
                    return Ok(evidence);
                }
                Request::Complete { .. } => {
                    return Err("Browser completed without a bound document".into());
                }
                Request::Error { message } => return Err(message),
            }
        }
        Err("Browser exited without returning observations".into())
    }
}
