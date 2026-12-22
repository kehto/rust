//! Duplicate-event protection with a caller-provided clock.

use serde_json::Value;
use std::collections::BTreeMap;

const REPLAY_WINDOW_SECONDS: u64 = 30;
const MAX_FUTURE_SECONDS: u64 = 10;

/// An in-flight publication stays reserved even if verification takes longer
/// than the replay window. Only successful publications age out.
#[derive(Debug)]
pub struct ReplayDetector {
    window_seconds: u64,
    seen: BTreeMap<String, Option<u64>>,
}

/// Construct a detector with the web runtime's 30-second replay window.
///
/// ```
/// use kehto_runtime::create_replay_detector;
/// let mut detector = create_replay_detector();
/// let event = serde_json::json!({"id":"post", "created_at":150});
/// detector.reserve(&event, 151).unwrap();
/// detector.commit("post", 152);
/// assert_eq!(detector.check(&event, 153), Err("duplicate: already processed"));
/// ```
pub fn create_replay_detector() -> ReplayDetector {
    ReplayDetector::default()
}

impl Default for ReplayDetector {
    fn default() -> Self {
        Self::new(REPLAY_WINDOW_SECONDS)
    }
}

impl ReplayDetector {
    /// Set how long a committed event ID stays in the replay set.
    pub fn new(window_seconds: u64) -> Self {
        Self {
            window_seconds,
            seen: BTreeMap::new(),
        }
    }

    /// Change the window for subsequent checks, including already committed IDs.
    pub fn set_window_seconds(&mut self, seconds: u64) {
        self.window_seconds = seconds;
    }

    /// Validate the timestamp, reject duplicates and record the ID as processed.
    pub fn check(&mut self, event: &Value, now_seconds: u64) -> Result<(), &'static str> {
        self.track(event, now_seconds, Some(now_seconds))
    }

    /// Reserve an event ID until its publication is committed or released.
    pub fn reserve(&mut self, event: &Value, now_seconds: u64) -> Result<(), &'static str> {
        self.track(event, now_seconds, None)
    }

    fn track(
        &mut self,
        event: &Value,
        now: u64,
        committed: Option<u64>,
    ) -> Result<(), &'static str> {
        self.seen
            .retain(|_, at| at.is_none_or(|t| now.saturating_sub(t) <= self.window_seconds));
        let created = event["created_at"]
            .as_u64()
            .ok_or("invalid: missing created_at")?;
        if now.saturating_sub(created) > self.window_seconds {
            return Err("invalid: event created_at too old");
        }
        if created.saturating_sub(now) > MAX_FUTURE_SECONDS {
            return Err("invalid: event created_at in the future");
        }
        let id = event["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or("invalid: missing id")?;
        if self.seen.contains_key(id) {
            return Err("duplicate: already processed");
        }
        self.seen.insert(id.to_owned(), committed);
        Ok(())
    }

    /// Mark a reserved event processed at the completion time. Unknown IDs and
    /// already committed IDs are ignored.
    pub fn commit(&mut self, id: &str, now_seconds: u64) {
        if let Some(at @ None) = self.seen.get_mut(id) {
            *at = Some(now_seconds);
        }
    }

    /// Allow a failed operation to retry. This never undoes a commit.
    pub fn release(&mut self, id: &str) {
        if self.seen.get(id) == Some(&None) {
            self.seen.remove(id);
        }
    }

    /// Forget all reservations and committed event IDs.
    pub fn clear(&mut self) {
        self.seen.clear();
    }
}
