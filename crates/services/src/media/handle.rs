use super::{
    MediaControls, MediaElement, MediaPlaybackCommand, MediaReason, MediaSessionSnapshot,
    valid_media_command,
};
use indexmap::IndexMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

type Observer = Arc<dyn Fn(&[MediaSessionSnapshot]) + Send + Sync>;

pub(super) struct Display {
    pub(super) snapshot: MediaSessionSnapshot,
    pub(super) controls: MediaControls,
    pub(super) element: Option<MediaElement>,
}

#[derive(Default)]
struct View {
    sessions: IndexMap<String, Display>,
    observers: IndexMap<u64, Observer>,
    next: u64,
}

impl View {
    fn snapshots(&self) -> Vec<MediaSessionSnapshot> {
        self.sessions
            .values()
            .map(|session| session.snapshot.clone())
            .collect()
    }
}

/// Drop this subscription to detach the observer.
#[must_use = "retain this subscription to keep receiving playback updates"]
pub struct MediaSubscription {
    view: Weak<Mutex<View>>,
    id: u64,
}

impl Drop for MediaSubscription {
    fn drop(&mut self) {
        if let Some(view) = self.view.upgrade() {
            let observer = view
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .observers
                .shift_remove(&self.id);
            drop(observer);
        }
    }
}

/// Cloneable host interface to sessions registered with the runtime.
#[derive(Clone, Default)]
pub struct MediaHandle(Arc<Mutex<View>>);

impl MediaHandle {
    fn view(&self) -> MutexGuard<'_, View> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn changed(&self, sessions: impl Iterator<Item = Display>) {
        let next = sessions
            .map(|s| (s.snapshot.session_id.clone(), s))
            .collect();
        let mut view = self.view();
        let previous = std::mem::replace(&mut view.sessions, next);
        let observers: Vec<_> = view.observers.values().cloned().collect();
        let snapshot = view.snapshots();
        drop(view);
        drop(previous);
        for observer in observers {
            observer(&snapshot);
        }
    }

    pub(super) fn clear(&self) {
        let observers = std::mem::take(&mut self.view().observers);
        drop(observers);
    }

    /// Read all live sessions in creation order.
    pub fn get_sessions(&self) -> Vec<MediaSessionSnapshot> {
        self.view().snapshots()
    }

    /// Subscribe to full snapshots. The listener receives the initial value immediately.
    pub fn subscribe(
        &self,
        observer: impl Fn(&[MediaSessionSnapshot]) + Send + Sync + 'static,
    ) -> MediaSubscription {
        let mut view = self.view();
        view.next += 1;
        let id = view.next;
        let observer: Observer = Arc::new(observer);
        view.observers.insert(id, observer.clone());
        let snapshot = view.snapshots();
        drop(view);
        observer(&snapshot);
        MediaSubscription {
            view: Arc::downgrade(&self.0),
            id,
        }
    }

    /// Acquire generation-bound controls for a native button or webview callback.
    pub fn controls(&self, session_id: &str) -> Option<MediaControls> {
        self.view()
            .sessions
            .get(session_id)
            .map(|s| s.controls.clone())
    }

    /// Return the host-owned rendering token associated with this player.
    pub fn get_element(&self, session_id: &str) -> Option<MediaElement> {
        self.view().sessions.get(session_id)?.element.clone()
    }

    /// Request a command through the same capability checks as system controls.
    pub fn command(&self, session_id: &str, command: MediaPlaybackCommand) -> bool {
        let controls = self
            .view()
            .sessions
            .get(session_id)
            .filter(|s| valid_media_command(&command, &s.snapshot.actions))
            .map(|s| s.controls.clone());
        controls.is_some_and(|controls| controls.command(command))
    }

    /// Permanently retire a session on the next service poll.
    pub fn retire(&self, session_id: &str, reason: MediaReason) -> bool {
        self.controls(session_id)
            .is_some_and(|controls| controls.retire(reason))
    }

    /// Temporarily withdraw or restore a session's audio focus.
    pub fn set_audio_focus(&self, session_id: &str, focused: bool) -> bool {
        self.controls(session_id)
            .is_some_and(|controls| controls.set_audio_focus(focused))
    }
}
