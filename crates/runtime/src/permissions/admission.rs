use super::{ApprovalFailure, ApprovalOutcome, PermissionPhase, RuntimePermissions};
use kehto_firewall::{
    PermissionCategory, PermissionPrincipal, PermissionRequest, PermissionRequirement,
    normalize_requirement,
};
use serde::Serialize;
use std::collections::HashSet;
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
    proof: Option<Proof>,
}

impl PermissionAdmission {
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
        let failed = |error| PermissionAdmission::failed(error, Vec::new());
        if let Err(error) = self.source(window_id) {
            return failed(error);
        }
        let launch = match self.launch_scopes(request) {
            Ok(scopes) => scopes,
            Err(error) => return failed(error),
        };
        let available: HashSet<_> = request.available.iter().collect();
        let mut granted = unique(&request.required);
        let missing: Vec<_> = granted
            .iter()
            .filter(|name| !available.contains(name))
            .cloned()
            .collect();
        if !missing.is_empty() {
            return PermissionAdmission::failed(ApprovalFailure::Denied, missing);
        }
        let mut required = interfaces(&granted);
        required.extend_from_slice(&launch);
        let mut approve = |scopes: &[PermissionRequirement]| {
            self.authorize_phase(
                window_id,
                "interface.admit",
                scopes,
                PermissionPhase::Admission,
            )
        };
        if !required.is_empty()
            && let Err(error) = approve(&required)
        {
            return PermissionAdmission::failed(error, granted);
        }
        for domain in unique(&request.optional) {
            if granted.contains(&domain) || !available.contains(&domain) {
                continue;
            }
            match approve(&[PermissionRequirement::interface(&domain)]) {
                Ok(_) => granted.push(domain),
                Err(ApprovalFailure::Cancelled) => return failed(ApprovalFailure::Cancelled),
                Err(_) => {}
            }
        }
        let mut requirements = interfaces(&granted);
        requirements.extend(launch);
        if !self.allowed(window_id, &requirements, PermissionPhase::Admission)
            || !self.still_granted(window_id, &requirements)
        {
            return failed(ApprovalFailure::Cancelled);
        }
        let revision = self.sources[window_id].revision.clone();
        PermissionAdmission {
            status: PermissionAdmissionStatus::Admitted,
            domains: granted,
            denied_required: Vec::new(),
            proof: Some(Proof {
                session_id: self.sources[window_id].session_id.clone(),
                revision,
                requirements,
            }),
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
