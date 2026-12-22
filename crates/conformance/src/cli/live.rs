//! Manage the loopback report UI and any trusted companion command.

use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{self, BufRead, BufReader, Write},
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
};

use super::ConformanceCliOptions;

/// Static, self-contained page for the conformance UI. Report strings are
/// rendered with text nodes and the server supplies a fresh request token.
pub fn render_ui_page() -> &'static str {
    include_str!("ui.html")
}

type Input = Arc<Mutex<Option<ChildStdin>>>;

fn send(input: &Input, value: &Value) -> io::Result<()> {
    let mut pipe = input.lock().expect("private UI input");
    let writer = pipe.as_mut().ok_or(io::ErrorKind::BrokenPipe)?;
    writeln!(writer, "{value}")
}

/// One connected server-sent events client. Clones address only this client.
#[derive(Clone, Debug)]
pub struct EventClient {
    id: u64,
    input: Input,
}

impl EventClient {
    /// Write an SSE chunk, including its line terminators, to this client.
    pub fn write(&self, chunk: &str) -> io::Result<()> {
        send(&self.input, &json!({"client":self.id,"chunk":chunk}))
    }

    /// Ask the server to end this client's stream. Other clients stay open.
    pub fn end(&self) -> io::Result<()> {
        send(&self.input, &json!({"client":self.id,"end":true}))
    }
}

/// Called once when an event stream closes or the UI stops.
pub type EventCleanup = Box<dyn FnOnce() + Send>;
/// Connect a new stream, optionally returning per-client cleanup.
pub type EventHandler = Box<dyn FnMut(EventClient) -> Option<EventCleanup> + Send>;
/// Receive server lifecycle and rerun notices, never the applet payload.
pub type UiLog = Box<dyn FnMut(&str) + Send>;

/// Optional controls for the live report. Callbacks run on the event reader
/// thread and should return promptly. Long-running work belongs on a host queue.
#[derive(Default)]
pub struct LiveUiOptions {
    /// Wait this long after the last rebuild before sending one rerun event.
    /// Defaults to 300 milliseconds.
    pub debounce_ms: Option<u32>,
    /// Receive the start, companion, rerun and error notices.
    pub log: Option<UiLog>,
    /// Observe each new SSE client and optionally supply cleanup.
    pub events: Option<EventHandler>,
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "camelCase")]
enum Notice {
    Log { line: String },
    Rerun,
    Connected { client: u64 },
    Closed { client: u64 },
}

fn observe(
    lines: impl Iterator<Item = io::Result<String>>,
    input: Input,
    reruns: Arc<AtomicUsize>,
    mut options: LiveUiOptions,
) -> bool {
    let mut healthy = true;
    let mut cleanups = BTreeMap::new();
    for line in lines.map_while(Result::ok) {
        let Ok(notice) = serde_json::from_str(&line) else {
            continue;
        };
        // A failing host callback must not orphan another client's cleanup
        // or break the server's event pipe while it is still running.
        healthy &= catch_unwind(AssertUnwindSafe(|| match notice {
            Notice::Log { line } => {
                if let Some(log) = &mut options.log {
                    log(&line);
                }
            }
            Notice::Rerun => {
                let count = reruns.fetch_add(1, Ordering::Relaxed) + 1;
                if let Some(log) = &mut options.log {
                    log(&format!("Executable changed. Rerun {count}"));
                }
            }
            Notice::Connected { client } => {
                if let Some(events) = &mut options.events
                    && let Some(disconnect) = events(EventClient {
                        id: client,
                        input: input.clone(),
                    })
                {
                    cleanups.insert(client, disconnect);
                }
            }
            Notice::Closed { client } => {
                if let Some(callback) = cleanups.remove(&client) {
                    callback();
                }
            }
        }))
        .is_ok();
    }
    for callback in cleanups.into_values() {
        healthy &= catch_unwind(AssertUnwindSafe(callback)).is_ok();
    }
    healthy
}

/// A live loopback server. Closing the handle also stops its companion command.
#[derive(Debug)]
pub struct LiveUi {
    /// Local page URL, including the selected profile and domain filter.
    pub url: String,
    process: Child,
    input: Input,
    reruns: Arc<AtomicUsize>,
    reader: Option<JoinHandle<bool>>,
}

impl LiveUi {
    /// Number of debounced rebuild notifications, independent of client count.
    pub fn reruns(&self) -> usize {
        self.reruns.load(Ordering::Relaxed)
    }

    /// Nonblocking shutdown check for hosts with their own event loop.
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.process.try_wait()
    }

    /// Stop the UI and wait for resource cleanup. Safe to call more than once.
    pub fn close(&mut self) -> io::Result<ExitStatus> {
        self.input.lock().expect("private UI input").take();
        let status = self.process.wait()?;
        if let Some(reader) = self.reader.take()
            && !reader.join().unwrap_or(false)
        {
            return Err(io::Error::other("UI observer panicked"));
        }
        Ok(status)
    }
}

impl Drop for LiveUi {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

fn startup_error(error: io::Error) -> String {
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
    start_harness_server_with(command, executable, options, LiveUiOptions::default())
}

/// As [`start_harness_server`], with host callbacks and rebuild timing.
pub fn start_harness_server_with(
    command: &mut Command,
    executable: &Path,
    options: &ConformanceCliOptions,
    live: LiveUiOptions,
) -> Result<LiveUi, String> {
    let mut process = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|error| format!("Cannot start the UI server. Install Node. {error}"))?;
    let mut server = LiveUi {
        url: String::new(),
        input: Arc::new(Mutex::new(process.stdin.take())),
        process,
        reruns: Arc::default(),
        reader: None,
    };
    let config = json!({"executable":executable.to_string_lossy(),"options":options,"html":render_ui_page(),"debounceMs":live.debounce_ms});
    send(&server.input, &config).map_err(startup_error)?;
    let stream = server.process.stdout.take().expect("piped server status");
    let mut lines = BufReader::new(stream).lines();
    let status = lines
        .next()
        .transpose()
        .map_err(startup_error)?
        .ok_or("UI server exited during startup")?;
    let Some(url) = status.strip_prefix("ready ") else {
        return Err(status);
    };
    server.url = url.into();
    let input = server.input.clone();
    let reruns = server.reruns.clone();
    server.reader = Some(thread::spawn(move || observe(lines, input, reruns, live)));
    Ok(server)
}

/// Launch the bundled Node UI using a specific installed `kehto` executable.
pub fn start_live_ui(executable: &Path, options: &ConformanceCliOptions) -> Result<LiveUi, String> {
    start_live_ui_with(executable, options, LiveUiOptions::default())
}

/// Launch the bundled UI with logging and optional custom SSE messages.
pub fn start_live_ui_with(
    executable: &Path,
    options: &ConformanceCliOptions,
    live: LiveUiOptions,
) -> Result<LiveUi, String> {
    start_harness_server_with(
        Command::new("node").args(["--input-type=module", "--eval", include_str!("ui.mjs")]),
        executable,
        options,
        live,
    )
}
