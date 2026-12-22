use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Who owns playback for the entire lifetime of this session.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaPlaybackOwner {
    /// The host resolves the source and controls output.
    Shell,
    /// The applet owns output. Source hints never trigger a fetch.
    Napplet,
}

/// Supported playback operations.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaAction {
    /// Start or resume.
    Play,
    /// Pause without losing position.
    Pause,
    /// Stop the current source.
    Stop,
    /// Advance the queue.
    Next,
    /// Move to the previous item.
    Prev,
    /// Seek to a position in seconds.
    Seek,
    /// Set normalized gain.
    Volume,
}

/// Playback status within an active session. Stopping alone never retires a session.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaStatus {
    /// Output is active.
    Playing,
    /// Output is paused.
    Paused,
    /// Output stopped.
    Stopped,
    /// The owner is waiting for data.
    Buffering,
}

/// Known causes of a transition. Unknown wire reasons are treated as unspecified.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MediaReason {
    /// An explicit user action.
    User,
    /// Natural completion.
    Ended,
    /// Playback failed.
    Error,
    /// Another session permanently acquired this output.
    Preempted,
    /// A temporary interruption began.
    FocusLost,
    /// The shell approved a conditional resume.
    FocusGained,
    /// The applet closed this session.
    Destroyed,
    /// The backend exited without a more specific cause.
    BackendExited,
    /// The host revoked the session.
    Policy,
}

/// Owner-reported state, measured in seconds and normalized volume.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MediaPlaybackState {
    /// Current playback state.
    pub status: MediaStatus,
    /// Current position in seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<f64>,
    /// Duration in seconds, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    /// Normalized output volume.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume: Option<f64>,
    /// Optional explanation, never an authorization.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<MediaReason>,
}

fn finite(value: &f64) -> bool {
    value.is_finite() && *value >= 0.0
}

impl MediaPlaybackState {
    /// Start with only a playback status.
    pub fn new(status: MediaStatus) -> Self {
        Self {
            status,
            position: None,
            duration: None,
            volume: None,
            reason: None,
        }
    }

    pub(super) fn from_wire(message: &Value) -> Option<Self> {
        Some(Self {
            status: MediaStatus::deserialize(&message["status"]).ok()?,
            position: message["position"].as_f64(),
            duration: message["duration"].as_f64(),
            volume: message["volume"].as_f64(),
            reason: MediaReason::deserialize(&message["reason"]).ok(),
        })
    }

    pub(super) fn normalized(mut self) -> Self {
        self.duration = self.duration.filter(finite);
        self.position = self.position.filter(finite);
        self.volume = self.volume.filter(|v| finite(v) && *v <= 1.0);
        self
    }
}

/// A command for the playback owner. User-facing paths always stamp
/// `reason: "user"`. Only focus arbitration can initiate an automatic resume.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MediaPlaybackCommand {
    /// Required operation.
    pub action: MediaAction,
    /// Position or gain, depending on the operation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    /// Informational cause.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<MediaReason>,
}

impl MediaPlaybackCommand {
    /// Construct a user command, for example a seek with `Some(40.0)`.
    pub fn new(action: MediaAction, value: Option<f64>) -> Self {
        Self {
            action,
            value,
            reason: Some(MediaReason::User),
        }
    }
}

/// Check the current owner's advertised actions and mandatory numeric bounds.
pub fn valid_media_command(command: &MediaPlaybackCommand, actions: &[MediaAction]) -> bool {
    actions.contains(&command.action)
        && match command.action {
            MediaAction::Seek => command.value.as_ref().is_some_and(finite),
            MediaAction::Volume => command.value.is_some_and(|n| (0.0..=1.0).contains(&n)),
            _ => true,
        }
}

/// A Nostr reference in a source or related item. Relay addresses are hints only.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaNostrRef {
    /// Event identifier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String>,
    /// Replaceable event coordinate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// Optional host-mediated routing hints.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relays: Option<Vec<String>>,
}

/// A host-resolvable source. Implementations choose the supported reference forms.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaSourceRef {
    /// Address resolved through resource policy.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Content-addressed source reference.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blossom_hash: Option<String>,
    /// Event or address hint.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nostr: Option<MediaNostrRef>,
    /// Advisory MIME type. Decoders must use the classified byte type.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
}

/// Associated artwork. System metadata receives no artwork URL.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MediaArtwork {
    /// A host resource reference.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Optional cache hint.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
}

/// Applet-declared media kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaType {
    /// Audio content.
    Audio,
    /// Video content.
    Video,
}

/// Untrusted display text and metadata.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaMetadata {
    /// Track title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Artist credit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    /// Album credit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    /// A resource hint held only in the session snapshot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artwork: Option<MediaArtwork>,
    /// Expected duration in seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    /// Declared kind.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_type: Option<MediaType>,
}

impl MediaMetadata {
    pub(super) fn merge(&mut self, patch: Self) {
        self.title = patch.title.or(self.title.take());
        self.artist = patch.artist.or(self.artist.take());
        self.album = patch.album.or(self.album.take());
        self.artwork = patch.artwork.or(self.artwork.take());
        self.duration = patch.duration.filter(finite).or(self.duration);
        self.media_type = patch.media_type.or(self.media_type);
    }
}

/// A related Nostr item. Validate references before use. Context grants no fetch rights.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MediaContextLink {
    /// Known relation, such as `live-chat`.
    pub rel: String,
    /// Optional link label.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Advisory event or address reference.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nostr: Option<MediaNostrRef>,
}

/// Optional applet-supplied queue context, never a source of authority.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MediaSessionContext {
    /// Playlist or source name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Secondary label.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Item position.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<u64>,
    /// Item count.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    /// Only known relations are retained.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub links: Option<Vec<MediaContextLink>>,
}

/// Parsed creation request presented to the host before acquiring output.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaSessionCreateOptions {
    /// Owner for this session.
    pub owner: MediaPlaybackOwner,
    /// Shell-assigned canonical ID.
    pub session_id: String,
    /// Optional source, required for shell playback.
    pub source: Option<MediaSourceRef>,
    /// Descriptive fields.
    pub metadata: Option<MediaMetadata>,
    /// Applet association metadata.
    pub context: Option<MediaSessionContext>,
    /// Initial applet-owned controls.
    pub capabilities: Vec<MediaAction>,
    /// A hint subject to host autoplay policy.
    pub autoplay: bool,
    /// Whether this is an ongoing stream.
    pub live: bool,
}

/// An owned copy suitable for a native control surface.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaSessionSnapshot {
    /// Canonical ID.
    pub session_id: String,
    /// Authenticated endpoint.
    pub window_id: String,
    /// Playback authority.
    pub owner: MediaPlaybackOwner,
    /// Display metadata.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<MediaMetadata>,
    /// Optional applet association.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<MediaSessionContext>,
    /// Most recent state, if known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<MediaPlaybackState>,
    /// Currently available commands.
    pub actions: Vec<MediaAction>,
}

pub(super) fn normalize_actions(
    actions: impl IntoIterator<Item = MediaAction>,
) -> Vec<MediaAction> {
    let mut result = Vec::new();
    for action in actions {
        if !result.contains(&action) {
            result.push(action);
        }
    }
    result
}

pub(super) fn wire_actions(value: &Value) -> Vec<MediaAction> {
    normalize_actions(
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| MediaAction::deserialize(v).ok()),
    )
}
