use super::coordinator::Pending;
use super::{ApprovalAnswer, ApprovalFailure, ApprovalOutcome, ApprovalSignal, RuntimePermissions};
use kehto_firewall::{
    PermissionDecision, PermissionEffect, PermissionError, PermissionGrant, PermissionLifetime,
    PermissionRequest, PermissionRequirement, PermissionRuleAction, admit_permission_grants,
    consume_permission_grants, evaluate_permissions,
};
use std::panic::{AssertUnwindSafe, catch_unwind};

impl RuntimePermissions {
    fn rule(
        &self,
        request: &PermissionRequest,
        missing: &[PermissionRequirement],
    ) -> PermissionRuleAction {
        self.adapter
            .default_decision
            .as_ref()
            .map_or(PermissionRuleAction::Ask, |rule| {
                catch_unwind(AssertUnwindSafe(|| rule(request, missing)))
                    .unwrap_or(PermissionRuleAction::Ask)
            })
    }

    /// Stored denials take precedence. Check a standing rule on the full request
    /// and then on individual gaps so only uncovered scopes reach the UI.
    pub(super) fn missing(
        &self,
        request: &PermissionRequest,
        decision: PermissionDecision,
    ) -> ApprovalOutcome<Vec<PermissionRequirement>> {
        match decision.decision {
            PermissionRuleAction::Deny => return Err(ApprovalFailure::Denied),
            PermissionRuleAction::Allow => return Ok(Vec::new()),
            PermissionRuleAction::Ask => {}
        }
        let mut missing = decision.missing;
        match self.rule(request, &missing) {
            PermissionRuleAction::Deny => return Err(ApprovalFailure::Denied),
            PermissionRuleAction::Allow => missing.clear(),
            PermissionRuleAction::Ask => {
                missing.retain(|item| {
                    self.rule(request, std::slice::from_ref(item)) != PermissionRuleAction::Allow
                });
            }
        }
        Ok(missing)
    }

    pub(super) fn evaluate(
        &self,
        request: &PermissionRequest,
    ) -> ApprovalOutcome<PermissionDecision> {
        evaluate_permissions(&self.state, request, &self.adapter.policy)
            .map_err(|_| ApprovalFailure::Denied)
    }

    pub(super) fn apply_answer(
        &mut self,
        entry: &Pending,
        answer: ApprovalAnswer,
    ) -> ApprovalOutcome<()> {
        let displayed = entry.displayed.as_ref().ok_or(ApprovalFailure::Cancelled)?;
        let (effect, lifetime) = match answer {
            ApprovalAnswer::Cancel => return Err(ApprovalFailure::Cancelled),
            ApprovalAnswer::Deny(PermissionLifetime::Once) => return Err(ApprovalFailure::Denied),
            ApprovalAnswer::Deny(lifetime) => (PermissionEffect::Deny, lifetime),
            ApprovalAnswer::Allow(lifetime) => (PermissionEffect::Allow, lifetime),
        };
        if effect == PermissionEffect::Allow && !entry.lifetimes.contains(&lifetime) {
            return Err(ApprovalFailure::Unavailable);
        }
        let request = &entry.request;
        let latest = self.evaluate(request)?;
        let keep = latest.grant_ids.clone();
        let uncovered = self.missing(request, latest)?;
        if uncovered.iter().any(|scope| !displayed.contains(scope)) {
            return Err(ApprovalFailure::Cancelled);
        }
        let durable = lifetime == PermissionLifetime::Persistent;
        let grants = displayed
            .iter()
            .enumerate()
            .map(|(index, scope)| PermissionGrant {
                id: format!("{}-{index}", request.request_id),
                principal: request.principal.clone(),
                permission: scope.clone(),
                effect,
                lifetime,
                session_id: (!durable).then(|| request.session_id.clone()),
                request_id: (lifetime == PermissionLifetime::Once)
                    .then(|| request.request_id.clone()),
            })
            .collect::<Vec<_>>();
        let admission = admit_permission_grants(&self.state, &grants, &self.adapter.policy, &keep)
            .map_err(|error| match error {
                PermissionError::GrantLimitExceeded => ApprovalFailure::Capacity,
                _ => ApprovalFailure::Unavailable,
            })?;
        entry.signal.check()?;
        // Eviction forgets cached answers without cancelling earlier executions.
        self.commit(admission.state, durable)?;
        if effect == PermissionEffect::Deny {
            return Err(ApprovalFailure::Denied);
        }
        Ok(())
    }

    pub(super) fn execute_approved(&mut self, entry: &Pending) -> ApprovalOutcome<ApprovalSignal> {
        let request = &entry.request;
        let consumed = consume_permission_grants(&self.state, request, &self.adapter.policy)
            .map_err(|_| ApprovalFailure::Denied)?;
        // A standing rule can cover part of the request. The pure evaluator
        // leaves single-use grants untouched on Ask, so retire this request's
        // tokens in that case as well. A token must never outlive its request.
        self.state = consumed.state;
        let spent =
            |grant: &PermissionGrant| grant.request_id.as_ref() == Some(&request.request_id);
        if entry.displayed.is_some() && self.grants().iter().any(spent) {
            self.state = self.state.retain(|grant| !spent(grant));
        }
        if !self.missing(request, consumed.decision)?.is_empty()
            || entry.signal.aborted()
            || !self.allowed(&entry.window_id, &request.requirements, entry.phase)
        {
            return Err(ApprovalFailure::Cancelled);
        }
        Ok(entry.signal.clone())
    }
}
