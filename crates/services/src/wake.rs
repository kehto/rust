//! One event-loop wake per outstanding batch of host callbacks.
//! A wake carries no payload. Runtime::poll rechecks the exact endpoint and
//! capabilities before any service message can leave the host.

use kehto_runtime::ServiceRuntimeContext;
use std::sync::{Arc, Mutex, PoisonError};

#[derive(Default)]
struct State {
    context: Option<ServiceRuntimeContext>,
    ready: bool,
}

#[derive(Clone, Default)]
pub(crate) struct EventWake(Arc<Mutex<State>>);

impl EventWake {
    pub(crate) fn attach(&self, context: Option<&ServiceRuntimeContext>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = State {
            context: context.cloned(),
            ready: false,
        };
    }

    pub(crate) fn notify(&self) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if state.ready {
            return;
        }
        state.ready = true;
        let context = state.context.clone();
        drop(state);
        if let Some(context) = context {
            context.wake();
        }
    }

    pub(crate) fn begin_drain(&self) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).ready = false;
    }
}
