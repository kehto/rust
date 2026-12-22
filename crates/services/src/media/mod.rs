//! NAP-MEDIA sessions, host output and controls.
//!
//! The service owns routing and retirement. Hosts choose their decoder,
//! resource policy, native controls, and whether to support shell playback.

mod browser;
mod handle;
mod opening;
mod playback;
mod player;
mod session;
mod stream;
mod types;

pub use browser::*;
pub use handle::*;
pub use playback::*;
pub use player::*;
pub use stream::*;
pub use types::*;

use crate::approval::{approval_failure, resource};
use indexmap::IndexMap;
use kehto_firewall::PermissionRequirement;
use kehto_runtime::{
    ApprovalSignal, ServiceDescriptor, ServiceEndpoint, ServiceHandler, ServiceRuntimeContext,
};
use opening::{Pending, creation_failure};
use playback::{Event, Output};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::ops::Deref;
use std::sync::mpsc::{Receiver, Sender, channel};

type SendMessage<'a> = dyn FnMut(&str, Value) + 'a;
type Queued = (String, ApprovalSignal, Event);

struct Session {
    snapshot: MediaSessionSnapshot,
    controls: MediaControls,
    output: Option<Output>,
    live: bool,
    focus_lost: bool,
    may_resume: bool,
    expected: Option<MediaReason>,
}

/// Ownership and lifecycle for an applet's audio or video sessions.
/// Use [`MediaService::handle`] for controls after registering the handler.
pub struct MediaService {
    options: MediaServiceOptions,
    runtime: Option<ServiceRuntimeContext>,
    targets: HashMap<String, ServiceEndpoint>,
    sessions: IndexMap<String, Session>,
    pending: IndexMap<String, Pending>,
    used: HashMap<String, String>,
    counter: u64,
    active: Option<String>,
    tx: Sender<Queued>,
    rx: Receiver<Queued>,
    outbox: Vec<(String, Value)>,
    handle: MediaHandle,
    wake: crate::wake::EventWake,
    closed: bool,
}

/// Create a media registry. Defaults support applet-owned sessions only.
///
/// ```
/// use kehto_services::{MediaServiceOptions,create_media_service};
/// let service = create_media_service(MediaServiceOptions::default());
/// let controls = service.handle();
/// assert!(controls.get_sessions().is_empty());
/// ```
pub fn create_media_service(options: MediaServiceOptions) -> MediaService {
    let (tx, rx) = channel();
    MediaService {
        options,
        runtime: None,
        targets: HashMap::new(),
        sessions: IndexMap::new(),
        pending: IndexMap::new(),
        used: HashMap::new(),
        counter: 0,
        active: None,
        tx,
        rx,
        outbox: Vec::new(),
        handle: MediaHandle::default(),
        wake: Default::default(),
        closed: false,
    }
}

impl Deref for MediaService {
    type Target = MediaHandle;
    fn deref(&self) -> &Self::Target {
        &self.handle
    }
}

impl MediaService {
    /// Capture the host-side control interface before transferring ownership.
    pub fn handle(&self) -> MediaHandle {
        self.handle.clone()
    }

    fn authorize(
        runtime: Option<&ServiceRuntimeContext>,
        window: &str,
        operation: &str,
        id: &str,
    ) -> Result<ApprovalSignal, &'static str> {
        let Some(runtime) = runtime else {
            return Ok(ApprovalSignal::default());
        };
        let scope = if id.is_empty() { "new-session" } else { id };
        runtime
            .authorize_with_signal(
                window,
                operation,
                &[
                    PermissionRequirement::interface("media"),
                    resource("media", operation, scope),
                ],
            )
            .map_err(|status| approval_failure(status, "user-denied"))
    }

    fn handle_owned_session(
        &mut self,
        owner: &str,
        operation: &str,
        id: &str,
        message: &Value,
        send: &mut SendMessage<'_>,
    ) {
        let Some(entry) = self.sessions.get_mut(id) else {
            return;
        };
        let snapshot = &mut entry.snapshot;
        let window = &snapshot.window_id;
        if window != owner || Self::authorize(self.runtime.as_ref(), owner, operation, id).is_err()
        {
            return;
        }
        match operation {
            "media.session.destroy" => self.end(id, MediaReason::Destroyed, true, send),
            "media.session.update" => {
                let Ok(metadata) = MediaMetadata::deserialize(&message["metadata"]) else {
                    return;
                };
                snapshot
                    .metadata
                    .get_or_insert_with(Default::default)
                    .merge(metadata);
                if let Some(update) = &mut self.options.on_session_update {
                    update(snapshot);
                }
                self.refresh(id);
                self.changed();
            }
            "media.command" if snapshot.owner == MediaPlaybackOwner::Shell => {
                if let Ok(action) = MediaAction::deserialize(&message["action"]) {
                    self.command_session(
                        id,
                        MediaPlaybackCommand::new(action, message["value"].as_f64()),
                        send,
                    );
                }
            }
            "media.state" if snapshot.owner == MediaPlaybackOwner::Napplet => {
                if let Some(state) = MediaPlaybackState::from_wire(message) {
                    let actions = snapshot.actions.clone();
                    self.publish(id, state, actions, send);
                }
            }
            "media.capabilities" if snapshot.owner == MediaPlaybackOwner::Napplet => {
                snapshot.actions = wire_actions(&message["actions"]);
                if let Some(changed) = &mut self.options.on_capabilities {
                    changed(snapshot);
                }
                send(
                    window,
                    json!({"type":"media.controls","sessionId":id,"controls":snapshot.actions}),
                );
                self.refresh(id);
                self.changed();
            }
            _ => {}
        }
    }

    fn poll_events(&mut self, send: &mut SendMessage<'_>) {
        for (window, message) in self.outbox.drain(..) {
            send(&window, message);
        }
        while let Ok((id, signal, event)) = self.rx.try_recv() {
            if signal.aborted() {
                continue;
            }
            match event {
                Event::Open(open) => {
                    if let Some(pending) = self.pending.shift_remove(&id) {
                        if let Some(result) = open().transpose() {
                            self.finish(pending, result, send);
                        } else {
                            self.pending.insert(id, pending);
                        }
                    }
                }
                Event::Changed(state, actions) => self.publish(&id, state, actions, send),
                Event::Command(command) => {
                    self.command_session(&id, command, send);
                }
                Event::Focus(focused) => self.focus(&id, focused, send),
                Event::Retire(reason) => {
                    if let Some(pending) = self.pending.shift_remove(&id) {
                        self.finish(pending, Err("backend exited during open".into()), send);
                    } else {
                        self.end(&id, reason, true, send);
                    }
                }
            }
        }
    }

    fn release(&mut self, window: Option<&str>, failure: Option<&str>) {
        let matches = |owner: &str| window.is_none_or(|id| id == owner);
        let mut replies = Vec::new();
        self.pending.retain(|_, pending| {
            let owner = &pending.snapshot.window_id;
            if !matches(owner) {
                return true;
            }
            pending.controls.signal.cancel();
            if let Some(error) = failure {
                replies.push((
                    owner.clone(),
                    creation_failure(&pending.request_id, Some(pending.snapshot.owner), error),
                ));
            }
            false
        });
        let retiring: Vec<_> = self
            .sessions
            .iter()
            .filter(|(_, entry)| matches(&entry.snapshot.window_id))
            .map(|(id, _)| id.clone())
            .collect();
        for id in retiring {
            self.end(
                &id,
                MediaReason::Policy,
                failure.is_some(),
                &mut |window, message| {
                    replies.push((window.into(), message));
                },
            );
        }
        self.outbox.extend(replies);
    }

    /// Stop every output and reject pending opens. Draining a stand-alone
    /// handler after destruction returns final responses for live windows.
    pub fn destroy(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        self.wake.attach(None);
        self.release(None, Some("media service unavailable"));
        self.used.clear();
        self.handle.clear();
        if let Some(backend) = &mut self.options.playback {
            backend.on_unregistered();
        }
        self.runtime = None;
    }
}

impl ServiceHandler for MediaService {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("media", "1.2.0")
    }

    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        self.wake.attach(Some(&context));
        if let Some(backend) = &mut self.options.playback {
            backend.on_registered(context.clone());
        }
        self.runtime = Some(context);
    }

    fn handle_message(&mut self, window: &str, message: &Value, reply: &mut dyn FnMut(Value)) {
        let operation = message["type"].as_str().unwrap_or_default();
        if self.closed
            || !matches!(
                operation,
                "media.session.create"
                    | "media.session.update"
                    | "media.session.destroy"
                    | "media.command"
                    | "media.state"
                    | "media.capabilities"
            )
        {
            return;
        }
        let id = message["sessionId"].as_str().unwrap_or_default();
        if operation != "media.session.create" {
            self.handle_owned_session(window, operation, id, message, &mut |_, value| reply(value));
            return;
        }
        let signal = match Self::authorize(self.runtime.as_ref(), window, operation, id) {
            Ok(signal) => signal,
            Err(error) => {
                reply(creation_failure(
                    message["id"].as_str().unwrap_or_default(),
                    None,
                    error,
                ));
                return;
            }
        };
        if let Some(target) = self
            .runtime
            .as_ref()
            .and_then(|runtime| runtime.endpoint(window))
        {
            self.targets.insert(window.into(), target);
        }
        self.create(window, message, signal, &mut |_, value| reply(value));
    }

    fn drain_messages(&mut self, send: &mut dyn FnMut(&str, Value)) {
        self.wake.begin_drain();
        let mut replies = Vec::new();
        self.poll_events(&mut |window, message| replies.push((window.to_owned(), message)));
        for (window, message) in replies {
            if let Some(endpoint) = self.targets.get(&window) {
                if message["type"] == "media.session.create.result" {
                    endpoint.reply(message);
                } else {
                    endpoint.push(message);
                }
            } else {
                send(&window, message);
            }
        }
    }

    fn on_window_destroyed(&mut self, window: &str) {
        self.targets.remove(window);
        self.release(Some(window), None);
        self.used.retain(|_, owner| owner != window);
        self.outbox.retain(|(owner, _)| owner != window);
    }

    fn on_permission_revoked(&mut self, window: &str) {
        self.release(Some(window), Some("permission revoked"));
    }

    fn on_capability_revoked(&mut self, window: &str, capability: Option<&str>) {
        if capability.is_none() || capability == Some("media:control") {
            self.on_permission_revoked(window);
        }
    }

    fn on_unregistered(&mut self) {
        self.destroy();
    }
}

impl Drop for MediaService {
    fn drop(&mut self) {
        self.destroy();
    }
}
