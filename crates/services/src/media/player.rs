use super::*;
use std::sync::Arc;

/// One host-rendered player row. Text is untrusted. Bind the typed controls
/// to the host's UI events and expose accessible labels for both sliders.
#[derive(Clone)]
pub struct MediaPlayerRow {
    /// Session-bound controls. The close button calls `retire(MediaReason::User)`.
    pub controls: MediaControls,
    /// Track title or an untitled fallback.
    pub title: String,
    /// Artist, album and playlist labels.
    pub detail: String,
    /// Status, elapsed and total time, with an error hint when appropriate.
    pub status: String,
    /// Buttons in display order, filtered by capability and current status.
    pub buttons: Vec<MediaAction>,
    /// Current position in seconds.
    pub position: f64,
    /// Known duration or zero.
    pub duration: f64,
    /// Enable a position slider only when true.
    pub seek_enabled: bool,
    /// Current normalized output level.
    pub volume: f64,
    /// Enable a volume slider only when true.
    pub volume_enabled: bool,
    /// Optional host-owned video surface.
    pub element: Option<MediaElement>,
}

fn timestamp(value: f64) -> String {
    let seconds = value as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn row(
    snapshot: &MediaSessionSnapshot,
    controls: MediaControls,
    element: Option<MediaElement>,
) -> MediaPlayerRow {
    use MediaAction::*;
    let metadata = snapshot.metadata.as_ref();
    let context = snapshot.context.as_ref();
    let state = snapshot.state.as_ref();
    let status = state.map(|s| s.status);
    let status_text = match status {
        Some(MediaStatus::Playing) => "playing",
        Some(MediaStatus::Paused) => "paused",
        Some(MediaStatus::Buffering) => "buffering",
        Some(MediaStatus::Stopped) => "stopped",
        None => "Ready",
    };
    let detail = [
        metadata.and_then(|m| m.artist.as_deref()),
        metadata.and_then(|m| m.album.as_deref()),
        context.and_then(|c| c.label.as_deref()),
        context.and_then(|c| c.detail.as_deref()),
    ]
    .into_iter()
    .flatten()
    .filter(|label| !label.is_empty())
    .collect::<Vec<_>>()
    .join(" · ");
    let position = state.and_then(|s| s.position).unwrap_or_default();
    let duration = state
        .and_then(|s| s.duration)
        .or_else(|| metadata.and_then(|m| m.duration))
        .unwrap_or_default();
    let mut label = format!(
        "{status_text} · {} / {}",
        timestamp(position),
        timestamp(duration)
    );
    if state.and_then(|s| s.reason) == Some(MediaReason::Error) {
        label.push_str(" · Playback failed. Try Play again.");
    }
    let buttons = [Prev, Play, Pause, Stop, Next]
        .into_iter()
        .filter(|action| {
            snapshot.actions.contains(action)
                && match action {
                    Play => status != Some(MediaStatus::Playing),
                    Pause => matches!(status, Some(MediaStatus::Playing | MediaStatus::Buffering)),
                    _ => true,
                }
        })
        .collect();
    MediaPlayerRow {
        controls,
        element,
        detail,
        position,
        duration,
        buttons,
        status: label,
        title: metadata
            .and_then(|m| m.title.as_deref())
            .filter(|t| !t.is_empty())
            .unwrap_or("Untitled media")
            .into(),
        seek_enabled: snapshot.actions.contains(&Seek),
        volume: state.and_then(|s| s.volume).unwrap_or(1.0),
        volume_enabled: snapshot.actions.contains(&Volume),
    }
}

/// A mounted UI subscription. Dropping it detaches updates and clears the view.
#[must_use = "retain this handle until the host removes its player view"]
pub struct MediaPlayer {
    subscription: Option<MediaSubscription>,
    render: Arc<dyn Fn(Vec<MediaPlayerRow>) + Send + Sync>,
}

impl Drop for MediaPlayer {
    fn drop(&mut self) {
        self.subscription.take();
        (self.render)(Vec::new());
    }
}

/// Mount the reference player model onto a host-chosen surface. An empty
/// list hides the panel. Keep focused sliders under local control until the
/// user finishes dragging, then send a single seek or volume command.
pub fn mount_media_player(
    service: &MediaHandle,
    render: impl Fn(Vec<MediaPlayerRow>) + Send + Sync + 'static,
) -> MediaPlayer {
    let render = Arc::new(render);
    let update = render.clone();
    let handle = service.clone();
    let subscription = service.subscribe(move |snapshots| {
        let rows = snapshots
            .iter()
            .filter_map(|s| {
                let controls = handle.controls(&s.session_id)?;
                Some(row(s, controls, handle.get_element(&s.session_id)))
            })
            .collect();
        update(rows);
    });
    MediaPlayer {
        subscription: Some(subscription),
        render,
    }
}
