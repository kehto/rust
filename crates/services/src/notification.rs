//! Host-owned notification history. The old web registry messages
//! `notify.create`, `notify.list` and `notify.read` have no NAP-NOTIFY
//! contract. Use typed methods in the shell and [`crate::create_notify_service`]
//! for applet traffic.

use crate::{
    NotifyControl, NotifyDismissReason, NotifyInteraction, NotifyPresentation, NotifyServiceOptions,
};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::UNIX_EPOCH;

/// One shell notification. Render the title and body as plain text.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Notification {
    /// Shell-generated presentation ID.
    pub id: String,
    /// Host-bound window identifier.
    pub window_id: String,
    /// Plain-text heading.
    pub title: String,
    /// Optional explanation, empty when absent.
    pub body: String,
    /// Whether this notification has been seen.
    pub read: bool,
    /// Unix time in seconds.
    pub created_at: u64,
}

/// Observe the complete history after a change, outside the registry lock.
pub type NotificationObserver = Arc<dyn Fn(&[Notification]) + Send + Sync>;

/// Retention and observation hooks for the host's notification center.
pub struct NotificationServiceOptions {
    /// Maximum records retained per window. Defaults to 100.
    pub max_per_window: usize,
    /// Refresh the UI after changes. Repeated reads and unknown IDs are silent.
    pub on_change: Option<NotificationObserver>,
}

impl Default for NotificationServiceOptions {
    fn default() -> Self {
        Self {
            max_per_window: 100,
            on_change: None,
        }
    }
}

struct Row {
    notification: Notification,
    presentation: Option<NotifyPresentation>,
}

#[derive(Default)]
struct Registry {
    counter: u64,
    windows: IndexMap<String, VecDeque<Row>>,
}

/// A cloneable notification center. Rows are grouped in window insertion order.
#[derive(Clone)]
pub struct NotificationService {
    registry: Arc<Mutex<Registry>>,
    options: Arc<NotificationServiceOptions>,
}

/// Create a notification center for the shell. Attach it as the presenter for
/// canonical `notify.send` requests via [`NotificationService::notify_options`].
///
/// ```
/// use kehto_services::{NotificationServiceOptions,create_notification_service,create_notify_service};
/// let inbox = create_notification_service(NotificationServiceOptions::default());
/// let handler = create_notify_service(inbox.notify_options());
/// assert!(inbox.list("chat").is_empty());
/// ```
pub fn create_notification_service(options: NotificationServiceOptions) -> NotificationService {
    NotificationService {
        registry: Arc::default(),
        options: Arc::new(options),
    }
}

fn truncate(text: &str, limit: usize) -> String {
    let mut budget = limit;
    text.chars()
        .take_while(|ch| {
            if ch.len_utf16() > budget {
                return false;
            }
            budget -= ch.len_utf16();
            true
        })
        .collect()
}

impl NotificationService {
    fn state(&self) -> MutexGuard<'_, Registry> {
        self.registry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn changed(&self) {
        if let Some(observer) = &self.options.on_change {
            let snapshot: Vec<_> = self
                .state()
                .windows
                .values()
                .flatten()
                .map(|row| row.notification.clone())
                .collect();
            observer(&snapshot);
        }
    }

    /// Add a host-originated item.
    pub fn create(&self, window: &str, title: &str, body: &str) -> Notification {
        self.record(window, title, body, None)
    }

    fn record(
        &self,
        window: &str,
        title: &str,
        body: &str,
        presentation: Option<NotifyPresentation>,
    ) -> Notification {
        let now = UNIX_EPOCH.elapsed().unwrap_or_default();
        let mut registry = self.state();
        registry.counter += 1;
        let id = presentation.as_ref().map_or_else(
            || format!("notif-{}-{}", now.as_millis(), registry.counter),
            |presentation| presentation.notification_id().to_owned(),
        );
        let notification = Notification {
            id,
            window_id: window.into(),
            title: truncate(title, 256),
            body: truncate(body, 4096),
            read: false,
            created_at: now.as_secs(),
        };
        let rows = registry.windows.entry(window.into()).or_default();
        rows.push_back(Row {
            notification: notification.clone(),
            presentation,
        });
        let expired = if rows.len() > self.options.max_per_window {
            rows.pop_front().and_then(|row| row.presentation)
        } else {
            None
        };
        drop(registry);
        if let Some(expired) = expired {
            expired.emit(NotifyInteraction::Dismissed(Some(
                NotifyDismissReason::Replaced,
            )));
        }
        self.changed();
        notification
    }

    /// Snapshot one window's history, oldest first.
    pub fn list(&self, window: &str) -> Vec<Notification> {
        self.state()
            .windows
            .get(window)
            .into_iter()
            .flatten()
            .map(|row| row.notification.clone())
            .collect()
    }

    /// Return the native presentation for handling a user click or button press.
    pub fn presentation(&self, window: &str, id: &str) -> Option<NotifyPresentation> {
        self.state()
            .windows
            .get(window)?
            .iter()
            .find(|row| row.notification.id == id)?
            .presentation
            .clone()
    }

    /// Mark one row as read. Returns true only for the first transition.
    pub fn mark_read(&self, window: &str, id: &str) -> bool {
        let mut registry = self.state();
        let Some(row) = registry.windows.get_mut(window).and_then(|rows| {
            rows.iter_mut()
                .find(|row| row.notification.id == id && !row.notification.read)
        }) else {
            return false;
        };
        row.notification.read = true;
        drop(registry);
        self.changed();
        true
    }

    /// Remove one notification in response to a user dismissal.
    pub fn dismiss(&self, window: &str, id: &str) -> bool {
        let mut registry = self.state();
        let Some(rows) = registry.windows.get_mut(window) else {
            return false;
        };
        let Some(index) = rows.iter().position(|row| row.notification.id == id) else {
            return false;
        };
        let presentation = rows.remove(index).and_then(|row| row.presentation);
        if rows.is_empty() {
            registry.windows.shift_remove(window);
        }
        drop(registry);
        if let Some(presentation) = presentation {
            presentation.emit(NotifyInteraction::Dismissed(Some(
                NotifyDismissReason::User,
            )));
        }
        self.changed();
        true
    }

    /// Forget the entire history of a closed window.
    pub fn on_window_destroyed(&self, window: &str) {
        let removed = self.state().windows.shift_remove(window);
        if removed.is_some() {
            self.changed();
        }
    }

    /// Expose the history as a toast and action presenter. Override any host
    /// hooks or supply a permission UI before creating the wire service.
    pub fn notify_options(&self) -> NotifyServiceOptions {
        let present = self.clone();
        let dismiss = self.clone();
        let remove = self.clone();
        NotifyServiceOptions {
            present: Some(Box::new(move |event| {
                present.record(
                    event.window_id(),
                    &event.message.title,
                    event.message.body.as_deref().unwrap_or_default(),
                    Some(event.clone()),
                );
                Ok(())
            })),
            dismiss: Some(Box::new(move |window, id| {
                dismiss.dismiss(window, id);
                Ok(())
            })),
            destroy_window: Some(Box::new(move |window| {
                remove.on_window_destroyed(window);
                Ok(())
            })),
            controls: Some(vec![NotifyControl::Toasts, NotifyControl::Actions]),
            ..Default::default()
        }
    }
}
