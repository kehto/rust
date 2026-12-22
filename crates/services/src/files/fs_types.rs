use serde::{Deserialize, Serialize};
use thiserror::Error;

/// A closed NAP-FS error. Host diagnostics stay in the backend.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FsServiceError {
    /// Missing entry or one hidden by policy.
    #[error("not-found")]
    NotFound,
    /// An entry already occupies the destination.
    #[error("already-exists")]
    AlreadyExists,
    /// This operation needs a regular file.
    #[error("not-a-file")]
    NotAFile,
    /// This operation needs a directory.
    #[error("not-a-directory")]
    NotADirectory,
    /// The path violates the virtual path model.
    #[error("invalid-path")]
    InvalidPath,
    /// The byte encoding or an operation argument is invalid.
    #[error("invalid-data")]
    InvalidData,
    /// The caller lacks an object permission.
    #[error("permission-denied")]
    PermissionDenied,
    /// A runtime approval denied the operation.
    #[error("policy-denied")]
    PolicyDenied,
    /// The operation would exceed an account or watch quota.
    #[error("quota-exceeded")]
    QuotaExceeded,
    /// The operation exceeds a host size limit.
    #[error("too-large")]
    TooLarge,
    /// The backend does not implement this operation.
    #[error("unsupported")]
    Unsupported,
    /// A precondition failed or the target changed before commit.
    #[error("conflict")]
    Conflict,
    /// A user or the runtime cancelled the request.
    #[error("cancelled")]
    Cancelled,
    /// A backend or approval facility failed.
    #[error("io-error")]
    IoError,
}

/// The authority a filesystem may grant. Each permission is independent.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FsPermission {
    /// Read bytes.
    Read,
    /// Change an existing file.
    Write,
    /// Create an entry.
    Create,
    /// Remove an entry.
    Delete,
    /// Enumerate a directory.
    List,
    /// Subscribe to visible changes.
    Watch,
}

/// Kind visible to the requesting principal.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FsEntryKind {
    /// Regular file.
    File,
    /// Directory.
    Directory,
    /// The backend cannot safely expose the kind.
    Unknown,
}

/// Host-selected virtual root. Labels must be safe to disclose.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FsRoot {
    /// Absolute virtual path.
    pub path: String,
    /// Display name chosen by the runtime.
    pub name: String,
    /// Advisory permissions.
    pub permissions: Vec<FsPermission>,
    /// Optional host-curated explanation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Decoded byte limits and optional concurrency budgets.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsLimits {
    /// Largest single read.
    pub max_read_bytes: usize,
    /// Largest single write.
    pub max_write_bytes: usize,
    /// Number of live visible watches.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_watch_count: Option<usize>,
    /// Simultaneous backend operations.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_in_flight_requests: Option<usize>,
    /// Total outstanding decoded bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_in_flight_bytes: Option<usize>,
}

/// Advisory description returned by `fs.info`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsInfo {
    /// Roots visible to this window.
    pub roots: Vec<FsRoot>,
    /// Limits applied by the backend and service.
    pub limits: FsLimits,
}

/// Picker filter for display only.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FsAcceptRule {
    /// Suggested media type.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    /// Suggested filename suffix.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extension: Option<String>,
}

/// Picker request hints. Selection and grants remain under host control.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FsPickOptions {
    /// Permissions the applet intends to request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permissions: Option<Vec<FsPermission>>,
    /// Optional filters for the native picker.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accept: Option<Vec<FsAcceptRule>>,
    /// Suggested file name for saving.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_name: Option<String>,
    /// Short explanation shown to the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// A user-selected entry mounted in the applet's view.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsPickedEntry {
    /// Absolute virtual path.
    pub path: String,
    /// File or directory.
    pub kind: FsEntryKind,
    /// Safe display name.
    pub name: String,
    /// User-approved permissions.
    pub permissions: Vec<FsPermission>,
    /// Decoded length.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// Coarse modification time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified_at: Option<u64>,
}

/// Entries selected through a runtime picker.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FsPickResult {
    /// The authorized virtual entries, after mounting.
    pub entries: Vec<FsPickedEntry>,
}

/// Visible metadata for a single virtual path.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsMetadata {
    /// Absolute virtual path.
    pub path: String,
    /// Host-disclosed entry kind.
    pub kind: FsEntryKind,
    /// Decoded length.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// Coarse modification time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified_at: Option<u64>,
    /// Coarse creation time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<u64>,
    /// Advisory access.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permissions: Option<Vec<FsPermission>>,
    /// Opaque write precondition token.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}

/// A direct, visible child returned by `fs.list`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsDirectoryEntry {
    /// Virtual basename.
    pub name: String,
    /// Absolute virtual path.
    pub path: String,
    /// Host-disclosed entry kind.
    pub kind: FsEntryKind,
    /// Decoded length.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// Coarse modification time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified_at: Option<u64>,
}

/// Range requested in decoded bytes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct FsReadOptions {
    /// Byte offset, default zero.
    #[serde(default)]
    pub offset: u64,
    /// Read cap, defaulting to the host's maximum chunk.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub length: Option<usize>,
}

/// Backend read. The service encodes bytes and derives `bytesRead` for the wire.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FsReadResult {
    /// File bytes beginning at the requested offset.
    pub data: Vec<u8>,
    /// No more bytes remain after this chunk.
    pub eof: bool,
    /// Total decoded length when known.
    pub size: Option<u64>,
}

/// Write placement.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FsWriteMode {
    /// Replace the file.
    #[default]
    Replace,
    /// Atomically append.
    Append,
    /// Write at an explicit offset.
    Patch,
}

/// Write placement and atomic preconditions.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsWriteOptions {
    /// Defaults to replacing the file.
    #[serde(default)]
    pub mode: FsWriteMode,
    /// Required for patches only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
    /// Require this revision on the stored object.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub if_revision: Option<String>,
    /// Require an absent destination.
    #[serde(default)]
    pub if_absent: bool,
}

/// A successful backend write commits every supplied byte.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FsWriteResult {
    /// Total decoded length after commit.
    pub size: Option<u64>,
}

/// Options for directory creation.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct FsMkdirOptions {
    /// Create missing authorized parents.
    #[serde(default)]
    pub recursive: bool,
}

/// Watch scope.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct FsWatchOptions {
    /// Include visible descendants.
    #[serde(default)]
    pub recursive: bool,
}

/// Change reported by a backend after per-entry authorization.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FsChangeKind {
    /// New entry.
    Created,
    /// Content or metadata updated.
    Modified,
    /// Entry removed.
    Deleted,
    /// Entry renamed.
    Moved,
    /// Invalidation with no further detail.
    Unknown,
}

/// A visible change. The service adds the watch id.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsBackendChange {
    /// Virtual path in the watch scope.
    pub path: String,
    /// Invalidation category.
    pub kind: FsChangeKind,
    /// Previous virtual path, only when visible.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_path: Option<String>,
}
