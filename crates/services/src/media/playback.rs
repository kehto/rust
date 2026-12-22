use super::types::*;
use kehto_runtime::{ApprovalSignal, ServiceRuntimeContext};
use std::any::Any;
use std::sync::Arc;
use std::sync::mpsc::Sender;

/// A host-specific rendering token. A webview might use a DOM element ID, and
/// a native host can use a video surface handle.
pub type MediaElement = Arc<dyn Any + Send + Sync>;

/// A running shell-owned player. The service calls `destroy` exactly once,
/// including for a player that finishes opening after its window closed.
pub trait MediaPlayback: Send {
    /// Snapshot at acceptance.
    fn state(&self) -> MediaPlaybackState;
    /// Commands supported by this output.
    fn actions(&self) -> Vec<MediaAction>;
    /// Handle a validated command. Report actual changes via [`MediaPlaybackEvents`].
    fn command(&mut self, command: MediaPlaybackCommand);
    /// Stop output immediately, release input and remove native callbacks.
    fn destroy(&mut self);
    /// Optional token for mounting video output in a host UI.
    fn element(&self) -> Option<MediaElement> {
        None
    }
}

/// Result of starting a player. Return `Ok(None)` and complete via
/// [`MediaPlaybackEvents::opened`] when loading asynchronously.
pub type MediaOpenResult = Result<Option<Box<dyn MediaPlayback>>, String>;

/// A host-controlled decoder and output backend. It is responsible for
/// resource policy, consent, autoplay and output volume.
pub trait MediaPlaybackBackend: Send {
    /// Start shell playback. A failed open never becomes an active session.
    fn open(
        &mut self,
        window_id: &str,
        options: &MediaSessionCreateOptions,
        signal: ApprovalSignal,
        changed: MediaPlaybackEvents,
    ) -> MediaOpenResult;
    /// Forward authorization to any owned resource service.
    fn on_registered(&mut self, _context: ServiceRuntimeContext) {}
    /// Release resources owned independently of individual sessions.
    fn on_unregistered(&mut self) {}
}

pub(super) struct Output(pub(super) Box<dyn MediaPlayback>);
impl Drop for Output {
    fn drop(&mut self) {
        self.0.destroy();
    }
}

pub(super) enum Event {
    Open(Box<dyn FnOnce() -> Result<Option<Output>, String> + Send>),
    Changed(MediaPlaybackState, Vec<MediaAction>),
    Command(MediaPlaybackCommand),
    Focus(bool),
    Retire(MediaReason),
}

/// Commands bound to one exact session lifetime. A retained command handle
/// cannot affect a later session with the same ID.
#[derive(Clone)]
pub struct MediaControls {
    pub(super) session_id: String,
    pub(super) signal: ApprovalSignal,
    pub(super) tx: Sender<(String, ApprovalSignal, Event)>,
    pub(super) wake: crate::wake::EventWake,
}

impl MediaControls {
    /// Canonical ID assigned by the service.
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    fn enqueue(&self, event: Event) -> bool {
        let accepted = !self.signal.aborted()
            && self
                .tx
                .send((self.session_id.clone(), self.signal.clone(), event))
                .is_ok();
        if accepted {
            self.wake.notify();
        }
        accepted
    }

    /// Queue a user command. Capabilities are rechecked when it is dispatched.
    pub fn command(&self, mut command: MediaPlaybackCommand) -> bool {
        command.reason = Some(MediaReason::User);
        self.enqueue(Event::Command(command))
    }

    /// Revoke this session permanently, for example on output preemption.
    pub fn retire(&self, reason: MediaReason) -> bool {
        self.enqueue(Event::Retire(reason))
    }

    /// Report temporary focus loss or permission to resume after it.
    pub fn set_audio_focus(&self, focused: bool) -> bool {
        self.enqueue(Event::Focus(focused))
    }
}

/// Thread-safe backend callbacks. Late or cancelled events are discarded.
#[derive(Clone)]
pub struct MediaPlaybackEvents(pub(super) MediaControls);

impl MediaPlaybackEvents {
    /// Finish an asynchronous open once. If cancelled, destroy a late output
    /// immediately. Backend error details remain private to the host.
    pub fn opened(&self, output: Result<Box<dyn MediaPlayback>, String>) -> bool {
        // Wrap immediately so even a queued result that never reaches a poll
        // releases the player if its original registration expires.
        let prepared = output.map(Output);
        self.0
            .enqueue(Event::Open(Box::new(move || prepared.map(Some))))
    }

    // Open the player on the runtime thread after a worker resolved a source.
    // A host can defer a second time while the decoder initializes.
    pub(super) fn ready(&self, open: impl FnOnce() -> MediaOpenResult + Send + 'static) {
        self.0.enqueue(Event::Open(Box::new(move || {
            open().map(|output| output.map(Output))
        })));
    }
    /// Report state and the complete current set of controls.
    pub fn changed(&self, state: MediaPlaybackState, actions: Vec<MediaAction>) -> bool {
        self.0.enqueue(Event::Changed(state, actions))
    }
    /// Report permanent backend exit. Natural track completion in a reusable
    /// session is a stopped state with reason `ended`, sent via [`Self::changed`].
    pub fn exited(&self, reason: Option<MediaReason>) -> bool {
        self.0.retire(reason.unwrap_or(MediaReason::BackendExited))
    }
}

/// Optional connection to OS media buttons and now-playing metadata.
pub trait HostMediaBridge: Send {
    /// Install controls for the active session, or release them on `None`.
    fn set_active_session(&mut self, session: Option<MediaControls>, actions: &[MediaAction]);
    /// Render descriptive metadata. Artwork references are stripped.
    fn set_metadata(&mut self, session_id: &str, metadata: &MediaMetadata);
    /// Mirror the current owner-reported state.
    fn set_playback_state(&mut self, session_id: &str, status: MediaStatus);
    /// Release any per-session bridge state.
    fn destroy_session(&mut self, _session_id: &str) {}
}

/// Host event hook, scoped to one session and its authenticated window.
pub type MediaSessionHook = Box<dyn FnMut(&MediaSessionSnapshot) + Send>;

/// Compose an optional output backend, system controls and host observers.
pub struct MediaServiceOptions {
    /// Omit this to support only applet-owned playback.
    pub playback: Option<Box<dyn MediaPlaybackBackend>>,
    /// Includes pending opens. Defaults to 16.
    pub max_sessions_per_window: usize,
    /// Optional native or web media integration.
    pub host_bridge: Option<Box<dyn HostMediaBridge>>,
    /// Called after creation is acknowledged.
    pub on_session_create: Option<MediaSessionHook>,
    /// Called after an owner reports new state.
    pub on_state: Option<MediaSessionHook>,
    /// Called after the owner loses output.
    pub on_session_destroy: Option<MediaSessionHook>,
    /// Called after merging a metadata change.
    pub on_session_update: Option<MediaSessionHook>,
    /// Called after the applet reports controls.
    pub on_capabilities: Option<MediaSessionHook>,
}

impl Default for MediaServiceOptions {
    fn default() -> Self {
        Self {
            playback: None,
            max_sessions_per_window: 16,
            host_bridge: None,
            on_session_create: None,
            on_state: None,
            on_session_destroy: None,
            on_session_update: None,
            on_capabilities: None,
        }
    }
}
