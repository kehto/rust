use super::resource_authorization::ResourceFetchInit;
use kehto_runtime::ApprovalSignal;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{self, Read};
use std::sync::Arc;
use thiserror::Error;

/// One request URL. Caller-supplied identity and network hints are never forwarded.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResourceBytesRequest {
    /// Exact URL for authorization and cache lookup.
    pub url: String,
}

/// Resource scheme disclosed by a host.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResourceSchemeInfo {
    /// Lowercase scheme name without the colon.
    pub scheme: String,
    /// Advisory availability for the current host policy.
    pub enabled: bool,
}

/// Advisory information. Fetching does not depend on a prior info call.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceInfo {
    /// Schemes the host chooses to disclose.
    pub schemes: Vec<ResourceSchemeInfo>,
    /// Maximum decoded response size per URL. Defaults to 10 MiB.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<usize>,
    /// Maximum bulk URLs. Defaults to 100.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_urls: Option<usize>,
}

/// Cache scope derived exclusively from an authenticated session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResourceIdentity {
    /// Verified manifest coordinate or signed event ID.
    pub manifest_key: String,
    /// Digest of the verified artifact before injection.
    pub artifact_hash: String,
}

/// Context supplied to the host before resolution.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResourceInfoContext {
    /// Authenticated endpoint, scoped to this service registration.
    pub window_id: String,
    /// Missing on standalone or development endpoints. Do not share caches in that case.
    pub identity: Option<ResourceIdentity>,
}

/// A closed NAP-RESOURCE error code.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ResourceErrorCode {
    /// Invalid URL or request.
    InvalidRequest,
    /// No resource at the specified address.
    NotFound,
    /// Host policy refused the URL or one of its network destinations.
    BlockedByPolicy,
    /// A time budget expired.
    Timeout,
    /// A decoded-byte or URL-count limit was exceeded.
    TooLarge,
    /// The resolver cannot use this scheme.
    UnsupportedScheme,
    /// Hash verification, decoding or isolated rasterization failed.
    DecodeFailed,
    /// Transport or approval facility failure.
    NetworkError,
    /// Per-source budget exhausted.
    QuotaExceeded,
}

/// A classified resolver error. Only include messages safe for the applet to see.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
#[error("{message}")]
pub struct ResourceServiceError {
    /// Stable error for programmatic handling.
    pub code: ResourceErrorCode,
    /// Public diagnostic. Never include resolver secrets or backing-store details.
    pub message: String,
}

impl ResourceServiceError {
    /// Attach a public diagnostic to a protocol error code.
    pub fn new(code: ResourceErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// Resolver output after the host has applied MIME and resource policy.
#[derive(Clone, Debug)]
pub struct ResourceResponse {
    pub(super) bytes: Vec<u8>,
    pub(super) mime: String,
    pub(super) original_digest: Option<[u8; 32]>,
}

fn media_type(mime: &str) -> String {
    let mime = mime
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if mime.is_empty() {
        "application/octet-stream".into()
    } else {
        mime
    }
}

impl ResourceResponse {
    /// Return complete, policy-approved bytes with a MIME type obtained by
    /// sniffing the contents. Never use an upstream header here.
    pub fn classified(bytes: impl Into<Vec<u8>>, mime: &str) -> Self {
        Self {
            bytes: bytes.into(),
            mime: media_type(mime),
            original_digest: None,
        }
    }

    /// Supply a PNG or WebP from an isolated SVG rasterizer. Blossom verifies
    /// the digest of the original bytes before the transformed bytes leave Rust.
    pub fn rasterized(original: &[u8], raster: Vec<u8>) -> Result<Self, ResourceServiceError> {
        let mime = if raster.starts_with(b"\x89PNG\r\n\x1a\n") {
            "image/png"
        } else if raster.starts_with(b"RIFF") && raster.get(8..12) == Some(b"WEBP") {
            "image/webp"
        } else {
            return Err(ResourceServiceError::new(
                ResourceErrorCode::DecodeFailed,
                "invalid SVG raster",
            ));
        };
        Ok(Self {
            bytes: raster,
            mime: mime.into(),
            original_digest: Some(Sha256::digest(original).into()),
        })
    }
}

/// Host-only stream for playback. The wire exposes only complete resources.
pub struct ResourceStream {
    /// MIME sniffed by the host.
    pub mime: String,
    reader: Box<dyn Read + Send>,
    signal: ApprovalSignal,
    authorization: Option<ResourceFetchInit>,
}

impl ResourceStream {
    /// Pair an approved stream with the caller's playback lifetime.
    pub fn new(
        mime: impl Into<String>,
        reader: impl Read + Send + 'static,
        signal: ApprovalSignal,
    ) -> Self {
        Self {
            mime: mime.into(),
            reader: Box::new(reader),
            signal,
            authorization: None,
        }
    }

    pub(super) fn with_authorization(mut self, init: ResourceFetchInit) -> Self {
        self.authorization = Some(init);
        self
    }

    fn cancelled(&self) -> bool {
        self.signal.aborted()
            || self
                .authorization
                .as_ref()
                .is_some_and(ResourceFetchInit::cancelled)
    }
}

impl Read for ResourceStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancelled() {
            return Err(io::Error::other("playback cancelled"));
        }
        let n = self.reader.read(buf)?;
        if self.cancelled() {
            buf[..n].fill(0);
            return Err(io::Error::other("playback cancelled"));
        }
        Ok(n)
    }
}

/// Dynamic or static resource policy disclosure.
#[derive(Clone)]
pub enum ResourceInfoProvider {
    /// One policy snapshot for all sessions.
    Static(ResourceInfo),
    /// Resolve disclosure using the authenticated session.
    Dynamic(Arc<ResourceInfoResolver>),
}

/// Return advisory limits and schemes for one caller.
pub type ResourceInfoResolver =
    dyn Fn(&ResourceInfoContext) -> Result<ResourceInfo, ResourceServiceError> + Send + Sync;
/// Runtime-supplied resolver. It must enforce scheme, MIME, size and timing
/// policy, verify Hashtree references locally, and call
/// [`super::AuthorizeNetwork::authorize_network`] before every real connection.
pub type ResourceResolver = dyn Fn(&str, &mut ResourceFetchInit) -> Result<ResourceResponse, ResourceServiceError>
    + Send
    + Sync;
/// Host-only playback resolver subject to the same network protections.
pub type ResourceStreamResolver = dyn Fn(&str, &mut ResourceFetchInit) -> Result<ResourceStream, ResourceServiceError>
    + Send
    + Sync;
/// A resolver task accepted by a shell-provided executor.
pub type ResourceTask = Box<dyn FnOnce() + Send>;

/// Options for [`super::create_resource_service`]. A host resolver is required.
pub struct ResourceServiceOptions {
    /// Fetch and classify complete bytes under current host policy.
    pub fetch: Arc<ResourceResolver>,
    /// Optional host playback support.
    pub stream: Option<Arc<ResourceStreamResolver>>,
    /// Optional disclosure. Defaults to no advertised schemes.
    pub resource_info: ResourceInfoProvider,
    /// Optional task scheduler. Use this for blocking I/O to keep cancellation
    /// responsive. The host calls `drain_messages` to collect completed work.
    pub executor: Option<Box<dyn FnMut(ResourceTask) + Send>>,
    /// Per-window ceiling for outstanding tasks.
    pub max_in_flight: usize,
}

impl ResourceServiceOptions {
    /// Resolve on the calling thread, with no network implementations or
    /// frameworks selected. Supply `executor` to offload slower adapters.
    pub fn new(
        fetch: impl Fn(&str, &mut ResourceFetchInit) -> Result<ResourceResponse, ResourceServiceError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            fetch: Arc::new(fetch),
            stream: None,
            resource_info: ResourceInfoProvider::Static(ResourceInfo::default()),
            executor: None,
            max_in_flight: 10,
        }
    }
}
