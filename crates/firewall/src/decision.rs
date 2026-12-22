use std::cmp::Ordering;
use std::collections::HashSet;

use crate::grants::{remove_consumed, validate_principal};
use crate::scopes::{matches_scope, valid_text};
use crate::{
    PermissionCategory, PermissionDecision, PermissionEffect, PermissionError, PermissionGrant,
    PermissionLifetime, PermissionPolicyOptions, PermissionReason, PermissionRequest,
    PermissionRequirement, PermissionRuleAction, PermissionState, normalize_requirement,
    permission_limits,
};

fn requirements(
    request: &PermissionRequest,
    options: &PermissionPolicyOptions,
) -> Result<Vec<PermissionRequirement>, PermissionError> {
    // Match web's check of the submitted list before implicit access is added.
    if !valid_text(&request.session_id, 256)
        || !valid_text(&request.request_id, 256)
        || request.requirements.is_empty()
        || request.requirements.len() > permission_limits(options)?.max_requirements
    {
        return Err(PermissionError::InvalidRequest);
    }
    let mut normalized = Vec::with_capacity(request.requirements.len());
    let mut interfaces = HashSet::new();
    for req in &request.requirements {
        normalized.push(normalize_requirement(req, options)?);
        if req.category == PermissionCategory::Interface {
            interfaces.insert(&req.domain);
        }
    }
    for req in &request.requirements {
        if interfaces.insert(&req.domain) {
            normalized.push(PermissionRequirement::interface(&req.domain));
        }
    }
    Ok(normalized)
}

fn matches(
    grant: &PermissionGrant,
    requirement: &PermissionRequirement,
    request: &PermissionRequest,
) -> bool {
    let permission = &grant.permission;
    grant.principal == request.principal
        && (grant.lifetime == PermissionLifetime::Persistent
            || grant.session_id.as_ref() == Some(&request.session_id))
        && (grant.lifetime != PermissionLifetime::Once
            || grant.request_id.as_ref() == Some(&request.request_id))
        && permission.category == requirement.category
        && permission.domain == requirement.domain
        && permission.operation == requirement.operation
        && matches_scope(&permission.scope, &requirement.scope)
}

fn rank(a: &PermissionGrant, b: &PermissionGrant) -> Ordering {
    // Web sorts stable grant IDs by UTF-16 code unit, including non-BMP text.
    a.lifetime
        .cmp(&b.lifetime)
        .then_with(|| a.id.encode_utf16().cmp(b.id.encode_utf16()))
}

/// Evaluate all scopes and implicit interface access against one snapshot.
///
/// A matching refusal wins. Otherwise the most durable approval is used for
/// each requirement. Missing scopes are listed in request order. This step
/// leaves one-use grants intact until [`consume_permission_grants`].
pub fn evaluate_permissions(
    state: &PermissionState,
    request: &PermissionRequest,
    options: &PermissionPolicyOptions,
) -> Result<PermissionDecision, PermissionError> {
    validate_principal(&request.principal)?;
    let mut grant_ids = Vec::new();
    let mut used = HashSet::new();
    let mut missing = Vec::new();
    for requirement in requirements(request, options)? {
        let mut selected = None;
        for grant in state
            .grants()
            .iter()
            .filter(|g| matches(g, &requirement, request))
        {
            if grant.effect == PermissionEffect::Deny {
                return Ok(PermissionDecision {
                    decision: PermissionRuleAction::Deny,
                    reason: PermissionReason::ExplicitDenial,
                    grant_ids: vec![grant.id.clone()],
                    missing: Vec::new(),
                });
            }
            if selected.is_none_or(|first| rank(grant, first).is_lt()) {
                selected = Some(grant);
            }
        }
        if let Some(grant) = selected {
            if used.insert(&grant.id) {
                grant_ids.push(grant.id.clone());
            }
        } else {
            missing.push(requirement);
        }
    }
    let (decision, reason) = if missing.is_empty() {
        (PermissionRuleAction::Allow, PermissionReason::Granted)
    } else {
        (
            PermissionRuleAction::Ask,
            PermissionReason::ApprovalRequired,
        )
    };
    Ok(PermissionDecision {
        decision,
        reason,
        grant_ids,
        missing,
    })
}

/// The final policy decision and the state to install before any side effect.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PermissionConsumeResult {
    /// Freshly evaluated decision.
    pub decision: PermissionDecision,
    /// Original snapshot on ask or denial. Successful operations consume one-use grants.
    pub state: PermissionState,
}

/// Recheck against the current policy and consume only the single-use grants used on allow.
///
/// The caller must commit the returned state atomically before executing the operation.
pub fn consume_permission_grants(
    state: &PermissionState,
    request: &PermissionRequest,
    options: &PermissionPolicyOptions,
) -> Result<PermissionConsumeResult, PermissionError> {
    let decision = evaluate_permissions(state, request, options)?;
    let state = if decision.decision == PermissionRuleAction::Allow {
        remove_consumed(state, &decision.grant_ids)
    } else {
        state.clone()
    };
    Ok(PermissionConsumeResult { decision, state })
}
