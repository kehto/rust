use crate::LegacyWarning;
use kehto_runtime::ApprovalSignal;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::SyncSender;

/// Notification surfaces and interactions the host can expose.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NotifyControl {
    /// Shell-rendered messages.
    Toasts,
    /// Applet counter updates.
    Badges,
    /// Action buttons.
    Actions,
    /// Named settings categories.
    Channels,
    /// System notification center.
    System,
}

/// An urgency hint. Hosts retain control of the presentation policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NotificationPriority {
    /// Non-interrupting.
    Low,
    /// Standard priority.
    Normal,
    /// Time-sensitive.
    High,
    /// Subject to the host's additional consent and rate limits.
    Urgent,
}

/// A named button declared by the applet.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NotificationAction {
    /// ID included in a `notify.action` event.
    pub id: String,
    /// Untrusted text for the button label.
    pub label: String,
}

/// A sanitized copy of `notify.send`. User text must be rendered as text,
/// never as markup. The applet cannot supply the source window or system ID.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NotifySendMessage {
    /// Correlation ID.
    pub id: String,
    /// Plain-text heading.
    pub title: String,
    /// Optional detail text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// A shell-local icon identifier. URLs and paths are rejected.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Channel name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    /// Urgency hint.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<NotificationPriority>,
    /// Up to three button descriptors.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<NotificationAction>>,
}

pub(super) fn bounded(s: &str, limit: usize) -> bool {
    s.encode_utf16().take(limit + 1).count() <= limit
}

fn has_null(message: &Value, keys: &[&str]) -> bool {
    keys.iter()
        .any(|key| message.get(key).is_some_and(Value::is_null))
}

impl NotifySendMessage {
    pub(super) fn snapshot(raw: &Value) -> Option<Self> {
        if has_null(raw, &["body", "icon", "priority", "actions", "channel"]) {
            return None;
        }
        let msg = Self::deserialize(raw).ok()?;
        if !bounded(&msg.id, 128)
            || !bounded(&msg.title, 256)
            || msg.body.as_deref().is_some_and(|s| !bounded(s, 4096))
            || msg.channel.as_deref().is_some_and(|s| !bounded(s, 128))
            || msg.icon.as_deref().is_some_and(|s| {
                s.is_empty()
                    || s.len() > 256
                    || !s
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            })
            || msg.actions.as_ref().is_some_and(|items| {
                items.len() > 3
                    || items
                        .iter()
                        .any(|action| !bounded(&action.id, 128) || !bounded(&action.label, 256))
            })
        {
            return None;
        }
        Some(msg)
    }
}

/// A host-visible category for user notification preferences.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationChannel {
    /// Identifier local to the authenticated applet.
    pub channel_id: String,
    /// Plain-text display name.
    pub label: String,
    /// Optional description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Urgency hint applied by the host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_priority: Option<NotificationPriority>,
}

impl NotificationChannel {
    pub(super) fn snapshot(raw: &Value) -> Option<Self> {
        if has_null(raw, &["description", "defaultPriority"]) {
            return None;
        }
        let channel = Self::deserialize(raw).ok()?;
        (bounded(&channel.channel_id, 128)
            && bounded(&channel.label, 256)
            && channel
                .description
                .as_deref()
                .is_none_or(|s| bounded(s, 4096)))
        .then_some(channel)
    }
}

/// Why a host notification disappeared.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NotifyDismissReason {
    /// The user closed the notification.
    User,
    /// The host expired it.
    Timeout,
    /// Another notification took its place.
    Replaced,
}

/// Only the host that owns a presentation can submit these interactions.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NotifyInteraction {
    /// The user activated a button by ID.
    Action(String),
    /// The user opened the notification.
    Clicked,
    /// The presentation closed.
    Dismissed(Option<NotifyDismissReason>),
}

pub(super) struct Receipt {
    pub(super) window: String,
    pub(super) id: String,
    pub(super) signal: ApprovalSignal,
}

pub(super) type Interaction = (Arc<Receipt>, NotifyInteraction);

/// A capability to present and report interactions for one notification.
/// Retain a clone as long as the native notification is visible.
#[derive(Clone)]
pub struct NotifyPresentation {
    /// Validated applet payload, including correlation ID.
    pub message: Arc<NotifySendMessage>,
    pub(super) receipt: Arc<Receipt>,
    pub(super) tx: SyncSender<Interaction>,
    pub(super) wake: crate::wake::EventWake,
}

impl NotifyPresentation {
    /// Trusted owner for grouping and attribution.
    pub fn window_id(&self) -> &str {
        &self.receipt.window
    }
    /// Host ID assigned before presentation.
    pub fn notification_id(&self) -> &str {
        &self.receipt.id
    }
    /// Check before delayed system-side effects.
    pub fn signal(&self) -> &ApprovalSignal {
        &self.receipt.signal
    }

    /// Report a click, dismissal or declared action. Returns false if the
    /// request expired, the action is unknown, or the queue is full.
    pub fn emit(&self, event: NotifyInteraction) -> bool {
        if let NotifyInteraction::Action(id) = &event
            && !self
                .message
                .actions
                .as_ref()
                .is_some_and(|actions| actions.iter().any(|a| &a.id == id))
        {
            return false;
        }
        let accepted =
            !self.signal().aborted() && self.tx.try_send((self.receipt.clone(), event)).is_ok();
        if accepted {
            self.wake.notify();
        }
        accepted
    }
}

/// A non-blocking system permission request. Hosts can retain it until their
/// UI resolves the prompt. Dropping it without a decision declines permission.
pub struct NotifyPermissionRequest {
    /// Window asking for permission.
    pub window_id: String,
    /// Optional channel. Absence indicates all channels for this applet.
    pub channel: Option<String>,
    /// Cancellation on revocation, unregistration or window destruction.
    pub signal: ApprovalSignal,
    pub(super) answer: Arc<AtomicU8>,
    pub(super) wake: crate::wake::EventWake,
}

impl NotifyPermissionRequest {
    /// Record one decision. Returns false if the source is no longer live.
    pub fn resolve(self, granted: bool) -> bool {
        if self.signal.aborted() {
            return false;
        }
        self.answer
            .store(if granted { 2 } else { 1 }, Ordering::Release);
        true
    }
}

impl Drop for NotifyPermissionRequest {
    fn drop(&mut self) {
        let _ = self
            .answer
            .compare_exchange(0, 1, Ordering::Release, Ordering::Relaxed);
        if !self.signal.aborted() {
            self.wake.notify();
        }
    }
}

/// Present a notification. Return only public error text suitable for the applet.
pub type NotifyPresenter = Box<dyn FnMut(NotifyPresentation) -> Result<(), String> + Send>;
/// Remove a host-owned presentation by trusted owner and ID.
pub type NotifyDismiss = Box<dyn FnMut(&str, &str) -> Result<(), String> + Send>;
/// Apply a bounded badge count.
pub type NotifyBadge = Box<dyn FnMut(&str, u16) -> Result<(), String> + Send>;
/// Store or display an applet's channel preferences.
pub type NotifyRegisterChannel =
    Box<dyn FnMut(&str, NotificationChannel) -> Result<(), String> + Send>;
/// Release a window's notification resources.
pub type NotifyDestroy = Box<dyn FnMut(&str) -> Result<(), String> + Send>;

/// Configure host presentation and OS policy independently of the webview.
/// Omitted presenters fail closed.
#[derive(Default)]
pub struct NotifyServiceOptions {
    /// Generate IDs instead of the default `shell-N` sequence.
    pub generate_id: Option<Box<dyn FnMut() -> String + Send>>,
    /// Present text and action buttons, optionally retaining the event handle.
    pub present: Option<NotifyPresenter>,
    /// Close a single presentation.
    pub dismiss: Option<NotifyDismiss>,
    /// Update the applet badge.
    pub set_badge: Option<NotifyBadge>,
    /// Configure an applet-specific channel.
    pub register_channel: Option<NotifyRegisterChannel>,
    /// Start an OS prompt without blocking. Resolve now or retain the request.
    pub request_permission: Option<Box<dyn FnMut(NotifyPermissionRequest) + Send>>,
    /// Release notifications, channel state and any remaining prompts.
    pub destroy_window: Option<NotifyDestroy>,
    /// Announce support on the first recognized request in each window.
    pub controls: Option<Vec<NotifyControl>>,
    /// Host-only error sink for fire-and-forget callbacks.
    pub on_error: Option<Box<dyn FnMut(String) + Send>>,
    /// Diagnostic for the host-only authorization path.
    pub legacy_warning: LegacyWarning,
}
