use super::fs_types::*;

/// Result returned by a virtual filesystem backend.
pub type FsResult<T> = Result<T, FsServiceError>;

/// Queue one change after checking current visibility. Changes are advisory and
/// a full queue drops excess updates. Call the runtime's message drain to poll.
pub type FsChangeSink = Box<dyn Fn(FsBackendChange) + Send + Sync>;

/// A live backend subscription. The service calls `close` on every teardown.
pub trait FsBackendWatch: Send {
    /// Release the subscription. Implementations should be idempotent.
    fn close(&mut self);
}

impl<F: FnMut() + Send> FsBackendWatch for F {
    fn close(&mut self) {
        self();
    }
}

/// Storage and picker authority behind [`super::create_fs_service`].
///
/// Resolve each `window_id` using the host's verified, current session. Apply
/// independent object permissions after resolving aliases and mounts. Check
/// revision, create and delete preconditions again at atomic commit. Deny
/// operations that cannot be secured. Keep host paths and errors private.
/// Paths passed here are case-sensitive, NFC-normalized virtual paths.
///
/// Unimplemented operations return `unsupported`. A read-only adapter can
/// implement just discovery, listing, metadata and reading.
pub trait FsBackend: Send {
    /// Return visible roots with safe labels and effective limits.
    fn info(&mut self, window_id: &str) -> FsResult<FsInfo>;

    /// Ask the user to select one file. Mount the selection in the virtual view.
    fn pick_file(&mut self, _window_id: &str, _options: FsPickOptions) -> FsResult<FsPickResult> {
        Err(FsServiceError::Unsupported)
    }

    /// Ask the user for one or more files.
    fn pick_files(&mut self, _window_id: &str, _options: FsPickOptions) -> FsResult<FsPickResult> {
        Err(FsServiceError::Unsupported)
    }

    /// Ask the user for one directory.
    fn pick_directory(
        &mut self,
        _window_id: &str,
        _options: FsPickOptions,
    ) -> FsResult<FsPickResult> {
        Err(FsServiceError::Unsupported)
    }

    /// Ask the user for a save destination.
    fn pick_save_file(
        &mut self,
        _window_id: &str,
        _options: FsPickOptions,
    ) -> FsResult<FsPickResult> {
        Err(FsServiceError::Unsupported)
    }

    /// Return safe metadata for the exact path.
    fn stat(&mut self, _window_id: &str, _path: &str) -> FsResult<FsMetadata> {
        Err(FsServiceError::Unsupported)
    }

    /// Return visible direct children of a virtual directory.
    fn list(&mut self, _window_id: &str, _path: &str) -> FsResult<Vec<FsDirectoryEntry>> {
        Err(FsServiceError::Unsupported)
    }

    /// Read a range. The service supplies a bounded `length` in decoded bytes.
    fn read(
        &mut self,
        _window_id: &str,
        _path: &str,
        _options: FsReadOptions,
    ) -> FsResult<FsReadResult> {
        Err(FsServiceError::Unsupported)
    }

    /// Atomically commit the entire decoded byte slice or leave the target unchanged.
    fn write(
        &mut self,
        _window_id: &str,
        _path: &str,
        _data: &[u8],
        _options: FsWriteOptions,
    ) -> FsResult<FsWriteResult> {
        Err(FsServiceError::Unsupported)
    }

    /// Create a directory and verify authority over each missing parent.
    fn mkdir(&mut self, _window_id: &str, _path: &str, _options: FsMkdirOptions) -> FsResult<()> {
        Err(FsServiceError::Unsupported)
    }

    /// Authorize an entire stable removal set, including any descendants.
    fn remove(&mut self, _window_id: &str, _path: &str, _recursive: bool) -> FsResult<()> {
        Err(FsServiceError::Unsupported)
    }

    /// Rename after authorizing source, destination and all affected descendants.
    fn move_path(&mut self, _window_id: &str, _from_path: &str, _to_path: &str) -> FsResult<()> {
        Err(FsServiceError::Unsupported)
    }

    /// Forward only visible activity to the sink. Evaluate policy before coalescing.
    fn watch(
        &mut self,
        _window_id: &str,
        _path: &str,
        _options: FsWatchOptions,
        _on_change: FsChangeSink,
    ) -> FsResult<Box<dyn FsBackendWatch>> {
        Err(FsServiceError::Unsupported)
    }

    /// Retire picker handles the window may no longer use.
    fn on_permission_revoked(&mut self, _window_id: &str) {}

    /// Release any per-session backend state.
    fn on_window_destroyed(&mut self, _window_id: &str) {}

    /// Release backend-wide resources.
    fn close(&mut self) {}
}
