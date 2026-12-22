use super::upload_types::*;
use crate::{LegacyWarning, approval_failure, permissions_enabled};
use kehto_firewall::{PermissionCategory, PermissionRequirement, PermissionScope};
use kehto_runtime::{ApprovalSignal, ServiceDescriptor, ServiceHandler, ServiceRuntimeContext};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use url::Url;

const LEGACY: &str = "[FW-UPLOAD-LEGACY-001] Configure RuntimeAdapter.permissions and Uploader::plan_upload. Host-only uploads are deprecated. Warning once per service instance.";
const MAX_REQUESTS: usize = 4096;
const MAX_PROGRESS: usize = 64;
const INVALID_RESULT: &str = "server returned invalid upload result";

pub(super) fn destination(value: &str) -> Option<Url> {
    let url = Url::parse(value).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && url.as_str().len() <= 2048)
        .then_some(url)
}

pub(super) fn valid_hash(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

struct Integrity {
    original: String,
    length: u64,
    preserve: bool,
}

impl Integrity {
    fn valid(&self, result: &UploadResult) -> bool {
        if result.rail.is_empty()
            || result
                .url
                .iter()
                .chain(result.fallback_urls.iter().flatten())
                .any(|url| destination(url).is_none())
            || result.nip94.iter().flatten().any(|tag| {
                matches!(tag.first().map(String::as_str), Some("url" | "fallback"))
                    && tag.get(1).and_then(|url| destination(url)).is_none()
            })
        {
            return false;
        }
        if result.status != UploadState::Complete {
            return true;
        }
        let Some(stored) = result.sha256.as_deref().filter(|digest| valid_hash(digest)) else {
            return false;
        };
        let transformed = !stored.eq_ignore_ascii_case(&self.original);
        result.ok
            && result.url.is_some()
            && (!transformed || (!self.preserve && result.original_sha256.is_some()))
            && (transformed || result.size.is_none_or(|size| size == self.length))
            && result
                .original_sha256
                .as_ref()
                .is_none_or(|value| value.eq_ignore_ascii_case(&self.original))
    }
}

fn valid_request(value: &Value, max: usize) -> Option<UploadRequest> {
    if value["data"].as_array()?.len() > max.min(MAX_UPLOAD_BYTES) {
        return None;
    }
    for (field, limit) in [
        ("rail", 128),
        ("mimeType", 256),
        ("filename", 256),
        ("caption", 4096),
    ] {
        if let Some(raw) = value.get(field) {
            let item = raw.as_str()?;
            if item.encode_utf16().count() > limit
                || (field != "caption" && item.chars().any(char::is_control))
            {
                return None;
            }
        }
    }
    if value.get("noTransform").is_some_and(|v| !v.is_boolean())
        || value.get("metadata").is_some_and(|v| !v.is_object())
    {
        return None;
    }
    let mut request: UploadRequest = serde::Deserialize::deserialize(value).ok()?;
    for field in [
        &mut request.rail,
        &mut request.mime_type,
        &mut request.filename,
        &mut request.caption,
    ] {
        if field.as_deref() == Some("") {
            *field = None;
        }
    }
    Some(request)
}

// The exact serialization order is shared with the web permission scope.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UploadScope<'a> {
    rail: &'a str,
    origin: &'a str,
    endpoint_hash: String,
    content_hash: String,
    size: usize,
    mime_type: &'a str,
    filename: &'a str,
    signing_pubkey: &'a str,
}

fn approve(
    runtime: &ServiceRuntimeContext,
    window: &str,
    plan: &UploadExecutionPlan,
    request: &UploadRequest,
    integrity: &Integrity,
) -> Result<ApprovalSignal, String> {
    let target = destination(&plan.destination)
        .filter(|_| !plan.rail.is_empty())
        .ok_or("upload destination unavailable")?;
    let key = plan
        .signing_pubkey
        .as_deref()
        .filter(|value| valid_hash(value))
        .ok_or("upload signing identity unavailable")?;
    let origin = target.origin().ascii_serialization();
    let scope = UploadScope {
        rail: &plan.rail,
        origin: &origin,
        endpoint_hash: hex::encode(Sha256::digest(target.as_str())),
        content_hash: integrity.original.clone(),
        size: request.data.len(),
        mime_type: request.mime_type.as_deref().unwrap_or_default(),
        filename: request.filename.as_deref().unwrap_or_default(),
        signing_pubkey: key,
    };
    let scope = serde_json::to_string(&scope).map_err(|_| "invalid request")?;
    let requirements = [
        crate::approval::resource("upload", "upload.upload", &scope),
        PermissionRequirement {
            category: PermissionCategory::Network,
            domain: "upload".into(),
            operation: "upload.upload".into(),
            scope: PermissionScope::origin(origin),
        },
    ];
    runtime
        .authorize_with_signal(window, "upload.upload", &requirements)
        .map_err(|failure| approval_failure(failure, "policy denied").into())
}

#[derive(Default, Clone)]
struct Progress(Arc<Mutex<Vec<UploadStatus>>>);

impl Progress {
    fn push(&self, status: UploadStatus) -> bool {
        let mut queued = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if queued
            .last()
            .is_some_and(|update| update.result.status.terminal())
        {
            return false;
        }
        let was_empty = queued.is_empty();
        if queued.len() == MAX_PROGRESS {
            queued.pop();
        }
        queued.push(status);
        was_empty
    }

    fn take(&self) -> Vec<UploadStatus> {
        std::mem::take(
            &mut *self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }
}

struct Entry {
    window: String,
    signal: ApprovalSignal,
    status: UploadStatus,
    progress: Progress,
    integrity: Integrity,
}

impl Entry {
    fn report(&mut self, now: &dyn Fn() -> u64, send: &mut dyn FnMut(Value)) {
        for mut status in self.progress.take() {
            if self.signal.aborted() || self.status.result.status.terminal() {
                break;
            }
            if status.result.rail != self.status.result.rail
                || !self.integrity.valid(&status.result)
            {
                if !status.result.status.terminal() {
                    continue;
                }
                // A malformed terminal cannot leave the upload stuck in progress.
                let mut failed = UploadResult::new(&self.status.result.rail, UploadState::Failed);
                failed.error = Some(INVALID_RESULT.into());
                status = UploadStatus::new(failed);
            }
            status
                .result
                .upload_id
                .clone_from(&self.status.result.upload_id);
            if status.updated_at == 0 {
                status.updated_at = now();
            }
            send(json!({"type":"upload.status.changed","status":status}));
            self.status = status;
        }
    }
}

/// Upload service with window-scoped identifiers, replay protection and progress.
pub struct UploadService {
    options: UploadServiceOptions,
    runtime: Option<ServiceRuntimeContext>,
    seen: BTreeMap<String, BTreeSet<String>>,
    entries: BTreeMap<String, Entry>,
    warning: LegacyWarning,
}

/// Create the NAP-UPLOAD wire service over a caller-supplied backend.
///
/// ```
/// use kehto_services::{Uploader, UploaderContext, UploadResult, UploadRequest,
///     UploadServiceOptions, create_upload_service};
/// struct ReadOnly;
/// impl Uploader for ReadOnly {
///     fn upload(&mut self, _: &UploadRequest, _: &mut UploaderContext)
///         -> Result<UploadResult, String> {
///         Err("policy denied".into())
///     }
/// }
/// let service = create_upload_service(UploadServiceOptions::new(ReadOnly));
/// ```
pub fn create_upload_service(options: UploadServiceOptions) -> UploadService {
    UploadService {
        options,
        runtime: None,
        seen: BTreeMap::new(),
        entries: BTreeMap::new(),
        warning: LegacyWarning::new(),
    }
}

impl UploadService {
    /// Redirect the host-only migration diagnostic to the shell.
    pub fn with_warning_sink(mut self, sink: impl FnMut(&str) + Send + 'static) -> Self {
        self.warning = std::mem::take(&mut self.warning).with_sink(sink);
        self
    }

    fn stop(&mut self, window: Option<&str>) {
        self.entries.retain(|id, entry| {
            if window.is_some_and(|owner| owner != entry.window) {
                return true;
            }
            entry.signal.cancel();
            self.options.uploader.cancel(id);
            false
        });
    }

    fn info(&self, window: &str, id: &str) -> Value {
        let result = match &self.options.upload_info {
            UploadInfoProvider::Static(info) => Ok(info.clone()),
            UploadInfoProvider::Dynamic(resolve) => {
                resolve(UploadInfoContext { window_id: window })
            }
        };
        match result {
            Ok(info) => json!({"type":"upload.info.result","id":id,"info":info}),
            Err(error) => {
                json!({"type":"upload.info.result","id":id,"info":{"rails":[]},"error":error})
            }
        }
    }

    fn status(
        &mut self,
        window: &str,
        id: &str,
        msg: &Value,
        send: &mut dyn FnMut(Value),
    ) -> Value {
        let mut reply = json!({"type":"upload.status.result","id":id});
        let key = msg["uploadId"].as_str().unwrap_or_default();
        if key.is_empty() {
            reply["error"] = json!("invalid uploadId");
        } else if let Some(entry) = self
            .entries
            .get_mut(key)
            .filter(|entry| entry.window == window)
        {
            entry.report(&self.options.now, send);
            reply["status"] = json!(entry.status);
        } else {
            // NAP-UPLOAD #33 requires a status but gives no honest state or
            // rail for an unknown ID. Keep the web error-only projection.
            reply["error"] = json!("unknown upload");
        }
        reply
    }

    fn execute(
        &mut self,
        request: &UploadRequest,
        ctx: &mut UploaderContext,
        integrity: &Integrity,
    ) -> Result<UploadResult, String> {
        let uploader = &mut self.options.uploader;
        if let Some(runtime) = self
            .runtime
            .as_ref()
            .filter(|c| permissions_enabled(Some(c)))
        {
            let Some(plan) = uploader.plan_upload(request, ctx)? else {
                self.warning.warn_once(LEGACY);
                return Err("policy denied".into());
            };
            ctx.signal = approve(runtime, &ctx.window_id, &plan, request, integrity)?;
            ctx.signal.check().map_err(|_| "approval cancelled")?;
            let result = (plan.execute)(request, ctx)?;
            if result.rail != plan.rail {
                return Err(INVALID_RESULT.into());
            }
            Ok(result)
        } else {
            self.warning.warn_once(LEGACY);
            uploader.upload(request, ctx)
        }
    }

    fn upload(
        &mut self,
        window: &str,
        id: &str,
        raw: &Value,
        send: &mut dyn FnMut(Value),
    ) -> Result<UploadResult, String> {
        let seen = self.seen.entry(window.into()).or_default();
        if seen.contains(id) {
            return Err("duplicate request id".into());
        }
        if seen.len() >= MAX_REQUESTS {
            return Err("upload request limit reached".into());
        }
        seen.insert(id.into());
        let request = valid_request(raw, self.options.max_bytes).ok_or("invalid request")?;
        if let Some(policy) = &mut self.options.policy {
            policy(window, &request)?;
        }
        let upload_id = (self.options.generate_id)();
        if upload_id.is_empty() || self.entries.contains_key(&upload_id) {
            return Err("upload id unavailable".into());
        }
        let progress = Progress::default();
        let writer = progress.clone();
        let runtime = self.runtime.clone();
        let mut ctx = UploaderContext::new(&upload_id, window, move |status| {
            if writer.push(status)
                && let Some(context) = &runtime
            {
                context.wake();
            }
        });
        let integrity = Integrity {
            original: hex::encode(Sha256::digest(&request.data)),
            length: request.data.len() as u64,
            preserve: request.no_transform == Some(true),
        };
        let mut result = self
            .execute(&request, &mut ctx, &integrity)
            .inspect_err(|_| ctx.signal.cancel())?;
        if !integrity.valid(&result) {
            ctx.signal.cancel();
            return Err(INVALID_RESULT.into());
        }
        result.upload_id.clone_from(&upload_id);
        let mut start = UploadResult::new(&result.rail, UploadState::Pending);
        start.upload_id.clone_from(&upload_id);
        let mut entry = Entry {
            window: window.into(),
            signal: ctx.signal,
            status: UploadStatus::new(start),
            progress,
            integrity,
        };
        let now = &self.options.now;
        entry.report(now, send);
        if entry.status.result.status.terminal() {
            result = entry.status.result.clone();
        } else {
            entry.status = UploadStatus::new(result.clone());
            entry.status.updated_at = now();
        }
        self.entries.insert(upload_id, entry);
        Ok(result)
    }
}

impl Drop for UploadService {
    fn drop(&mut self) {
        self.stop(None);
    }
}

impl ServiceHandler for UploadService {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("upload", "1.0.0")
    }

    fn handle_message(&mut self, window: &str, msg: &Value, send: &mut dyn FnMut(Value)) {
        let id = msg["id"].as_str().unwrap_or_default();
        match msg["type"].as_str() {
            Some("upload.info") => send(self.info(window, id)),
            Some("upload.status") => {
                let status = self.status(window, id, msg, send);
                send(status)
            }
            Some("upload.upload") if !id.is_empty() && id.encode_utf16().count() <= 256 => {
                match self.upload(window, id, &msg["request"], send) {
                    Ok(result) => {
                        send(json!({"type":"upload.upload.result","id":id,"result":result}))
                    }
                    Err(error) => {
                        send(json!({"type":"upload.upload.result","id":id,"error":error}))
                    }
                }
            }
            _ => {}
        }
    }

    fn drain_messages(&mut self, send: &mut dyn FnMut(&str, Value)) {
        for entry in self.entries.values_mut() {
            let owner = entry.window.clone();
            entry.report(&self.options.now, &mut |value| send(&owner, value));
        }
    }

    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        self.runtime = Some(context);
    }

    fn on_capability_revoked(&mut self, window: &str, capability: Option<&str>) {
        if matches!(capability, None | Some("upload:write")) {
            self.stop(Some(window));
        }
    }

    fn on_permission_revoked(&mut self, window: &str) {
        self.stop(Some(window));
    }

    fn on_window_destroyed(&mut self, window: &str) {
        self.stop(Some(window));
        self.seen.remove(window);
    }

    fn on_unregistered(&mut self) {
        self.stop(None);
        self.seen.clear();
        self.runtime = None;
    }
}
