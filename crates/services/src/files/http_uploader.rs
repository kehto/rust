//! NIP-96 and Blossom with injected signing and transport.

use super::http_upload_response::confirmed_upload;
use super::upload::destination;
use super::upload_types::*;
use crate::LegacyWarning;
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use kehto_runtime::ApprovalSignal;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

const LEGACY_HEX: &str = "[FW-UPLOAD-NIP96-HEX-001] Switch to Nip96PayloadEncoding::Base64 when the server supports NIP-96 payload encoding. Warning once per HTTP uploader.";

/// Ordered host-controlled server URLs. The first is primary.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RailServerConfig {
    /// NIP-96 API URLs or Blossom base URLs, depending on the rail.
    pub servers: Vec<String>,
}

/// Endpoints selected by the shell before registering an upload service.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HttpUploaderRails {
    /// NIP-96 API endpoints for POST.
    pub nip96: Option<RailServerConfig>,
    /// Blossom servers for PUT /upload.
    pub blossom: Option<RailServerConfig>,
}

/// [NIP-96](https://github.com/nostr-protocol/nips/blob/master/96.md#auth)
/// specifies the optional payload tag over the original file bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Nip96PayloadEncoding {
    /// Standard base64 of the SHA-256 digest.
    #[default]
    Base64,
    /// Compatibility with web deployments that require a hex file digest.
    Hex,
    /// Leave out the optional tag.
    Omit,
}

/// A single authenticated request to exactly one approved URL.
///
/// The transport must disable redirects, limit response bytes, observe
/// cancellation, and avoid logging the authorization header or file bytes.
pub struct HttpUploadRequest {
    /// Exact destination presented to the host before signing.
    pub url: String,
    /// POST for NIP-96, PUT for Blossom.
    pub method: &'static str,
    /// Authorization and any required Content-Type.
    pub headers: BTreeMap<String, String>,
    /// Multipart form or raw file bytes.
    pub body: Vec<u8>,
    /// Cancel I/O when this signal aborts.
    pub signal: ApprovalSignal,
}

/// JSON response from a transport with automatic redirects disabled.
pub struct HttpUploadResponse {
    /// HTTP status code.
    pub status: u16,
    /// Actual endpoint as reported by the HTTP client.
    pub url: String,
    /// True for redirects, including opaque redirects.
    pub redirected: bool,
    /// Parsed JSON, or null if an unsuccessful HTTP response had no body.
    pub body: Value,
}

impl HttpUploadResponse {
    /// Build a response from the actual URL and bounded, parsed body.
    pub fn new(url: impl Into<String>, status: u16, body: Value) -> Self {
        Self {
            url: url.into(),
            status,
            redirected: false,
            body,
        }
    }
}

/// Shell signer. Return a signed Nostr event retaining the supplied template.
pub type SignEvent = dyn Fn(&Value) -> Result<Value, String> + Send + Sync;

/// One HTTP call. Transport errors are private to the host.
pub type HttpUploadTransport =
    dyn Fn(HttpUploadRequest) -> Result<HttpUploadResponse, String> + Send + Sync;

/// One approved HTTP upload, ready to run on a host worker.
pub type HttpUploadTask = Box<dyn FnOnce() + Send>;

/// Submit work to the host's executor. Either run the task exactly once or
/// reject it. A rejected task must be dropped without execution.
pub type HttpUploadExecutor = dyn Fn(HttpUploadTask) -> Result<(), String> + Send + Sync;

/// A signer and a transport are required. No webview or network runtime is assumed.
pub struct HttpUploaderOptions {
    /// Shell-configured endpoints.
    pub rails: HttpUploaderRails,
    /// When absent, prefer configured NIP-96 then Blossom.
    pub default_rail: Option<UploadRail>,
    /// Public key bound into a shared permission prompt. Required in that mode.
    pub signing_pubkey: Option<String>,
    /// Sign a kind 27235 or 24242 event without exposing keys.
    pub sign_event: Arc<SignEvent>,
    /// The HTTP client must disable redirects.
    pub fetch: Arc<HttpUploadTransport>,
    /// Optional worker dispatch for signing and transport. When configured,
    /// the first result is uploading. Poll the runtime for progress and the
    /// terminal status. Use a thread-safe signer and transport.
    pub executor: Option<Arc<HttpUploadExecutor>>,
    /// Unix seconds for authorization timestamps.
    pub now: Arc<dyn Fn() -> u64 + Send + Sync>,
    /// NIP-96 payload representation.
    pub nip96_payload: Nip96PayloadEncoding,
}

impl HttpUploaderOptions {
    /// Select protocol defaults and the system clock.
    pub fn new(
        rails: HttpUploaderRails,
        sign_event: impl Fn(&Value) -> Result<Value, String> + Send + Sync + 'static,
        fetch: impl Fn(HttpUploadRequest) -> Result<HttpUploadResponse, String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            rails,
            default_rail: None,
            signing_pubkey: None,
            sign_event: Arc::new(sign_event),
            fetch: Arc::new(fetch),
            executor: None,
            now: Arc::new(|| UNIX_EPOCH.elapsed().unwrap_or_default().as_secs()),
            nip96_payload: Nip96PayloadEncoding::default(),
        }
    }
}

struct ActiveUpload {
    pending: Arc<Mutex<BTreeMap<String, ApprovalSignal>>>,
    id: String,
}

impl Drop for ActiveUpload {
    fn drop(&mut self) {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.id);
    }
}

/// Concrete HTTP backend. Clones share cancellation handles and warning limits.
#[derive(Clone)]
pub struct HttpUploader {
    options: Arc<HttpUploaderOptions>,
    pending: Arc<Mutex<BTreeMap<String, ApprovalSignal>>>,
    warning: Arc<Mutex<LegacyWarning>>,
}

/// Create a two-rail uploader. Connect the host signer and an HTTP client
/// configured to stop at the first response.
///
/// ~~~
/// use kehto_services::{HttpUploaderOptions,HttpUploaderRails,RailServerConfig,
///     create_http_uploader, HttpUploadTransport, SignEvent};
/// use std::sync::Arc;
/// fn backend(signer: Arc<SignEvent>, http: Arc<HttpUploadTransport>) -> impl kehto_services::Uploader {
///     let rails = HttpUploaderRails {
///         blossom:Some(RailServerConfig{servers:vec!["https://blob.example".into()]}),
///         ..Default::default()
///     };
///     create_http_uploader(HttpUploaderOptions::new(
///         rails, move |event| signer(event), move |request| http(request)
///     ))
/// }
/// ~~~
pub fn create_http_uploader(options: HttpUploaderOptions) -> HttpUploader {
    HttpUploader {
        options: Arc::new(options),
        pending: Arc::default(),
        warning: Arc::new(Mutex::new(LegacyWarning::new())),
    }
}

impl HttpUploader {
    /// Redirect the legacy NIP-96 payload warning to the shell.
    pub fn with_warning_sink(mut self, sink: impl FnMut(&str) + Send + 'static) -> Self {
        self.warning = Arc::new(Mutex::new(LegacyWarning::new().with_sink(sink)));
        self
    }

    fn rail<'a>(&'a self, request: &'a UploadRequest) -> &'a str {
        let options = &self.options;
        let rails = &options.rails;
        request
            .rail
            .as_deref()
            .or(options.default_rail.as_deref())
            .unwrap_or_else(|| {
                if rails
                    .nip96
                    .as_ref()
                    .is_some_and(|cfg| !cfg.servers.is_empty())
                {
                    "nip96"
                } else if rails
                    .blossom
                    .as_ref()
                    .is_some_and(|cfg| !cfg.servers.is_empty())
                {
                    "blossom"
                } else {
                    "unknown"
                }
            })
    }

    fn plan(&self, request: &UploadRequest) -> Result<UploadExecutionPlan, String> {
        let rail = self.rail(request);
        let config = match rail {
            "blossom" => self.options.rails.blossom.as_ref(),
            "nip96" => self.options.rails.nip96.as_ref(),
            _ => return Err("unsupported rail".into()),
        };
        let server = config
            .and_then(|cfg| cfg.servers.first())
            .filter(|s| !s.is_empty())
            .ok_or("no server configured")?;
        let url = destination(server).ok_or("invalid upload server")?;
        let endpoint = if rail == "blossom" {
            if url.query().is_some() {
                return Err("invalid upload server".into());
            }
            format!("{}/upload", url.as_str().trim_end_matches('/'))
        } else {
            url.to_string()
        };
        let host = self.clone();
        let selected = rail.to_string();
        Ok(UploadExecutionPlan {
            rail: selected.clone(),
            destination: endpoint.clone(),
            signing_pubkey: self.options.signing_pubkey.clone(),
            execute: Box::new(move |request, ctx| Ok(host.start(selected, endpoint, request, ctx))),
        })
    }

    fn start(
        &self,
        rail: String,
        endpoint: String,
        request: &UploadRequest,
        ctx: &UploaderContext,
    ) -> UploadResult {
        {
            let mut pending = self
                .pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if pending.contains_key(&ctx.upload_id) {
                return failure(ctx, &rail, "upload id unavailable".into());
            }
            pending.insert(ctx.upload_id.clone(), ctx.signal.clone());
        }
        // Register before scheduling, so cancellation covers queued tasks too.
        let lease = ActiveUpload {
            pending: self.pending.clone(),
            id: ctx.upload_id.clone(),
        };
        let Some(dispatch) = self.options.executor.as_ref() else {
            return self.run(&rail, &endpoint, request, ctx);
        };
        let mut initial = UploadResult::new(&rail, UploadState::Uploading);
        initial.upload_id.clone_from(&ctx.upload_id);
        let host = self.clone();
        let file = request.clone();
        let context = ctx.clone();
        let task = Box::new(move || {
            let _lease = lease;
            if !context.signal.aborted() {
                let mut status = UploadStatus::new(host.run(&rail, &endpoint, &file, &context));
                status.updated_at = (host.options.now)().saturating_mul(1000);
                context.on_status(status);
            }
        });
        if dispatch(task).is_err() {
            ctx.signal.cancel();
            return failure(ctx, &initial.rail, "upload dispatch unavailable".into());
        }
        initial
    }

    fn run(
        &self,
        rail: &str,
        endpoint: &str,
        request: &UploadRequest,
        ctx: &UploaderContext,
    ) -> UploadResult {
        let digest = Sha256::digest(&request.data);
        let hash = hex::encode(digest);
        let response = self.send(rail, endpoint, request, ctx, &digest, &hash);
        let mut result = if ctx.signal.aborted() {
            let mut result = UploadResult::new(rail, UploadState::Cancelled);
            result.error = Some("user cancelled".into());
            result
        } else {
            response.unwrap_or_else(|error| failure(ctx, rail, error))
        };
        result.sha256.get_or_insert(hash);
        result.upload_id.clone_from(&ctx.upload_id);
        result
    }

    fn send(
        &self,
        rail: &str,
        endpoint: &str,
        request: &UploadRequest,
        ctx: &UploaderContext,
        digest: &[u8],
        hash: &str,
    ) -> Result<UploadResult, String> {
        ctx.signal.check().map_err(|_| "user cancelled")?;
        let now = (self.options.now)();
        let mime = request.mime_type.as_deref();
        if mime.is_some_and(|m| !m.is_ascii() || m.chars().any(char::is_control)) {
            return Err("unsupported media type".into());
        }
        let name = request.filename.as_deref().unwrap_or("file");
        let nip96 = rail == "nip96";
        let template = if nip96 {
            let mut tags = vec![json!(["u", endpoint]), json!(["method", "POST"])];
            match self.options.nip96_payload {
                Nip96PayloadEncoding::Base64 => {
                    tags.push(json!(["payload", STANDARD.encode(digest)]))
                }
                Nip96PayloadEncoding::Hex => {
                    self.warning
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .warn_once(LEGACY_HEX);
                    tags.push(json!(["payload", hash]));
                }
                Nip96PayloadEncoding::Omit => {}
            }
            json!({"kind":27235,"created_at":now,"content":"","tags":tags})
        } else {
            json!({"kind":24242,"created_at":now,"content":format!("Upload {name}"),
                "tags":[["t","upload"],["x",hash],["expiration",now.saturating_add(3600).to_string()]]})
        };
        let event =
            (self.options.sign_event)(&template).map_err(|_| "upload authorization failed")?;
        ctx.signal.check().map_err(|_| "user cancelled")?;
        if self
            .options
            .signing_pubkey
            .as_ref()
            .is_some_and(|key| event["pubkey"] != *key)
        {
            return Err("upload signing identity changed".into());
        }
        if ["kind", "content", "created_at", "tags"]
            .iter()
            .any(|key| event[key] != template[key])
        {
            return Err("upload authorization changed".into());
        }
        // Forward only Nostr event fields even if a signer returned extra data.
        let event: nostr::event::Event =
            serde_json::from_value(event).map_err(|_| "invalid upload authorization")?;
        event.verify().map_err(|_| "invalid upload authorization")?;
        let encoding = if nip96 { STANDARD } else { URL_SAFE_NO_PAD };
        let authorization = format!("Nostr {}", encoding.encode(event.as_json()));
        let mut headers = BTreeMap::from([("Authorization".to_string(), authorization)]);
        let (method, body) = if nip96 {
            let boundary = format!("kehto-{}", uuid::Uuid::new_v4().simple());
            headers.insert(
                "Content-Type".into(),
                format!("multipart/form-data; boundary={boundary}"),
            );
            ("POST", multipart(request, &boundary, name))
        } else {
            if let Some(media_type) = mime {
                headers.insert("Content-Type".into(), media_type.into());
            }
            ("PUT", request.data.clone())
        };
        let mut status = UploadStatus::new(UploadResult::new(rail, UploadState::Uploading));
        status.result.upload_id.clone_from(&ctx.upload_id);
        status.bytes_total = Some(request.data.len() as u64);
        status.updated_at = (self.options.now)().saturating_mul(1000);
        ctx.on_status(status);
        ctx.signal.check().map_err(|_| "user cancelled")?;
        let response = (self.options.fetch)(HttpUploadRequest {
            url: endpoint.into(),
            method,
            headers,
            body,
            signal: ctx.signal.clone(),
        })
        .map_err(|_| "upload failed")?;
        confirmed_upload(rail, endpoint, response, request, hash)
    }
}

impl Uploader for HttpUploader {
    fn plan_upload(
        &mut self,
        request: &UploadRequest,
        _ctx: &UploaderContext,
    ) -> Result<Option<UploadExecutionPlan>, String> {
        self.plan(request).map(Some)
    }

    fn upload(
        &mut self,
        request: &UploadRequest,
        ctx: &mut UploaderContext,
    ) -> Result<UploadResult, String> {
        match self.plan(request) {
            Ok(plan) => (plan.execute)(request, ctx),
            Err(error) => Ok(failure(ctx, self.rail(request), error)),
        }
    }

    fn cancel(&mut self, id: &str) {
        if let Some(signal) = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(id)
        {
            signal.cancel();
        }
    }
}

fn failure(ctx: &UploaderContext, rail: &str, error: String) -> UploadResult {
    let mut result = UploadResult::new(rail, UploadState::Failed);
    result.error = Some(error);
    result.upload_id.clone_from(&ctx.upload_id);
    result
}

fn multipart(request: &UploadRequest, boundary: &str, filename: &str) -> Vec<u8> {
    let filename = filename
        .replace('\r', "%0D")
        .replace('\n', "%0A")
        .replace('"', "%22")
        .replace('\\', "%5C");
    let mime = request
        .mime_type
        .as_deref()
        .unwrap_or("application/octet-stream");
    let mut body=format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: {mime}\r\n\r\n").into_bytes();
    body.extend_from_slice(&request.data);
    for (field, value) in [
        ("caption", request.caption.as_deref()),
        ("content_type", request.mime_type.as_deref()),
        (
            "no_transform",
            request
                .no_transform
                .filter(|enabled| *enabled)
                .map(|_| "true"),
        ),
    ] {
        if let Some(value) = value {
            body.extend_from_slice(format!("\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"\r\n\r\n{value}").as_bytes());
        }
    }
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}
