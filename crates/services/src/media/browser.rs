use super::*;
use crate::{ResourceService, ResourceStream, ResourceTask};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// Media keys implemented by the browser Media Session API.
pub const DEFAULT_MEDIA_ACTIONS: [MediaAction; 5] = [
    MediaAction::Play,
    MediaAction::Pause,
    MediaAction::Next,
    MediaAction::Prev,
    MediaAction::Seek,
];
const ACTION_NAMES: [&str; 5] = ["play", "pause", "nexttrack", "previoustrack", "seekto"];

/// Browser-facing metadata excludes unmediated artwork.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MediaMetadataLike {
    /// Current track.
    pub title: String,
    /// Artist credit.
    pub artist: String,
    /// Album credit.
    pub album: String,
}

/// A browser key handler. The argument carries `seekTime` only for `seekto`.
pub type MediaSessionActionHandler = Arc<dyn Fn(Option<f64>) + Send + Sync>;

/// Project now-playing metadata onto a host-managed browser surface. Native
/// shells may implement [`HostMediaBridge`] directly instead.
pub trait MediaSessionTarget: Send {
    /// Acquire or release system media focus. The host decides whether to
    /// prime a silent element for a browser that requires one.
    fn set_active(&mut self, active: bool);
    /// Install or clear the now-playing metadata.
    fn set_metadata(&mut self, metadata: Option<MediaMetadataLike>);
    /// Mirror one of `none`, `playing` or `paused`.
    fn set_playback_state(&mut self, state: &'static str);
    /// Set or clear one standard browser action.
    fn set_action_handler(
        &mut self,
        action: &'static str,
        callback: Option<MediaSessionActionHandler>,
    );
}

/// Browser media session adapter. Action callbacks from a previous track
/// become inert whenever a different session becomes active.
pub struct BrowserMediaBridge {
    target: Box<dyn MediaSessionTarget>,
    active: Option<String>,
    live: Arc<AtomicBool>,
}

/// Bind a host-controlled Media Session API or equivalent projection.
pub fn create_browser_media_bridge(
    target: impl MediaSessionTarget + 'static,
) -> BrowserMediaBridge {
    BrowserMediaBridge {
        target: Box::new(target),
        active: None,
        live: Arc::default(),
    }
}

impl HostMediaBridge for BrowserMediaBridge {
    fn set_active_session(&mut self, session: Option<MediaControls>, actions: &[MediaAction]) {
        self.live.store(false, Ordering::Release);
        self.live = Arc::new(AtomicBool::new(true));
        let next = session
            .as_ref()
            .map(|controls| controls.session_id().to_owned());
        if self.active.is_some() != next.is_some() {
            self.target.set_active(next.is_some());
        }
        if next != self.active {
            self.target.set_metadata(None);
            self.target.set_playback_state("none");
        }
        self.active = next;
        for (name, action) in ACTION_NAMES.into_iter().zip(DEFAULT_MEDIA_ACTIONS) {
            let callback = session
                .as_ref()
                .filter(|_| actions.contains(&action))
                .map(|controls| {
                    let live = self.live.clone();
                    let controls = controls.clone();
                    Arc::new(move |value: Option<f64>| {
                        if live.load(Ordering::Acquire) {
                            let arg = value.filter(|_| action == MediaAction::Seek);
                            controls.command(MediaPlaybackCommand::new(action, arg));
                        }
                    }) as MediaSessionActionHandler
                });
            self.target.set_action_handler(name, callback);
        }
    }

    fn set_metadata(&mut self, id: &str, metadata: &MediaMetadata) {
        if self.active.as_deref() == Some(id) {
            self.target.set_metadata(Some(MediaMetadataLike {
                title: metadata.title.clone().unwrap_or_default(),
                artist: metadata.artist.clone().unwrap_or_default(),
                album: metadata.album.clone().unwrap_or_default(),
            }));
        }
    }

    fn set_playback_state(&mut self, id: &str, status: MediaStatus) {
        if self.active.as_deref() == Some(id) {
            self.target.set_playback_state(match status {
                MediaStatus::Playing => "playing",
                MediaStatus::Paused | MediaStatus::Buffering => "paused",
                MediaStatus::Stopped => "none",
            });
        }
    }
}

impl Drop for BrowserMediaBridge {
    fn drop(&mut self) {
        if self.active.is_some() {
            self.set_active_session(None, &[]);
        }
    }
}

/// A host creates its player from these approved bytes. No remote URL,
/// credentials or applet-controlled MIME hints are passed to the decoder.
pub struct MediaOutput {
    /// Verified source window.
    pub window_id: String,
    /// Canonical playback ID.
    pub session_id: String,
    /// Classified, cancellable data reader.
    pub source: ResourceStream,
    /// Whether this is an ongoing stream.
    pub live: bool,
    /// Requested autoplay. Enforce host and platform policy before starting output.
    pub autoplay: bool,
    /// Cancel decoding and release any temporary object URLs on revocation.
    pub signal: ApprovalSignal,
    /// Report subsequent state, output capabilities and backend exit.
    pub events: MediaPlaybackEvents,
}

/// Create a player on the thread driving the runtime, after the source has
/// passed resource authorization and byte classification.
pub type MediaOpen = dyn FnMut(MediaOutput) -> MediaOpenResult + Send;

/// A finite or streaming resource adapter and its host-owned decoder.
pub struct BrowserMediaPlaybackOptions {
    /// A dedicated resource service, registered with the media runtime context.
    pub resource: ResourceService,
    /// Route live sources through [`ResourceService::open_stream`] instead
    /// of opening a complete finite response.
    pub stream: bool,
    /// Open a local object URL, native player or other approved output.
    pub open: Box<MediaOpen>,
    /// Optional host executor for blocking resource resolution. The caller
    /// may enqueue each task or drop it to reject the open. The decoder
    /// callback still runs on the runtime thread at the next poll.
    pub executor: Option<Box<dyn FnMut(ResourceTask) + Send>>,
}

impl BrowserMediaPlaybackOptions {
    /// Build a finite-resource adapter. Set `stream` when a live resolver is available.
    pub fn new(
        resource: ResourceService,
        open: impl FnMut(MediaOutput) -> MediaOpenResult + Send + 'static,
    ) -> Self {
        Self {
            resource,
            stream: false,
            open: Box::new(open),
            executor: None,
        }
    }
}

/// Playback through NAP-RESOURCE and a host-selected media element or decoder.
pub struct BrowserMediaPlayback {
    resource: ResourceService,
    stream: bool,
    open: Arc<Mutex<Box<MediaOpen>>>,
    executor: Option<Box<dyn FnMut(ResourceTask) + Send>>,
}

/// Create the byte-mediated playback backend. The resource service enforces
/// policy before the host receives any bytes, including for live audio.
pub fn create_browser_media_playback(options: BrowserMediaPlaybackOptions) -> BrowserMediaPlayback {
    BrowserMediaPlayback {
        resource: options.resource,
        stream: options.stream,
        open: Arc::new(Mutex::new(options.open)),
        executor: options.executor,
    }
}

// Dropping a task in a full or shutting-down host queue must not strand
// the original media.session.create or consume a permanent session slot.
struct SourceTask {
    events: MediaPlaybackEvents,
    delivered: bool,
}

impl SourceTask {
    fn ready(mut self, open: impl FnOnce() -> MediaOpenResult + Send + 'static) {
        self.delivered = true;
        self.events.ready(open);
    }
}

impl Drop for SourceTask {
    fn drop(&mut self) {
        if !self.delivered {
            self.events.opened(Err("source task abandoned".into()));
        }
    }
}

fn source_url(source: Option<&MediaSourceRef>) -> Option<String> {
    let source = source?;
    if let Some(url) = source.url.as_ref().filter(|url| !url.is_empty()) {
        return Some(url.clone());
    }
    source
        .blossom_hash
        .as_deref()
        .filter(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        // NAP-RESOURCE #80 requires a BUD-10 extension. The generic .bin
        // hint keeps byte classification entirely in the host resolver.
        .map(|hash| format!("blossom:{}.bin", hash.to_ascii_lowercase()))
}

impl MediaPlaybackBackend for BrowserMediaPlayback {
    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        self.resource.on_registered(context);
    }
    fn on_unregistered(&mut self) {
        self.resource.on_unregistered();
    }

    fn open(
        &mut self,
        window: &str,
        request: &MediaSessionCreateOptions,
        signal: ApprovalSignal,
        events: MediaPlaybackEvents,
    ) -> MediaOpenResult {
        let url = source_url(request.source.as_ref()).ok_or("unsupported media source")?;
        let load = self.resource.playback_reader(
            window,
            &url,
            signal.clone(),
            request.live && self.stream,
        );
        let window_id = window.to_owned();
        let session_id = request.session_id.clone();
        let (live, autoplay) = (request.live, request.autoplay);
        let player_events = events.clone();
        let open = self.open.clone();
        let start = move |source: Result<ResourceStream, crate::ResourceServiceError>| {
            let source = source.map_err(|error| error.to_string())?;
            if !source.mime.starts_with("audio/") && !source.mime.starts_with("video/") {
                return Err("unsupported media type".into());
            }
            let mut open = open.lock().unwrap_or_else(PoisonError::into_inner);
            open(MediaOutput {
                window_id,
                session_id,
                source,
                live,
                autoplay,
                signal,
                events: player_events,
            })
        };
        let Some(execute) = &mut self.executor else {
            return start(load());
        };
        let task = SourceTask {
            events,
            delivered: false,
        };
        execute(Box::new(move || {
            let source = load();
            task.ready(move || start(source));
        }));
        Ok(None)
    }
}
