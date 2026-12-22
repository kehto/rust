//! Records and host identifiers shared by native and webview-backed shells.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Command URIs shared with the web package.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub struct Topics {
    /// Open a note.
    pub note_open: &'static str,
    /// Open a profile.
    pub profile_open: &'static str,
    /// Open a private conversation.
    pub dm_open: &'static str,
}

/// Stable, queryless command conventions.
pub const TOPICS: Topics = Topics {
    note_open: "napplet:note/open",
    profile_open: "napplet:profile/open",
    dm_open: "napplet:dm/open",
};

/// Generate a fresh host identifier using the operating system's secure RNG.
///
/// Store a generated ID if it identifies a persistent instance. Never copy
/// caller-supplied identity fields from an applet message.
///
/// ```
/// use kehto_shell::random_uuid;
/// let instance = random_uuid();
/// assert_eq!(instance.len(), 36);
/// ```
pub fn random_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// One host-managed audio source. Mute state belongs to the host player.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioSource {
    /// Registered window in this shell.
    pub window_id: String,
    /// Applet class displayed by the shell.
    pub napplet_class: String,
    /// Current track or application label.
    pub title: String,
    /// Whether the host muted this source.
    pub muted: bool,
}

/// Audio sources for one host. The version increments on mutation.
///
/// The owner applies changes to its audio backend. NIP-5D accepts JSON
/// envelopes, so no legacy array-form event is emitted to a frame.
///
/// ```
/// use kehto_shell::AudioManager;
/// let mut players = AudioManager::default();
/// players.register("left", "music", "Concert");
/// players.mute("left", true);
/// assert!(players.get("left").unwrap().muted);
/// ```
#[derive(Default)]
pub struct AudioManager {
    sources: BTreeMap<String, AudioSource>,
    version: u64,
}

impl AudioManager {
    /// Register or replace one player. New players start unmuted.
    pub fn register(&mut self, window_id: &str, napplet_class: &str, title: &str) {
        self.sources.insert(
            window_id.into(),
            AudioSource {
                window_id: window_id.into(),
                napplet_class: napplet_class.into(),
                title: title.into(),
                muted: false,
            },
        );
        self.version = self.version.wrapping_add(1);
    }

    /// Remove an existing player.
    pub fn unregister(&mut self, window_id: &str) {
        if self.sources.remove(window_id).is_some() {
            self.version = self.version.wrapping_add(1);
        }
    }

    /// Update the title without resetting mute state.
    pub fn update_state(&mut self, window_id: &str, title: &str) {
        if let Some(source) = self.sources.get_mut(window_id) {
            title.clone_into(&mut source.title);
            self.version = self.version.wrapping_add(1);
        }
    }

    /// Record the host player's new mute state.
    pub fn mute(&mut self, window_id: &str, muted: bool) {
        if let Some(source) = self.sources.get_mut(window_id) {
            source.muted = muted;
            self.version = self.version.wrapping_add(1);
        }
    }

    /// Check whether this window has an audio source.
    pub fn has(&self, window_id: &str) -> bool {
        self.sources.contains_key(window_id)
    }

    /// Inspect a particular window's player.
    pub fn get(&self, window_id: &str) -> Option<&AudioSource> {
        self.sources.get(window_id)
    }

    /// Read all players in window ID order.
    pub fn get_sources(&self) -> &BTreeMap<String, AudioSource> {
        &self.sources
    }

    /// Revision counter reset by [`Self::clear`].
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Number of registered players.
    pub fn count(&self) -> usize {
        self.sources.len()
    }

    /// Release every record and reset the revision counter.
    pub fn clear(&mut self) {
        self.sources.clear();
        self.version = 0;
    }
}
