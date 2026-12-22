//! Poll a worker-owned relay planner without blocking the runtime thread.

use super::channel::{Worker, deadline};
use super::routes::UNAVAILABLE;
use kehto_runtime::{RelayOperationPlan, RelayPlanPoller, ServiceHandler};
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

type Plan = Result<RelayOperationPlan, String>;

struct PendingPlan {
    cancelled: Arc<AtomicBool>,
    result: Receiver<Plan>,
    started: Instant,
    timeout: Option<Duration>,
}

impl PendingPlan {
    fn poll(&self) -> Option<Plan> {
        match self.result.try_recv() {
            Ok(plan) => Some(plan),
            Err(TryRecvError::Empty) if !expired(self.started, self.timeout) => None,
            _ => Some(Err(UNAVAILABLE.into())),
        }
    }
}

impl Drop for PendingPlan {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

fn expired(start: Instant, timeout: Option<Duration>) -> bool {
    timeout.is_some_and(|limit| start.elapsed() >= limit)
}

// Ask the worker's actual handler every time. A planner can stop being
// available between setup, plan selection and execution.
pub(super) fn plan(handler: &mut dyn ServiceHandler, window: &str, message: &Value) -> Plan {
    let Some(planner) = handler.relay_planner() else {
        return Err(UNAVAILABLE.into());
    };
    let plan = planner.plan_relay_operation(window, message)?;
    if handler.relay_planner().is_none() {
        return Err(UNAVAILABLE.into());
    }
    Ok(plan)
}

pub(super) fn plan_async<T: Send + 'static>(
    worker: &Worker<T>,
    handler: fn(&mut T) -> &mut dyn ServiceHandler,
    window: String,
    message: Value,
    timeout_ms: f64,
) -> RelayPlanPoller {
    let (reply, result) = mpsc::sync_channel(1);
    let started = Instant::now();
    let timeout = deadline(timeout_ms);
    let cancelled = Arc::new(AtomicBool::new(false));
    let pending = PendingPlan {
        cancelled: cancelled.clone(),
        result,
        started,
        timeout,
    };
    let monitor = worker.monitor.clone();
    let notifier = monitor.clone();
    // Closing a subscription drops its poller. Skip queued selection work,
    // and discard any result from a selection already in progress.
    let queued = worker.post(move |state| {
        if cancelled.load(Ordering::Acquire) {
            return;
        }
        let plan = if expired(started, timeout) {
            None
        } else {
            Some(plan(handler(state), &window, &message))
        };
        let result = if expired(started, timeout) {
            Err(UNAVAILABLE.into())
        } else {
            plan.unwrap_or_else(|| Err(UNAVAILABLE.into()))
        };
        // A cancelled poller closes the return channel. Recheck after sending
        // too, since its owner can retire the operation as the plan arrives.
        if reply.send(result).is_ok() && !cancelled.load(Ordering::Acquire) {
            notifier.notify();
        }
    });
    Box::new(move || {
        if queued.is_err() || !monitor.available() {
            return Some(Err(UNAVAILABLE.into()));
        }
        pending.poll()
    })
}
