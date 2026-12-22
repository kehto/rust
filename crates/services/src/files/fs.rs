use super::fs_backend::*;
use super::fs_types::*;
use crate::{LegacyWarning, is_approval_denial, permissions_enabled};
use base64::{Engine, engine::general_purpose::STANDARD};
use kehto_firewall::{PermissionCategory, PermissionRequirement, PermissionScope};
use kehto_runtime::{ServiceDescriptor, ServiceHandler, ServiceRuntimeContext};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{Receiver, sync_channel},
};
use unicode_normalization::UnicodeNormalization;

const LEGACY: &str = "[FW-FS-LEGACY-001] Configure RuntimeAdapter.permissions and a verified session permission principal. Host-only filesystem authorization is deprecated. Warning once per service instance.";

/// Host filesystem implementation used by [`create_fs_service`].
pub struct FsServiceOptions<B> {
    /// Backend that enforces object policy and mediates native pickers.
    pub backend: B,
}

struct Watch {
    changes: Receiver<FsBackendChange>,
    handle: Box<dyn FsBackendWatch>,
}

struct WatchScope {
    path: String,
    recursive: bool,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.handle.close();
    }
}

impl WatchScope {
    fn includes(&self, path: &str) -> bool {
        canonical(path)
            && (path == self.path
                || path
                    .strip_prefix(&self.path)
                    .and_then(|suffix| {
                        if self.path == "/" {
                            Some(suffix)
                        } else {
                            suffix.strip_prefix('/')
                        }
                    })
                    .is_some_and(|suffix| self.recursive || !suffix.contains('/')))
    }
}

/// Virtual filesystem router. Poll [`ServiceHandler::drain_messages`] for changes.
pub struct FsService {
    backend: Box<dyn FsBackend>,
    runtime: Option<ServiceRuntimeContext>,
    warning: LegacyWarning,
    watches: BTreeMap<(String, String), Watch>,
    next_id: u64,
    disposed: bool,
}

/// Create the NAP-FS service over a caller-provided virtual filesystem.
///
/// ```
/// use kehto_services::{FsBackend, FsInfo, FsResult, FsServiceOptions, create_fs_service};
/// use kehto_runtime::ServiceHandler;
/// use serde_json::json;
///
/// struct NoMounts;
/// impl FsBackend for NoMounts {
///     fn info(&mut self, _: &str) -> FsResult<FsInfo> { Ok(FsInfo::default()) }
/// }
/// let mut fs = create_fs_service(FsServiceOptions { backend: NoMounts });
/// fs.handle_message("reader", &json!({"type":"fs.info","id":"i1"}), &mut |reply| {
///     assert_eq!(reply["info"]["roots"], json!([]));
/// });
/// ```
pub fn create_fs_service<B: FsBackend + 'static>(options: FsServiceOptions<B>) -> FsService {
    FsService {
        backend: Box::new(options.backend),
        runtime: None,
        warning: LegacyWarning::new(),
        watches: BTreeMap::new(),
        next_id: 0,
        disposed: false,
    }
}

// Use the web firewall's conservative path subset. Never URL-decode a segment.
fn normalize(path: &str) -> FsResult<String> {
    let path: String = path.nfc().collect();
    let forbidden = path.chars().any(|c| {
        c.is_control() || matches!(c, '\\' | '%' | '?' | '#' | '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    });
    let bad_segment = |s: &str| {
        matches!(s, "" | "." | "..")
            || (s.as_bytes().get(1) == Some(&b':') && s.as_bytes()[0].is_ascii_alphabetic())
    };
    if forbidden || !path.starts_with('/') || (path != "/" && path[1..].split('/').any(bad_segment))
    {
        return Err(FsServiceError::InvalidPath);
    }
    Ok(path)
}

fn canonical(path: &str) -> bool {
    normalize(path).as_deref() == Ok(path)
}

fn path_from(value: &Value) -> FsResult<String> {
    normalize(value.as_str().ok_or(FsServiceError::InvalidPath)?)
}

fn options<T: DeserializeOwned + Default>(message: &Value) -> FsResult<T> {
    match message.get("options") {
        None => Ok(T::default()),
        Some(v) => T::deserialize(v).map_err(|_| FsServiceError::InvalidData),
    }
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or(
        "/",
        |(prefix, _)| if prefix.is_empty() { "/" } else { prefix },
    )
}

type Reply = FsResult<Option<(&'static str, Value)>>;

impl FsService {
    /// Supply a diagnostic sink for the once-per-service host-only warning.
    pub fn with_warning_sink(mut self, sink: impl FnMut(&str) + Send + 'static) -> Self {
        self.warning = std::mem::take(&mut self.warning).with_sink(sink);
        self
    }

    /// Permanently close subscriptions and the underlying backend. Idempotent.
    pub fn dispose(&mut self) {
        if !self.disposed {
            self.disposed = true;
            self.watches.clear();
            self.backend.close();
        }
    }

    fn authorize(
        &mut self,
        window: &str,
        operation: &str,
        scopes: Vec<PermissionScope>,
    ) -> FsResult<()> {
        let Some(context) = self
            .runtime
            .as_ref()
            .filter(|runtime| permissions_enabled(Some(runtime)))
        else {
            self.warning.warn_once(LEGACY);
            return Ok(());
        };
        let mut requirements = vec![PermissionRequirement::interface("fs")];
        requirements.extend(scopes.into_iter().map(|scope| PermissionRequirement {
            category: PermissionCategory::Resource,
            domain: "fs".into(),
            operation: operation.into(),
            scope,
        }));
        context
            .authorize_operation(window, operation, &requirements)
            // NAP-FS #88 has a closed error set. Host capacity failures are I/O errors.
            .map_err(|failure| {
                if is_approval_denial(failure) {
                    FsServiceError::PolicyDenied
                } else {
                    FsServiceError::IoError
                }
            })
    }

    fn pick(&mut self, window: &str, operation: &str, msg: &Value) -> Reply {
        let mut hints = options::<FsPickOptions>(msg)?;
        if hints
            .suggested_name
            .as_deref()
            .is_some_and(|s| s.contains('/') || !canonical(&format!("/{s}")))
        {
            return Err(FsServiceError::InvalidPath);
        }
        hints.permissions.get_or_insert_with(|| match operation {
            "fs.pickDirectory" => vec![FsPermission::Read, FsPermission::List],
            "fs.pickSaveFile" => vec![FsPermission::Write, FsPermission::Create],
            _ => vec![FsPermission::Read],
        });
        self.authorize(
            window,
            operation,
            vec![PermissionScope::exact(format!(
                "picker:{}",
                &operation[3..]
            ))],
        )?;
        let picked = match operation {
            "fs.pickFile" => self.backend.pick_file(window, hints),
            "fs.pickFiles" => self.backend.pick_files(window, hints),
            "fs.pickDirectory" => self.backend.pick_directory(window, hints),
            _ => self.backend.pick_save_file(window, hints),
        }?;
        if picked.entries.is_empty() {
            return Err(FsServiceError::Cancelled);
        }
        let kind = if operation == "fs.pickDirectory" {
            FsEntryKind::Directory
        } else {
            FsEntryKind::File
        };
        if (operation != "fs.pickFiles" && picked.entries.len() != 1)
            || picked
                .entries
                .iter()
                .any(|e| e.kind != kind || !canonical(&e.path) || e.name.contains(['/', '\\']))
        {
            return Err(FsServiceError::IoError);
        }
        Ok(Some(("result", json!(picked))))
    }

    fn read(&mut self, window: &str, path: &str, msg: &Value) -> Reply {
        let mut range = options::<FsReadOptions>(msg)?;
        let limits = self.backend.info(window)?.limits;
        let length = range.length.unwrap_or(limits.max_read_bytes);
        if length > limits.max_read_bytes
            || limits
                .max_in_flight_bytes
                .is_some_and(|limit| length > limit)
        {
            return Err(FsServiceError::TooLarge);
        }
        range.length = Some(length);
        let chunk = self.backend.read(window, path, range)?;
        if chunk.data.len() > length || (length != 0 && chunk.data.is_empty() && !chunk.eof) {
            return Err(FsServiceError::IoError);
        }
        let mut result = json!({
            "offset": range.offset, "bytesRead": chunk.data.len(),
            "eof": chunk.eof, "data": STANDARD.encode(chunk.data)
        });
        if let Some(size) = chunk.size {
            result["size"] = json!(size);
        }
        Ok(Some(("result", result)))
    }

    fn write(&mut self, window: &str, path: &str, msg: &Value) -> Reply {
        let placement = options::<FsWriteOptions>(msg)?;
        if (placement.mode == FsWriteMode::Patch) != placement.offset.is_some() {
            return Err(FsServiceError::InvalidData);
        }
        let data = msg["data"].as_str().ok_or(FsServiceError::InvalidData)?;
        let limits = self.backend.info(window)?.limits;
        let max = limits
            .max_write_bytes
            .min(limits.max_in_flight_bytes.unwrap_or(usize::MAX));
        if data.len() > max.div_ceil(3).saturating_mul(4) {
            return Err(FsServiceError::TooLarge);
        }
        let bytes = STANDARD
            .decode(data)
            .map_err(|_| FsServiceError::InvalidData)?;
        if bytes.len() > max {
            return Err(FsServiceError::TooLarge);
        }
        let committed = self.backend.write(window, path, &bytes, placement)?;
        let mut result = json!({"bytesWritten": bytes.len()});
        if let Some(size) = committed.size {
            result["size"] = json!(size);
        }
        Ok(Some(("result", result)))
    }

    fn watch(&mut self, window: &str, path: String, msg: &Value) -> Reply {
        let options = options::<FsWatchOptions>(msg)?;
        let limit = self.backend.info(window)?.limits.max_watch_count;
        if limit.is_some_and(|max| {
            self.watches
                .keys()
                .filter(|(owner, _)| owner == window)
                .count()
                >= max
        }) {
            return Err(FsServiceError::QuotaExceeded);
        }
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or(FsServiceError::QuotaExceeded)?;
        let id = format!("fs-watch-{}", self.next_id);
        let (sender, changes) = sync_channel(256);
        let ready = Arc::new(AtomicBool::new(false));
        let active = ready.clone();
        let scope = WatchScope {
            path: path.clone(),
            recursive: options.recursive,
        };
        let runtime = self.runtime.clone();
        let sink = Box::new(move |change: FsBackendChange| {
            // Validate both sides of a rename before consuming any queue capacity.
            if active.load(Ordering::Acquire)
                && scope.includes(&change.path)
                && change
                    .from_path
                    .as_deref()
                    .is_none_or(|p| scope.includes(p))
                && sender.try_send(change).is_ok()
                && let Some(context) = &runtime
            {
                context.wake();
            }
        });
        let handle = self.backend.watch(window, &path, options, sink)?;
        self.watches
            .insert((window.into(), id.clone()), Watch { changes, handle });
        ready.store(true, Ordering::Release);
        Ok(Some(("watchId", json!(id))))
    }

    fn unwatch(&mut self, window: &str, msg: &Value) -> Reply {
        let id = msg["watchId"].as_str().unwrap_or_default();
        let key = (window.to_owned(), id.to_owned());
        if self.watches.contains_key(&key) {
            self.authorize(
                window,
                "fs.unwatch",
                vec![PermissionScope::exact(format!("watch:{id}"))],
            )?;
            self.watches.remove(&key);
        }
        Ok(None)
    }

    fn request(&mut self, window: &str, operation: &str, msg: &Value) -> Reply {
        if self.disposed {
            return Err(FsServiceError::Cancelled);
        }
        match operation {
            "fs.info" => {
                self.authorize(window, operation, vec![PermissionScope::exact("info")])?;
                let info = self.backend.info(window)?;
                if info.roots.iter().any(|r| !canonical(&r.path)) {
                    return Err(FsServiceError::IoError);
                }
                return Ok(Some(("info", json!(info))));
            }
            "fs.pickFile" | "fs.pickFiles" | "fs.pickDirectory" | "fs.pickSaveFile" => {
                return self.pick(window, operation, msg);
            }
            "fs.unwatch" => return self.unwatch(window, msg),
            "fs.move" => {
                let from = path_from(&msg["fromPath"])?;
                let to = path_from(&msg["toPath"])?;
                let target = if to == "/" {
                    PermissionScope::exact("/")
                } else {
                    PermissionScope::directory(parent(&to))
                };
                self.authorize(
                    window,
                    operation,
                    vec![PermissionScope::exact(&from), target],
                )?;
                self.backend.move_path(window, &from, &to)?;
                return Ok(None);
            }
            _ => {}
        }
        let path = path_from(&msg["path"])?;
        let scope = match operation {
            "fs.list" | "fs.mkdir" | "fs.watch" => PermissionScope::directory(&path),
            _ => PermissionScope::exact(&path),
        };
        self.authorize(window, operation, vec![scope])?;
        match operation {
            "fs.read" => return self.read(window, &path, msg),
            "fs.write" => return self.write(window, &path, msg),
            "fs.watch" => return self.watch(window, path, msg),
            "fs.stat" => {
                let metadata = self.backend.stat(window, &path)?;
                if metadata.path != path {
                    return Err(FsServiceError::IoError);
                }
                return Ok(Some(("metadata", json!(metadata))));
            }
            "fs.list" => {
                let entries = self.backend.list(window, &path)?;
                if entries.iter().any(|e| {
                    !canonical(&e.path)
                        || e.path == "/"
                        || parent(&e.path) != path
                        || e.path.rsplit('/').next() != Some(&e.name)
                }) {
                    return Err(FsServiceError::IoError);
                }
                return Ok(Some(("entries", json!(entries))));
            }
            "fs.mkdir" => self.backend.mkdir(window, &path, options(msg)?)?,
            _ => {
                let recursive = match msg.get("recursive") {
                    None => false,
                    Some(v) => v.as_bool().ok_or(FsServiceError::InvalidData)?,
                };
                self.backend.remove(window, &path, recursive)?;
            }
        }
        Ok(None)
    }
}

impl Drop for FsService {
    fn drop(&mut self) {
        self.dispose();
    }
}

impl ServiceHandler for FsService {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("fs", "1.0.0")
    }

    fn handle_message(&mut self, window: &str, msg: &Value, send: &mut dyn FnMut(Value)) {
        let operation = msg["type"].as_str().unwrap_or_default();
        if !matches!(
            operation,
            "fs.info"
                | "fs.pickFile"
                | "fs.pickFiles"
                | "fs.pickDirectory"
                | "fs.pickSaveFile"
                | "fs.stat"
                | "fs.list"
                | "fs.read"
                | "fs.write"
                | "fs.mkdir"
                | "fs.remove"
                | "fs.move"
                | "fs.watch"
                | "fs.unwatch"
        ) {
            return;
        }
        let mut reply = json!({"type": format!("{operation}.result"), "id": msg["id"].as_str().unwrap_or_default()});
        match self.request(window, operation, msg) {
            Ok(Some((field, value))) => reply[field] = value,
            Ok(None) => {}
            Err(code) => reply["error"] = json!(code),
        }
        send(reply);
    }

    fn drain_messages(&mut self, send: &mut dyn FnMut(&str, Value)) {
        for ((window, id), watch) in &self.watches {
            for change in watch.changes.try_iter().take(256) {
                let mut value = json!(change);
                value["watchId"] = json!(id);
                send(window, json!({"type":"fs.changed","change":value}));
            }
        }
    }

    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        self.runtime = Some(context);
    }

    fn on_unregistered(&mut self) {
        self.watches.clear();
        self.runtime = None;
    }

    fn on_window_destroyed(&mut self, window: &str) {
        self.watches.retain(|(owner, _), _| owner != window);
        self.backend.on_window_destroyed(window);
    }

    fn on_permission_revoked(&mut self, window: &str) {
        self.watches.retain(|(owner, _), _| owner != window);
        self.backend.on_permission_revoked(window);
    }

    fn on_capability_revoked(&mut self, window: &str, capability: Option<&str>) {
        if matches!(capability, None | Some("fs:read" | "fs:write")) {
            self.on_permission_revoked(window);
        }
    }
}
