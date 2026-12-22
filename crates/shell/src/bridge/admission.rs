use super::{
    FrameId, ShellBridge,
    registry::{Frame, Phase},
};
use crate::{
    BrowserLaunchMode, BrowserRemoteSource, OriginIdentity, ProjectionError, ShellEnvironment,
    ShellRuntime, classify_browser_remote_sources, prepare_napplet_srcdoc_with_options,
    resolve_shell_environment, validate_napplet_markup,
};
use kehto_nip::VerifiedArtifact;
use kehto_runtime::{PermissionAdmission, PermissionAdmissionRequest, PermissionAdmissionStatus};

/// Host input to one verified document launch.
///
/// The host owns the slot and proposed grants. The applet cannot supply any
/// field of this request through a NAP message.
#[derive(Debug)]
pub struct BrowserAdmissionRequest<'a> {
    /// Host window slot. The default instance ID is this same stable value.
    pub window_id: String,
    /// Stable host storage slot for this instance.
    pub instance_id: String,
    /// Verified, signed source before any HTML injection.
    pub artifact: &'a VerifiedArtifact,
    /// Host-approved upper bound on domains to expose.
    pub available: Vec<String>,
    /// Optional direct browser access. Requires an approval adapter.
    pub remote_sources: Vec<BrowserRemoteSource>,
}

impl<'a> BrowserAdmissionRequest<'a> {
    /// Start with direct network access disabled.
    pub fn new(
        window_id: impl Into<String>,
        artifact: &'a VerifiedArtifact,
        available: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Self {
        let window_id = window_id.into();
        Self {
            instance_id: window_id.clone(),
            window_id,
            artifact,
            available: available
                .into_iter()
                .map(|name| name.as_ref().to_owned())
                .collect(),
            remote_sources: Vec::new(),
        }
    }
}

/// A verified document ready for the parent projection to mount.
///
/// Pass `srcdoc` as a string, without embedding it in parent HTML or evaluating
/// it. Keep `frame_id` in the trusted host and route callbacks by this handle.
#[derive(Debug)]
pub struct PreparedNapplet {
    /// Unforgeable from the applet wire, fresh on every preparation.
    pub frame_id: FrameId,
    /// The injection and the verified applet HTML, ready for `iframe.srcdoc`.
    pub srcdoc: String,
    /// Copy of the frozen, per-document domain and service set.
    pub environment: ShellEnvironment,
    /// Effective direct or mediated network policy.
    pub mode: BrowserLaunchMode,
    /// Optional interfaces deliberately excluded from this launch.
    pub omitted_optional: Vec<BrowserAdmissionOmission>,
}

/// Why an otherwise optional manifest declaration was omitted.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum BrowserAdmissionOmission {
    /// NAP-RESOURCE requires direct browser access to be disabled.
    DirectNetworkExcludesResource,
}

/// Why the host could not prepare a launch document.
#[derive(Debug, Clone, Eq, PartialEq, thiserror::Error)]
pub enum ShellError {
    /// The runtime is no longer available for new registrations.
    #[error("the bridge is closed or the runtime is unavailable")]
    Unavailable,
    /// A blank window or instance ID cannot identify a storage scope.
    #[error("a non-empty window and instance identifier are required")]
    MissingSlot,
    /// Active and pending mounts both own their slots until explicitly closed.
    #[error("window or storage slot already occupied")]
    SlotOccupied,
    /// An ACL block overrides all launch grants.
    #[error("the host has blocked this applet")]
    Blocked,
    /// One or more required bare domains were unavailable to this document.
    #[error("required domains unavailable: {0:?}")]
    MissingRequirements(Vec<String>),
    /// A required resource domain conflicts with direct browser sources.
    #[error("direct browser access cannot be combined with resource")]
    Incompatible,
    /// Scoped permission admission was requested without a working adapter.
    #[error("permission admission is unavailable")]
    AdmissionUnavailable,
    /// The approval policy declined or could not complete the request.
    #[error("document admission failed: {status:?}")]
    Admission {
        /// Runtime's exact failure category.
        status: PermissionAdmissionStatus,
        /// Required interfaces involved in the denial.
        denied_required: Vec<String>,
    },
    /// The document or a direct browser source was unsafe to project.
    #[error(transparent)]
    Projection(#[from] ProjectionError),
}

/// Result of preparing one applet document, before binding its private port.
pub type BrowserAdmissionResult = Result<PreparedNapplet, ShellError>;

/// Require scoped permission admission for this launch.
///
/// Every required interface and exact network source is checked before the
/// document leaves Rust. If the mount fails or is abandoned, call
/// [`ShellBridge::close_frame`] to release the pending grant immediately.
pub fn admit_browser_document<R: ShellRuntime>(
    bridge: &mut ShellBridge<R>,
    request: BrowserAdmissionRequest<'_>,
) -> BrowserAdmissionResult {
    bridge.prepare(request, true)
}

impl<R: ShellRuntime> ShellBridge<R> {
    /// Prepare a document in a trusted, stable window slot.
    ///
    /// The explicit host grants are intersected with currently available
    /// bindings. With a permission adapter, manifest declarations and scoped
    /// approvals further limit the result. Missing optional domains never
    /// prevent launch. If the host reuses a window ID for a different applet
    /// instance, use [`Self::prepare_instance`] with a distinct storage slot.
    pub fn prepare_napplet(
        &mut self,
        window_id: impl Into<String>,
        artifact: &VerifiedArtifact,
        grants: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> BrowserAdmissionResult {
        self.prepare(
            BrowserAdmissionRequest::new(window_id, artifact, grants),
            false,
        )
    }

    /// Prepare a new frame for a persistent instance whose UI window ID may change.
    pub fn prepare_instance(
        &mut self,
        window_id: impl Into<String>,
        instance_id: impl Into<String>,
        artifact: &VerifiedArtifact,
        grants: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> BrowserAdmissionResult {
        let mut request = BrowserAdmissionRequest::new(window_id, artifact, grants);
        request.instance_id = instance_id.into();
        self.prepare(request, false)
    }

    fn validate_slot(
        &mut self,
        request: &BrowserAdmissionRequest<'_>,
        identity: &OriginIdentity,
    ) -> Result<(), ShellError> {
        if !self.check_runtime() {
            return Err(ShellError::Unavailable);
        }
        if request.window_id.is_empty() || request.instance_id.is_empty() {
            return Err(ShellError::MissingSlot);
        }
        if self.registry.get_frame_id(&request.window_id).is_some()
            || self.registry.frames.values().any(|frame| {
                frame.instance_id == request.instance_id && frame.identity == *identity
            })
        {
            return Err(ShellError::SlotOccupied);
        }
        if self.runtime.is_blocked(&identity.identity()) {
            return Err(ShellError::Blocked);
        }
        Ok(())
    }

    fn prepare(
        &mut self,
        request: BrowserAdmissionRequest<'_>,
        require_approval: bool,
    ) -> BrowserAdmissionResult {
        let identity = OriginIdentity::from(request.artifact);
        self.validate_slot(&request, &identity)?;
        let mut environment = resolve_shell_environment(
            &self.options.capabilities,
            &self.runtime.list_services(),
            &identity,
            &request.available,
        );
        let manifest = request.artifact.manifest();
        let direct = !request.remote_sources.is_empty();
        let mut omitted_optional = Vec::new();
        if direct {
            if manifest.requires.iter().any(|name| name == "resource") {
                return Err(ShellError::Incompatible);
            }
            if manifest.optional.iter().any(|name| name == "resource") {
                omitted_optional.push(BrowserAdmissionOmission::DirectNetworkExcludesResource);
            }
            environment.capabilities.domains.retain(|d| d != "resource");
            environment.services.retain(|d| d != "resource");
        }
        let missing: Vec<_> = manifest
            .requires
            .iter()
            .filter(|domain| !environment.capabilities.supports(domain))
            .cloned()
            .collect();
        if !missing.is_empty() {
            return Err(ShellError::MissingRequirements(missing));
        }
        let admission = if self.runtime.has_permissions() {
            validate_napplet_markup(request.artifact)?;
            Some(self.approve(&request, &identity, &mut environment)?)
        } else if require_approval || direct {
            return Err(ShellError::AdmissionUnavailable);
        } else {
            None
        };
        let mode = if direct {
            BrowserLaunchMode::DirectNetwork
        } else if environment.capabilities.supports("resource") {
            BrowserLaunchMode::MediatedResource
        } else {
            BrowserLaunchMode::Isolated
        };
        let projected = prepare_napplet_srcdoc_with_options(
            request.artifact,
            &environment.capabilities.domains,
            &request.remote_sources,
            &self.options.compat,
        );
        let srcdoc = projected
            .inspect_err(|_| self.cancel_admission(&request.window_id, admission.as_ref()))?;
        let frame_id = self.registry.insert(Frame {
            window_id: request.window_id,
            instance_id: request.instance_id,
            identity,
            environment: environment.clone(),
            phase: Phase::Prepared(admission),
            init_sent: false,
            deferred: Default::default(),
        });
        Ok(PreparedNapplet {
            frame_id,
            srcdoc,
            environment,
            mode,
            omitted_optional,
        })
    }

    fn approve(
        &mut self,
        request: &BrowserAdmissionRequest<'_>,
        identity: &OriginIdentity,
        environment: &mut ShellEnvironment,
    ) -> Result<PermissionAdmission, ShellError> {
        // NAP-SHELL only reports the authenticated environment. Readiness
        // itself grants no authority and must never require a prompt.
        let manifest = request.artifact.manifest();
        let without_shell =
            |names: &[String]| names.iter().filter(|d| *d != "shell").cloned().collect();
        let requirements = PermissionAdmissionRequest {
            available: without_shell(&environment.capabilities.domains),
            required: without_shell(&manifest.requires),
            optional: without_shell(&manifest.optional),
            launch_requirements: classify_browser_remote_sources(&request.remote_sources)?,
        };
        let admission = self
            .runtime
            .prepare_admission(
                &request.window_id,
                &identity.identity(),
                identity.principal(),
                &requirements,
            )
            .ok_or(ShellError::AdmissionUnavailable)?;
        if !admission.is_admitted() {
            self.runtime
                .cancel_admission(&request.window_id, &admission);
            return Err(ShellError::Admission {
                status: admission.status,
                denied_required: admission.denied_required,
            });
        }
        let mut allowed = admission.domains.clone();
        allowed.push("shell".into());
        environment.restrict(&allowed);
        Ok(admission)
    }
}
