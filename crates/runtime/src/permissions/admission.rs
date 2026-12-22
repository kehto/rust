use super::{ApprovalFailure, ApprovalOutcome, PermissionPhase, RuntimePermissions};
use kehto_firewall::{
    PermissionCategory, PermissionPrincipal, PermissionRequest, PermissionRequirement,
    normalize_requirement,
};
use serde::Serialize;
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

/// Domains the host can expose and the applet's declarations from its verified manifest.
///
/// Available domains grant nothing on their own. Optional declarations are
/// considered only after every required interface and launch scope is covered.
#[derive(Clone, Debug, Default)]
pub struct PermissionAdmissionRequest {
    /// Bare domain names this host can provide for the document.
    pub available: Vec<String>,
    /// Required declarations in manifest order.
    pub required: Vec<String>,
    /// Optional declarations in manifest order.
    pub optional: Vec<String>,
    /// Additional non-interface authority required by the document itself.
    pub launch_requirements: Vec<PermissionRequirement>,
}

/// Result of pre-execution admission. Only [`Self::Admitted`] can carry live authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PermissionAdmissionStatus {
    /// All required scopes were granted.
    Admitted,
    /// The host refused a requirement or could not expose a required domain.
    Denied,
    /// The approval was cancelled or the endpoint changed.
    Cancelled,
    /// Required services, identity or storage were unavailable.
    Unavailable,
    /// A queue or prompt budget prevented admission.
    Busy,
    /// Durable grants left insufficient room for the decision.
    Capacity,
}

impl From<ApprovalFailure> for PermissionAdmissionStatus {
    fn from(value: ApprovalFailure) -> Self {
        match value {
            ApprovalFailure::Denied => Self::Denied,
            ApprovalFailure::Cancelled => Self::Cancelled,
            ApprovalFailure::Unavailable => Self::Unavailable,
            ApprovalFailure::Busy => Self::Busy,
            ApprovalFailure::Capacity => Self::Capacity,
        }
    }
}

#[derive(Clone, Debug)]
struct Proof {
    identity: Option<crate::Identity>,
    session_id: String,
    revision: Arc<()>,
    requirements: Vec<PermissionRequirement>,
}

/// An admission snapshot. The serialized result is informational only.
///
/// Check [`RuntimePermissions::is_admission_current`] before injection. A private
/// proof binds this result to one registration and its initial list of domains.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionAdmission {
    /// Overall outcome, independent of whether any optional domains were accepted.
    pub status: PermissionAdmissionStatus,
    /// The ordered interfaces to inject.
    pub domains: Vec<String>,
    /// Required domains absent or refused by the host.
    pub denied_required: Vec<String>,
    #[serde(skip)]
    proof: Option<Arc<Proof>>,
}

impl PermissionAdmission {
    pub(crate) fn matches_identity(&self, identity: &crate::Identity) -> bool {
        self.proof.as_ref().is_some_and(|proof| {
            proof
                .identity
                .as_ref()
                .is_none_or(|pinned| pinned == identity)
        })
    }

    fn failed(reason: ApprovalFailure, denied_required: Vec<String>) -> Self {
        Self {
            status: reason.into(),
            domains: Vec::new(),
            denied_required,
            proof: None,
        }
    }

    /// Whether the original request succeeded. Use the manager to recheck live authority.
    pub fn is_admitted(&self) -> bool {
        self.status == PermissionAdmissionStatus::Admitted && self.proof.is_some()
    }
}

fn unique(domains: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    domains
        .iter()
        .filter(|domain| seen.insert(domain.as_str()))
        .cloned()
        .collect()
}

fn interfaces(domains: &[String]) -> Vec<PermissionRequirement> {
    domains
        .iter()
        .map(PermissionRequirement::interface)
        .collect()
}

pub(super) struct AdmissionStep {
    pub scopes: Vec<PermissionRequirement>,
    domains: Vec<String>,
    required: bool,
}

pub(super) struct AdmissionPlan {
    pub window_id: String,
    pub steps: VecDeque<AdmissionStep>,
    granted: Vec<String>,
    launch: Vec<PermissionRequirement>,
}

impl AdmissionPlan {
    pub fn record(&mut self, outcome: ApprovalOutcome<()>) -> Result<(), PermissionAdmission> {
        let step = self.steps.pop_front().expect("active admission step");
        match outcome {
            Ok(()) => self.granted.extend(step.domains),
            Err(error) if step.required || error == ApprovalFailure::Cancelled => {
                let denied = if step.required {
                    step.domains
                } else {
                    Vec::new()
                };
                return Err(PermissionAdmission::failed(error, denied));
            }
            Err(_) => {}
        }
        Ok(())
    }
}

impl RuntimePermissions {
    fn launch_scopes(
        &self,
        request: &PermissionAdmissionRequest,
    ) -> ApprovalOutcome<Vec<PermissionRequirement>> {
        for domains in [&request.available, &request.required, &request.optional] {
            if domains.len() > 128
                || domains.iter().any(|name| {
                    !name.starts_with(|first: char| first.is_ascii_lowercase())
                        || !name
                            .bytes()
                            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                })
            {
                return Err(ApprovalFailure::Denied);
            }
        }
        if request.launch_requirements.len() > 128 {
            return Err(ApprovalFailure::Denied);
        }
        request
            .launch_requirements
            .iter()
            .map(|requirement| {
                if requirement.category == PermissionCategory::Interface {
                    return Err(ApprovalFailure::Denied);
                }
                normalize_requirement(requirement, &self.adapter.policy)
                    .map_err(|_| ApprovalFailure::Denied)
            })
            .collect()
    }

    fn still_granted(&self, window_id: &str, requirements: &[PermissionRequirement]) -> bool {
        let Ok(source) = self.source(window_id) else {
            return false;
        };
        if requirements.is_empty() {
            return true;
        }
        let request = PermissionRequest {
            principal: source.principal.clone(),
            session_id: source.session_id.clone(),
            request_id: "interface-admission-check".into(),
            requirements: requirements.to_vec(),
        };
        self.evaluate(&request)
            .and_then(|decision| self.missing(&request, decision))
            .is_ok_and(|missing| missing.is_empty())
    }

    /// Does the current principal hold this interface through a stored decision or a live rule?
    pub fn has_interface(&self, window_id: &str, domain: &str) -> bool {
        self.still_granted(window_id, &[PermissionRequirement::interface(domain)])
    }

    /// Decide a document's usable interfaces before running its code.
    ///
    /// The UI sees required and launch scopes together. Each available optional
    /// domain gets its own request. Startup never offers a once-only approval.
    pub fn admit(
        &mut self,
        window_id: &str,
        request: &PermissionAdmissionRequest,
    ) -> PermissionAdmission {
        let mut plan = match self.plan_admission(window_id, request) {
            Ok(plan) => plan,
            Err(failure) => return failure,
        };
        while let Some(step) = plan.steps.front() {
            let result = self.authorize_phase(
                window_id,
                "interface.admit",
                &step.scopes,
                PermissionPhase::Admission,
            );
            if let Err(failure) = plan.record(result.map(drop)) {
                return failure;
            }
        }
        self.finish_admission(plan)
    }

    pub(super) fn plan_admission(
        &self,
        window_id: &str,
        request: &PermissionAdmissionRequest,
    ) -> Result<AdmissionPlan, PermissionAdmission> {
        let failed = |error| PermissionAdmission::failed(error, Vec::new());
        self.source(window_id).map_err(failed)?;
        let launch = self.launch_scopes(request).map_err(failed)?;
        let available: HashSet<_> = request.available.iter().collect();
        let required = unique(&request.required);
        let missing: Vec<_> = required
            .iter()
            .filter(|name| !available.contains(name))
            .cloned()
            .collect();
        if !missing.is_empty() {
            return Err(PermissionAdmission::failed(
                ApprovalFailure::Denied,
                missing,
            ));
        }
        let mut steps = VecDeque::new();
        let mut scopes = interfaces(&required);
        scopes.extend_from_slice(&launch);
        if !scopes.is_empty() {
            steps.push_back(AdmissionStep {
                scopes,
                domains: required.clone(),
                required: true,
            });
        }
        for domain in unique(&request.optional) {
            if !required.contains(&domain) && available.contains(&domain) {
                steps.push_back(AdmissionStep {
                    scopes: vec![PermissionRequirement::interface(&domain)],
                    domains: vec![domain],
                    required: false,
                });
            }
        }
        Ok(AdmissionPlan {
            window_id: window_id.into(),
            steps,
            granted: Vec::new(),
            launch,
        })
    }

    pub(super) fn finish_admission(&self, plan: AdmissionPlan) -> PermissionAdmission {
        let window_id = &plan.window_id;
        let mut requirements = interfaces(&plan.granted);
        requirements.extend(plan.launch);
        if !self.allowed(window_id, &requirements, PermissionPhase::Admission)
            || !self.still_granted(window_id, &requirements)
        {
            return PermissionAdmission::failed(ApprovalFailure::Cancelled, Vec::new());
        }
        let source = &self.sources[window_id];
        PermissionAdmission {
            status: PermissionAdmissionStatus::Admitted,
            domains: plan.granted,
            denied_required: Vec::new(),
            proof: Some(Arc::new(Proof {
                identity: self.preparations.get(window_id).map(|p| p.identity.clone()),
                session_id: source.session_id.clone(),
                revision: source.revision.clone(),
                requirements,
            })),
        }
    }

    /// Recheck a specific admission after any asynchronous launch work, before injection.
    pub fn is_admission_current(&self, window_id: &str, admission: &PermissionAdmission) -> bool {
        let (Ok(source), Some(proof)) = (self.source(window_id), &admission.proof) else {
            return false;
        };
        admission.is_admitted()
            && admission.denied_required.is_empty()
            && Arc::ptr_eq(&source.revision, &proof.revision)
            && proof
                .requirements
                .iter()
                .filter(|r| r.category == PermissionCategory::Interface)
                .map(|r| &r.domain)
                .eq(&admission.domains)
            && self.allowed(window_id, &proof.requirements, PermissionPhase::Admission)
            && self.still_granted(window_id, &proof.requirements)
    }

    /// Does this registration own a previously issued admission, even after revocation?
    ///
    /// Use only to retire a cancelled launch without touching its replacement.
    /// Always call [`Self::is_admission_for`] before attaching a port or executing code.
    pub fn owns_admission(
        &self,
        window_id: &str,
        principal: &PermissionPrincipal,
        admission: &PermissionAdmission,
    ) -> bool {
        let (Some(source), Some(proof)) = (self.sources.get(window_id), &admission.proof) else {
            return false;
        };
        &source.principal == principal && source.session_id == proof.session_id
    }

    /// Bind a provisional admission to the exact principal that will receive the document port.
    pub fn is_admission_for(
        &self,
        window_id: &str,
        principal: &PermissionPrincipal,
        admission: &PermissionAdmission,
    ) -> bool {
        self.owns_admission(window_id, principal, admission)
            && self.is_admission_current(window_id, admission)
    }
}
