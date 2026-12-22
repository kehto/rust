use std::sync::Mutex;

use serde_json::Value;

use super::failure::service_call;
use super::plan::{PlanStatus, approval_error};
use super::read::TIMEOUT_SECONDS;
use super::{PendingRelayPlan, RELAY_SERVICE_UNAVAILABLE, RelayHandler, RelayService};
use crate::{ApprovalFailure, RelayPlanPoller, RuntimePermissions};

pub(super) type PlanKey = (String, &'static str, String);

pub(super) struct Deferred {
    request: PendingRelayPlan,
    poller: RelayPlanPoller,
    deadline: u64,
}

impl RelayHandler {
    pub(super) fn defer(&mut self, request: PendingRelayPlan, poller: RelayPlanPoller) {
        let deadline = (self.options.now)().saturating_add(TIMEOUT_SECONDS);
        self.deferred.insert(
            request.key(),
            Deferred {
                request,
                poller,
                deadline,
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
            match pending.request.status(permissions) {
                Ok(PlanStatus::Ready(_)) => {}
                Err(ApprovalFailure::Busy) if now < pending.deadline => {
                    self.deferred.insert(key, pending);
                    continue;
                }
                status => {
                    self.pending.remove(&key);
                    if let Err(error) = status
                        && let Some(response) = pending
                            .request
                            .rejection(permissions, approval_error(error))
                    {
                        outgoing.push((window, response));
                    }
                    continue;
                }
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
