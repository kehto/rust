//! An ordered, bounded mailbox shared by the runtime and service workers.

use super::{NamedMediaPort, RuntimeWorkerPolicy, WorkerError, media::MediaSender};
use serde::Serialize;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::time::{Duration, Instant};

// Independent of the request-route budget. An execution can be live long
// after its input left this queue.
pub(super) const LINK_CAPACITY: usize = 4096;

pub(super) fn milliseconds(ms: f64) -> Duration {
    Duration::from_secs_f64(ms / 1_000.0)
}

pub(super) fn deadline(ms: f64) -> Option<Duration> {
    (ms > 0.0).then(|| milliseconds(ms))
}

/// Resources handed to a trusted native worker factory.
pub struct WorkerSetupContext {
    /// Registered service name, or `runtime` for the kernel.
    pub name: String,
    /// Resolved worker policy.
    pub policy: RuntimeWorkerPolicy,
    /// Named media channels. Ports sent before the first read stay queued.
    pub media_ports: Receiver<NamedMediaPort>,
}

impl WorkerSetupContext {
    pub(super) fn channel(name: &str, policy: RuntimeWorkerPolicy) -> (Self, MediaSender) {
        let (sender, media_ports) = mpsc::sync_channel(32);
        (
            Self {
                name: name.into(),
                policy,
                media_ports,
            },
            sender,
        )
    }
}

/// Time spent processing a worker's ordered link.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerStats {
    /// Time spent handling commands, in milliseconds.
    pub busy_ms: f64,
    /// Number of completed commands.
    pub messages: u64,
    /// Elapsed time since worker startup, in milliseconds.
    pub uptime_ms: f64,
}

/// Timing snapshot for the thread hosting the runtime.
pub type RuntimeWorkerStats = WorkerStats;
/// Timing snapshot for a dedicated service thread.
pub type ServiceWorkerStats = WorkerStats;

struct Counters {
    live: AtomicBool,
    busy_micros: AtomicU64,
    messages: AtomicU64,
    started: Instant,
}

#[derive(Clone)]
pub(super) struct Monitor(Arc<Counters>);

impl Monitor {
    pub(super) fn available(&self) -> bool {
        self.0.live.load(Ordering::Acquire)
    }

    pub(super) fn stats(&self) -> WorkerStats {
        WorkerStats {
            busy_ms: self.0.busy_micros.load(Ordering::Relaxed) as f64 / 1000.0,
            messages: self.0.messages.load(Ordering::Relaxed),
            uptime_ms: self.0.started.elapsed().as_secs_f64() * 1000.0,
        }
    }

    pub(super) fn stop(&self) {
        self.0.live.store(false, Ordering::Release);
    }
}

// Mark the link dead even if a host callback unwinds on the worker thread.
struct Running {
    monitor: Monitor,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.monitor.stop();
    }
}

type Job<T> = Box<dyn FnOnce(&mut T) + Send>;

pub(super) struct Worker<T> {
    tx: SyncSender<Option<Job<T>>>,
    pub(super) monitor: Monitor,
}

impl<T> From<TrySendError<T>> for WorkerError {
    fn from(error: TrySendError<T>) -> Self {
        match error {
            TrySendError::Full(_) => Self::QueueFull,
            TrySendError::Disconnected(_) => Self::Unavailable,
        }
    }
}

impl From<std::io::Error> for WorkerError {
    fn from(error: std::io::Error) -> Self {
        Self::SetupFailed(error.to_string())
    }
}

fn receive<T>(rx: Receiver<T>, timeout: Option<Duration>) -> Result<T, WorkerError> {
    let Some(limit) = timeout else {
        return rx.recv().map_err(|_| WorkerError::Unavailable);
    };
    rx.recv_timeout(limit).map_err(|error| match error {
        RecvTimeoutError::Disconnected => WorkerError::Unavailable,
        RecvTimeoutError::Timeout => WorkerError::Timeout(limit.as_millis() as u64),
    })
}

fn spawn(
    name: &str,
    run: impl FnOnce() + Send + 'static,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    // Builder rejects interior NULs by panicking. Treat invalid configuration
    // the same as other thread creation failures.
    if name.contains('\0') {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid worker name",
        ));
    }
    std::thread::Builder::new().name(name.to_owned()).spawn(run)
}

impl<T: Send + 'static> Worker<T> {
    /// Initialize on the worker thread, transferring only metadata back.
    pub(super) fn start<M: Send + 'static>(
        name: &str,
        timeout: Option<Duration>,
        setup: impl FnOnce() -> Result<(T, M), WorkerError> + Send + 'static,
    ) -> Result<(Self, M), WorkerError> {
        let monitor = Monitor(Arc::new(Counters {
            live: AtomicBool::new(true),
            busy_micros: AtomicU64::default(),
            messages: AtomicU64::default(),
            started: Instant::now(),
        }));
        let running = Running {
            monitor: monitor.clone(),
        };
        let (tx, rx) = mpsc::sync_channel::<Option<Job<T>>>(LINK_CAPACITY);
        let (ready, result) = mpsc::sync_channel(1);
        spawn(name, move || {
            let (mut state, metadata) = match setup() {
                Ok(pair) => pair,
                Err(error) => {
                    let _ = ready.send(Err(error));
                    return;
                }
            };
            // A timed-out startup never runs a queued command.
            if ready.send(Ok(metadata)).is_err() {
                return;
            }
            while let Ok(Some(job)) = rx.recv()
                && running.monitor.available()
            {
                let start = Instant::now();
                job(&mut state);
                let counters = &running.monitor.0;
                counters
                    .busy_micros
                    .fetch_add(start.elapsed().as_micros() as u64, Ordering::Relaxed);
                counters.messages.fetch_add(1, Ordering::Relaxed);
                if !running.monitor.available() {
                    break;
                }
            }
        })?;
        let metadata = receive(result, timeout)??;
        Ok((Self { tx, monitor }, metadata))
    }

    pub(super) fn post(
        &self,
        job: impl FnOnce(&mut T) + Send + 'static,
    ) -> Result<(), WorkerError> {
        if !self.monitor.available() {
            return Err(WorkerError::Unavailable);
        }
        self.tx
            .try_send(Some(Box::new(job)))
            .map_err(WorkerError::from)
    }

    pub(super) fn call<R: Send + 'static>(
        &self,
        timeout: Option<Duration>,
        job: impl FnOnce(&mut T) -> R + Send + 'static,
    ) -> Result<R, WorkerError> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.post(move |state| {
            let _ = tx.send(job(state));
        })?;
        receive(rx, timeout)
    }

    /// Reject new commands, skip queued work and wake an idle receiver.
    /// A callback already executing must observe cancellation cooperatively.
    pub(super) fn terminate(&self) {
        self.monitor.stop();
        let _ = self.tx.try_send(None);
    }
}
