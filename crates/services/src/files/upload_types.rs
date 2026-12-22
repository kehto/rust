use kehto_runtime::ApprovalSignal;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

pub(super) const MAX_UPLOAD_BYTES: usize = 100 * 1024 * 1024;

/// Host-selected rail name. Other adapters can introduce additional rails.
pub type UploadRail = String;

/// File metadata tag in NIP-94 form.
pub type NostrTag = Vec<String>;

/// Upload lifecycle reported to the requesting window.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UploadState {
    /// Accepted and waiting for execution.
    Pending,
    /// Bytes are being transferred.
    Uploading,
    /// Server confirmed storage.
    Complete,
    /// Backend could not complete the upload.
    Failed,
    /// User or host stopped an accepted operation.
    Cancelled,
}

impl UploadState {
    pub(super) fn terminal(self) -> bool {
        matches!(self, Self::Complete | Self::Failed | Self::Cancelled)
    }
}

/// Pixel dimensions of uploaded media.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct UploadDimensions {
    /// Width in pixels.
    pub width: u64,
    /// Height in pixels.
    pub height: u64,
}

/// An owned snapshot of applet-supplied upload intent.
///
/// The trusted web adapter converts structured-cloned Blob and ArrayBuffer
/// values to an array of bytes for native IPC. There is no base64 upload path.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadRequest {
    /// Optional preference. The host chooses the actual endpoint.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rail: Option<UploadRail>,
    /// Original bytes.
    pub data: Vec<u8>,
    /// Advisory media type.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// Suggested file name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    /// Optional alternative text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Request that the storage provider preserve the original bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub no_transform: Option<bool>,
    /// Host-defined metadata. This cannot select a server or supply credentials.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Map<String, Value>>,
}

/// Initial result or data carried by a status notification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadResult {
    /// Whether the upload succeeded or is still progressing.
    pub ok: bool,
    /// Assigned by the service, scoped to the requesting window.
    pub upload_id: String,
    /// Current state.
    pub status: UploadState,
    /// Host-selected storage protocol.
    pub rail: UploadRail,
    /// Confirmed public location.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Alternate download URLs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_urls: Option<Vec<String>>,
    /// SHA-256 of stored bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// SHA-256 of original bytes before any server transforms.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_sha256: Option<String>,
    /// Stored length in bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// Media type of stored bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// Media geometry.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dimensions: Option<UploadDimensions>,
    /// Optional preview.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blurhash: Option<String>,
    /// Ready-to-attach file metadata.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nip94: Option<Vec<NostrTag>>,
    /// Safe public failure reason.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl UploadResult {
    /// Start a result for the chosen rail. The service fills the upload ID.
    pub fn new(rail: impl Into<String>, status: UploadState) -> Self {
        Self {
            ok: !matches!(status, UploadState::Failed | UploadState::Cancelled),
            upload_id: String::new(),
            status,
            rail: rail.into(),
            url: None,
            fallback_urls: None,
            sha256: None,
            original_sha256: None,
            size: None,
            mime_type: None,
            dimensions: None,
            blurhash: None,
            nip94: None,
            error: None,
        }
    }

    /// Build a success for bytes whose storage has been confirmed.
    pub fn complete(rail: impl Into<String>, url: impl Into<String>, stored: &[u8]) -> Self {
        Self {
            url: Some(url.into()),
            sha256: Some(hex::encode(Sha256::digest(stored))),
            size: Some(stored.len() as u64),
            ..Self::new(rail, UploadState::Complete)
        }
    }
}

/// The latest upload result plus progress and timestamp.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadStatus {
    /// Current state and file metadata.
    #[serde(flatten)]
    pub result: UploadResult,
    /// Bytes already sent to storage.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes_sent: Option<u64>,
    /// Expected upload length.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes_total: Option<u64>,
    /// Timestamp in Unix milliseconds. Zero asks the service to supply the time.
    pub updated_at: u64,
}

impl UploadStatus {
    /// Create a status snapshot, with no transfer counters.
    pub fn new(result: UploadResult) -> Self {
        Self {
            result,
            bytes_sent: None,
            bytes_total: None,
            updated_at: 0,
        }
    }
}

/// Information disclosed for a supported upload rail.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct UploadRailInfo {
    /// Rail identifier.
    pub rail: UploadRail,
    /// Current availability.
    pub enabled: bool,
    /// Supported locator types.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub returns: Option<Vec<String>>,
}

/// Optional advisory information. The actual upload still passes through policy.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadInfo {
    /// The rails the runtime chooses to disclose.
    pub rails: Vec<UploadRailInfo>,
    /// Disclosed decoded-byte limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<usize>,
    /// Disclosed MIME types.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_types: Option<Vec<String>>,
}

/// Information available to an upload policy disclosure callback.
pub struct UploadInfoContext<'a> {
    /// Window bound by the runtime.
    pub window_id: &'a str,
}

/// Resolve an advisory policy for an authenticated source.
pub type UploadInfoResolver = dyn Fn(UploadInfoContext<'_>) -> Result<UploadInfo, String> + Send;

/// Static or per-session disclosure.
pub enum UploadInfoProvider {
    /// A fixed snapshot shared by all windows.
    Static(UploadInfo),
    /// A host callback for this source.
    Dynamic(Box<UploadInfoResolver>),
}

/// Runtime-controlled context passed to the uploader.
#[derive(Clone)]
pub struct UploaderContext {
    /// Service-issued upload ID.
    pub upload_id: String,
    /// Authenticated requester.
    pub window_id: String,
    /// Observe cancellation before signing, network access and publication.
    pub signal: ApprovalSignal,
    pub(super) progress: Arc<dyn Fn(UploadStatus) + Send + Sync>,
}

impl UploaderContext {
    /// Use a backend directly with caller-owned progress delivery.
    pub fn new(
        upload_id: impl Into<String>,
        window_id: impl Into<String>,
        progress: impl Fn(UploadStatus) + Send + Sync + 'static,
    ) -> Self {
        Self {
            upload_id: upload_id.into(),
            window_id: window_id.into(),
            signal: ApprovalSignal::default(),
            progress: Arc::new(progress),
        }
    }

    /// Queue a progress update. Clones cease delivering when the window retires.
    pub fn on_status(&self, status: UploadStatus) {
        if !self.signal.aborted() {
            (self.progress)(status);
        }
    }
}

/// Execute a selected upload after approval.
pub type UploadExecution =
    dyn FnOnce(&UploadRequest, &mut UploaderContext) -> Result<UploadResult, String> + Send;

/// Immutable choice of destination and signing principal. Planning must not
/// sign, contact a server, open native UI or transmit file data.
pub struct UploadExecutionPlan {
    /// Actual selected storage rail.
    pub rail: UploadRail,
    /// Exact upload endpoint.
    pub destination: String,
    /// Host-attested public signing key.
    pub signing_pubkey: Option<String>,
    /// Consume the selection once, under the approved lifetime.
    pub execute: Box<UploadExecution>,
}

/// A host-owned storage backend. Return only safe applet-facing error strings.
pub trait Uploader: Send {
    /// Plan exact authority before any side effect. A permission-enabled host
    /// rejects backends that return no plan.
    fn plan_upload(
        &mut self,
        _request: &UploadRequest,
        _ctx: &UploaderContext,
    ) -> Result<Option<UploadExecutionPlan>, String> {
        Ok(None)
    }

    /// Handle a host-authorized request. The backend enforces account policy,
    /// obtains any consent and reports integrity metadata for confirmed bytes.
    fn upload(
        &mut self,
        request: &UploadRequest,
        ctx: &mut UploaderContext,
    ) -> Result<UploadResult, String>;

    /// Stop backend activity for one service-generated identifier.
    fn cancel(&mut self, _upload_id: &str) {}
}

/// Per-window upload admission hook. Check actual bytes when applying MIME policy.
pub type UploadPolicy = dyn FnMut(&str, &UploadRequest) -> Result<(), String> + Send;

/// Options for [`super::create_upload_service`].
pub struct UploadServiceOptions {
    /// Host-selected storage adapter.
    pub uploader: Box<dyn Uploader>,
    /// Optional policy discovery for the applet.
    pub upload_info: UploadInfoProvider,
    /// Bound decoded bytes before allocating the snapshot. Capped at 100 MiB.
    pub max_bytes: usize,
    /// Host-specific egress limits and media checks before planning an upload.
    pub policy: Option<Box<UploadPolicy>>,
    /// Generate a distinct identifier for every accepted request.
    pub generate_id: Box<dyn FnMut() -> String + Send>,
    /// Unix milliseconds for status updates.
    pub now: Box<dyn Fn() -> u64 + Send>,
}

impl UploadServiceOptions {
    /// Start with a UUID v4 generator and a system clock. By default the
    /// service discloses no rails and the backend owns per-window policy.
    pub fn new(uploader: impl Uploader + 'static) -> Self {
        Self {
            uploader: Box::new(uploader),
            upload_info: UploadInfoProvider::Static(UploadInfo::default()),
            max_bytes: MAX_UPLOAD_BYTES,
            policy: None,
            generate_id: Box::new(|| uuid::Uuid::new_v4().to_string()),
            now: Box::new(|| UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as u64),
        }
    }
}
