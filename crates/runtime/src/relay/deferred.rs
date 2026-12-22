use std::sync::Mutex;

use serde_json::Value;

use super::failure::service_call;
use super::plan::REFUSED;
use super::read::TIMEOUT_SECONDS;
use super::{PendingRelayPlan, RELAY_SERVICE_UNAVAILABLE, RelayHandler, RelayService};
use crate::{RelayPlanPoller, RuntimePermissions};

pub(super) type PlanKey = (String, &'static str, String);

pub(super) struct Deferred {
    request: PendingRelayPlan,
    poller: RelayPlanPoller,
    deadline: u64,
    needs_authority: bool,
}

impl RelayHandler {
    pub(super) fn defer(
        &mut self,
        request: PendingRelayPlan,
        poller: RelayPlanPoller,
        needs_authority: bool,
    ) {
        let deadline = (self.options.now)().saturating_add(TIMEOUT_SECONDS);
        self.deferred.insert(
            request.key(),
            Deferred {
                request,
                poller,
                deadline,
                needs_authority,
            },
        );
    }

    pub(super) fn poll_plans(
        &mut self,
        mut service: RelayService<'_>,
        permissions: Option<&Mutex<RuntimePermissions>>,
        now: u64,
        outgoing: &mut Vec<(String, Value)>,
    ) {
        // Poll every in-flight operation at most once per event-loop turn.
        for (key, mut pending) in std::mem::take(&mut self.deferred) {
            let window = pending.request.window_id.clone();
            if pending.needs_authority && permissions.is_none() {
                self.pending.remove(&key);
                outgoing.push((
                    window,
                    super::handler::failure(pending.request.message(), REFUSED),
                ));
                continue;
            }
            let plan = if now >= pending.deadline || service.is_none() {
                Err(RELAY_SERVICE_UNAVAILABLE.into())
            } else {
                match service_call(&mut pending.poller) {
                    Ok(Some(plan)) => plan,
                    Err(error) => Err(error.into()),
                    Ok(None) => {
                        self.deferred.insert(key, pending);
                        continue;
                    }
                }
            };
            self.complete_relay_plan(
                pending.request,
                plan,
                service.as_deref_mut(),
                permissions,
                &mut |response| outgoing.push((window.clone(), response)),
            );
        }
    }
}
