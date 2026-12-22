use super::{
    ApprovalAnswer, ApprovalFailure, ApprovalOutcome, ApprovalPrompt, ApprovalSignal,
    PermissionPhase, RateLimitMode, RuntimePermissions,
};
use kehto_firewall::{
    PermissionLifetime, PermissionPrincipal, PermissionRequest, PermissionRequirement,
    create_permission_state, evaluate_permissions,
};
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Weak};

/// A local, non-serializable handle. Replaying a completed ticket cannot mint another approval.
#[derive(Clone, Debug)]
pub struct ApprovalTicket {
    pub(super) owner: Arc<()>,
    signal: ApprovalSignal,
}

impl ApprovalTicket {
    /// Withdraw this request without cancelling a sibling's prompt.
    pub fn cancel(&self) {
        self.signal.cancel();
    }

    /// Check for explicit cancellation or source retirement.
    pub fn aborted(&self) -> bool {
        self.signal.aborted()
    }
}

/// A host event loop can poll a ticket after another prompt resolves.
#[derive(Clone, Debug)]
pub enum ApprovalProgress {
    /// An earlier equivalent request owns the prompt.
    Waiting,
    /// Present this snapshot, then pass the user's choice to [`RuntimePermissions::answer_approval`].
    Prompt(ApprovalPrompt),
    /// The operation may start. Retain the signal while asynchronous work is in flight.
    Authorized(ApprovalSignal),
}

pub(super) struct Pending {
    pub owner: Weak<()>,
    pub window_id: String,
    pub request: PermissionRequest,
    pub signal: ApprovalSignal,
    pub phase: PermissionPhase,
    pub lifetimes: Vec<PermissionLifetime>,
    pub displayed: Option<Vec<PermissionRequirement>>,
    deadline: u64,
}

impl Pending {
    fn equivalent(&self, other: &Self) -> bool {
        fn counts(items: &[PermissionRequirement]) -> HashMap<&PermissionRequirement, usize> {
            let mut counts = HashMap::new();
            for item in items {
                *counts.entry(item).or_default() += 1;
            }
            counts
        }
        self.request.session_id == other.request.session_id
            && counts(&self.request.requirements) == counts(&other.request.requirements)
    }

    fn prompt(&self, missing: &[PermissionRequirement]) -> ApprovalProgress {
        ApprovalProgress::Prompt(ApprovalPrompt {
            request: self.request.clone(),
            missing: missing.to_vec(),
            signal: self.signal.clone(),
            allow_lifetimes: self.lifetimes.clone(),
        })
    }
}

impl RuntimePermissions {
    /// Queue a protected operation for an asynchronous UI. Call [`Self::poll_approval`]
    /// to obtain its prompt or the authority to execute. The queue retains its own
    /// normalized copy of the scopes and charges the operation budget once.
    pub fn begin_approval(
        &mut self,
        window_id: &str,
        operation: &str,
        requirements: &[PermissionRequirement],
    ) -> ApprovalOutcome<ApprovalTicket> {
        self.enqueue(
            window_id,
            operation,
            requirements,
            PermissionPhase::Operation,
        )
    }

    pub(super) fn enqueue(
        &mut self,
        window_id: &str,
        operation: &str,
        requirements: &[PermissionRequirement],
        phase: PermissionPhase,
    ) -> ApprovalOutcome<ApprovalTicket> {
        self.expire_pending();
        self.source(window_id)?;
        if !self.allowed(window_id, requirements, phase) {
            return Err(ApprovalFailure::Denied);
        }
        if phase == PermissionPhase::Operation {
            self.charge(window_id, operation, RateLimitMode::Enforce)?;
        }
        if self.pending.len() >= self.adapter.max_pending {
            return Err(ApprovalFailure::Busy);
        }
        if requirements.len() > self.max_requirements {
            return Err(ApprovalFailure::Denied);
        }
        let request_id = self.request_id()?;
        let source = self.source(window_id)?;
        let mut request = PermissionRequest {
            principal: source.principal.clone(),
            session_id: source.session_id.clone(),
            request_id,
            requirements: requirements.to_vec(),
        };
        request.requirements =
            evaluate_permissions(&create_permission_state(), &request, &self.adapter.policy)
                .map_err(|_| ApprovalFailure::Denied)?
                .missing;
        if request.requirements.len() > self.max_requirements {
            return Err(ApprovalFailure::Denied);
        }
        let mut lifetimes = Vec::new();
        if phase == PermissionPhase::Operation {
            lifetimes.push(PermissionLifetime::Once);
        }
        lifetimes.push(PermissionLifetime::Session);
        if matches!(source.principal, PermissionPrincipal::Verified { .. })
            && self.adapter.persistence.is_some()
        {
            lifetimes.push(PermissionLifetime::Persistent);
        }
        let signal = ApprovalSignal::issued(source.generation.clone());
        let owner = Arc::new(());
        self.pending.push(Pending {
            owner: Arc::downgrade(&owner),
            window_id: window_id.into(),
            request,
            signal: signal.clone(),
            phase,
            lifetimes,
            displayed: None,
            deadline: (self.adapter.now)().saturating_add(self.adapter.timeout_ms),
        });
        Ok(ApprovalTicket { signal, owner })
    }

    fn request_id(&mut self) -> ApprovalOutcome<String> {
        // A host can supply a deterministic identity generator. Refuse collisions
        // with pending requests or restored records instead of replacing grants.
        for _ in 0..4 {
            let bytes = (self.adapter.random_id)().ok_or(ApprovalFailure::Unavailable)?;
            let id = format!("{:032x}", u128::from_be_bytes(bytes));
            let prefix = format!("{id}-");
            if !self
                .pending
                .iter()
                .any(|entry| entry.request.request_id == id)
                && !self
                    .grants()
                    .iter()
                    .any(|grant| grant.id.starts_with(&prefix))
            {
                return Ok(id);
            }
        }
        Err(ApprovalFailure::Unavailable)
    }

    /// Remove cancelled and timed-out approvals. Call this from a host timer to
    /// dismiss a silent prompt even when no further work arrives. Every begin,
    /// poll and answer checks the deadline too. Running operations have no prompt timer.
    pub fn expire_pending(&mut self) {
        let now = (self.adapter.now)();
        self.pending.retain(|entry| {
            if now >= entry.deadline || entry.owner.strong_count() == 0 {
                entry.signal.cancel();
            }
            !entry.signal.aborted()
        });
        self.expire_preparations();
    }

    /// Number of occupied approval slots after checking cancellation and deadlines.
    pub fn pending_count(&mut self) -> usize {
        self.expire_pending();
        self.pending.len()
    }

    fn pending_index(&mut self, ticket: &ApprovalTicket) -> ApprovalOutcome<usize> {
        self.expire_pending();
        let index = self
            .pending
            .iter()
            .position(|entry| entry.signal.same_request(&ticket.signal))
            .ok_or(ApprovalFailure::Cancelled)?;
        let entry = &self.pending[index];
        if !self.available()
            || !self.allowed(&entry.window_id, &entry.request.requirements, entry.phase)
        {
            self.pending.remove(index).signal.cancel();
            return Err(ApprovalFailure::Cancelled);
        }
        Ok(index)
    }

    /// Poll the next decision. Repeated polls of the same visible prompt do not
    /// spend a second prompt token. Independent scopes can proceed concurrently.
    pub fn poll_approval(&mut self, ticket: &ApprovalTicket) -> ApprovalOutcome<ApprovalProgress> {
        self.poll(ticket, true)
    }

    fn poll(
        &mut self,
        ticket: &ApprovalTicket,
        can_prompt: bool,
    ) -> ApprovalOutcome<ApprovalProgress> {
        let index = self.pending_index(ticket)?;
        let entry = &self.pending[index];
        if self.pending[..index]
            .iter()
            .any(|other| other.equivalent(entry))
        {
            return Ok(ApprovalProgress::Waiting);
        }
        if let Some(missing) = &entry.displayed {
            return Ok(entry.prompt(missing));
        }
        let mut entry = self.pending.remove(index);
        let missing = self.missing(&entry.request, self.evaluate(&entry.request)?)?;
        if missing.is_empty() {
            return self
                .execute_approved(&entry)
                .map(ApprovalProgress::Authorized);
        }
        if !can_prompt {
            return Err(ApprovalFailure::Unavailable);
        }
        self.charge_prompt(&entry.window_id)?;
        let prompt = entry.prompt(&missing);
        entry.displayed = Some(missing);
        self.pending.insert(index, entry);
        Ok(prompt)
    }

    /// Accept an answer exactly once, after revalidating the displayed scopes,
    /// endpoint, policy, cancellation and approval deadline.
    pub fn answer_approval(
        &mut self,
        ticket: &ApprovalTicket,
        answer: ApprovalAnswer,
    ) -> ApprovalOutcome<ApprovalSignal> {
        let index = self.pending_index(ticket)?;
        let entry = self.pending.remove(index);
        self.apply_answer(&entry, answer)?;
        self.execute_approved(&entry)
    }

    pub(super) fn authorize_phase(
        &mut self,
        window_id: &str,
        operation: &str,
        requirements: &[PermissionRequirement],
        phase: PermissionPhase,
    ) -> ApprovalOutcome<ApprovalSignal> {
        let ticket = self.enqueue(window_id, operation, requirements, phase)?;
        match self.poll(&ticket, self.adapter.prompt.is_some())? {
            ApprovalProgress::Waiting => {
                ticket.cancel();
                Err(ApprovalFailure::Busy)
            }
            ApprovalProgress::Authorized(signal) => Ok(signal),
            ApprovalProgress::Prompt(prompt) => {
                let callback = self
                    .adapter
                    .prompt
                    .as_mut()
                    .expect("prompt availability checked by poll");
                let Ok(answer) = catch_unwind(AssertUnwindSafe(|| callback(&prompt))) else {
                    ticket.cancel();
                    return Err(ApprovalFailure::Unavailable);
                };
                self.answer_approval(&ticket, answer)
            }
        }
    }

    /// Synchronously approve an operation and consume its single-use grants.
    ///
    /// An operation that will complete later should retain the returned signal.
    /// Drop any host manager lock before executing service code.
    pub fn authorize(
        &mut self,
        window_id: &str,
        operation: &str,
        requirements: &[PermissionRequirement],
    ) -> ApprovalOutcome<ApprovalSignal> {
        self.authorize_phase(
            window_id,
            operation,
            requirements,
            PermissionPhase::Operation,
        )
    }

    /// Run an approved action exactly once. Discard its result on cancellation.
    pub fn run<T>(
        &mut self,
        window_id: &str,
        operation: &str,
        requirements: &[PermissionRequirement],
        execute: impl FnOnce(&ApprovalSignal) -> T,
    ) -> ApprovalOutcome<T> {
        let signal = self.authorize(window_id, operation, requirements)?;
        signal.check()?;
        let value = execute(&signal);
        if !signal.aborted() && !self.allowed(window_id, requirements, PermissionPhase::Operation) {
            signal.cancel();
        }
        signal.check()?;
        Ok(value)
    }
}
