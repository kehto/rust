use super::handle::Display;
use super::*;

impl MediaService {
    fn apply_control(&mut self, operation: impl FnOnce(&mut Self, &mut SendMessage<'_>)) {
        let mut outbox = std::mem::take(&mut self.outbox);
        operation(self, &mut |window, message| {
            outbox.push((window.into(), message))
        });
        self.outbox = outbox;
    }

    /// Issue a user command immediately, subject to current capabilities.
    pub fn command(&mut self, id: &str, mut command: MediaPlaybackCommand) -> bool {
        command.reason = Some(MediaReason::User);
        let mut issued = false;
        self.apply_control(|service, send| {
            issued = service.command_session(id, command, send);
        });
        issued
    }

    /// Permanently remove a live session. Duplicate requests have no effect.
    pub fn retire(&mut self, id: &str, reason: MediaReason) -> bool {
        let existed = self.sessions.contains_key(id);
        self.apply_control(|service, send| service.end(id, reason, true, send));
        existed
    }

    /// Withdraw or restore output authority for an existing session.
    pub fn set_audio_focus(&mut self, id: &str, focused: bool) -> bool {
        let existed = self.sessions.contains_key(id);
        self.apply_control(|service, send| service.focus(id, focused, send));
        existed
    }

    pub(super) fn changed(&self) {
        self.handle.changed(self.sessions.values().map(|session| {
            Display {
                snapshot: session.snapshot.clone(),
                controls: session.controls.clone(),
                element: session
                    .output
                    .as_ref()
                    .and_then(|playback| playback.0.element()),
            }
        }));
    }

    pub(super) fn refresh(&mut self, id: &str) {
        if self.active.as_deref() == Some(id) {
            self.activate(Some(id.to_owned()));
        }
    }

    pub(super) fn activate(&mut self, id: Option<String>) {
        self.active = id;
        let Some(bridge) = &mut self.options.host_bridge else {
            return;
        };
        let Some(active) = self.active.as_ref().and_then(|id| self.sessions.get(id)) else {
            bridge.set_active_session(None, &[]);
            return;
        };
        let snapshot = &active.snapshot;
        bridge.set_active_session(Some(active.controls.clone()), &snapshot.actions);
        if let Some(mut metadata) = snapshot.metadata.clone() {
            metadata.artwork = None;
            bridge.set_metadata(&snapshot.session_id, &metadata);
        }
        if let Some(state) = &snapshot.state {
            bridge.set_playback_state(&snapshot.session_id, state.status);
        }
    }

    pub(super) fn capabilities(snapshot: &MediaSessionSnapshot, send: &mut SendMessage<'_>) {
        if snapshot.owner == MediaPlaybackOwner::Shell {
            send(
                &snapshot.window_id,
                json!({"type":"media.capabilities","sessionId":snapshot.session_id,"actions":snapshot.actions}),
            );
        }
        send(
            &snapshot.window_id,
            json!({"type":"media.controls","sessionId":snapshot.session_id,"controls":snapshot.actions}),
        );
    }

    pub(super) fn send_state(
        snapshot: &MediaSessionSnapshot,
        state: &MediaPlaybackState,
        send: &mut SendMessage<'_>,
    ) {
        let mut message = json!(state);
        message["type"] = "media.state".into();
        message["sessionId"] = snapshot.session_id.clone().into();
        send(&snapshot.window_id, message);
    }

    pub(super) fn end(
        &mut self,
        id: &str,
        reason: MediaReason,
        notify: bool,
        send: &mut SendMessage<'_>,
    ) {
        let Some(session) = self.sessions.shift_remove(id) else {
            return;
        };
        // Stop dispatch and output before publishing terminal state. Queued
        // callbacks also carry this signal, even across a window-ID reuse.
        session.controls.signal.cancel();
        drop(session.output);
        if let Some(bridge) = &mut self.options.host_bridge {
            bridge.destroy_session(id);
        }
        if self.active.as_deref() == Some(id) {
            self.activate(self.sessions.last().map(|(key, _)| key.clone()));
        }
        if notify {
            send(
                &session.snapshot.window_id,
                json!({"type":"media.session.ended","sessionId":id,"reason":reason}),
            );
        }
        if let Some(destroyed) = &mut self.options.on_session_destroy {
            destroyed(&session.snapshot);
        }
        self.changed();
    }

    pub(super) fn publish(
        &mut self,
        id: &str,
        state: MediaPlaybackState,
        actions: Vec<MediaAction>,
        send: &mut SendMessage<'_>,
    ) {
        let Some(session) = self.sessions.get_mut(id) else {
            return;
        };
        let mut state = state.normalized();
        let playing = state.status == MediaStatus::Playing;
        if playing && session.focus_lost {
            self.end(id, MediaReason::Policy, true, send);
            return;
        }
        let snapshot = &mut session.snapshot;
        // A shell backend may report only native status. Supply a reason
        // for the pending focus transition without overriding user action.
        if snapshot.owner == MediaPlaybackOwner::Shell
            && let Some(expected) = session.expected
        {
            let matching = matches!(
                (expected, state.status),
                (MediaReason::FocusLost, MediaStatus::Paused)
                    | (MediaReason::FocusGained, MediaStatus::Playing)
            );
            if matching {
                state.reason.get_or_insert(expected);
                session.expected = None;
            }
        }
        if state.status == MediaStatus::Stopped
            || state.reason == Some(MediaReason::Error)
            || (state.status == MediaStatus::Paused && state.reason != Some(MediaReason::FocusLost))
        {
            session.may_resume = false;
            session.expected = None;
        }
        let mut actions = normalize_actions(actions);
        if session.live && snapshot.owner == MediaPlaybackOwner::Shell {
            actions.retain(|action| *action != MediaAction::Seek);
        }
        let capabilities_changed = snapshot.actions != actions;
        snapshot.actions = actions;
        snapshot.state = Some(state.clone());
        if snapshot.owner == MediaPlaybackOwner::Shell {
            Self::send_state(snapshot, &state, send);
            if capabilities_changed {
                Self::capabilities(snapshot, send);
            }
        }
        if let Some(changed) = &mut self.options.on_state {
            changed(snapshot);
        }
        if playing || self.active.as_deref() == Some(id) {
            self.activate(Some(id.into()));
        }
        self.changed();
    }

    pub(super) fn command_session(
        &mut self,
        id: &str,
        command: MediaPlaybackCommand,
        send: &mut SendMessage<'_>,
    ) -> bool {
        let Some(session) = self.sessions.get_mut(id) else {
            return false;
        };
        if !valid_media_command(&command, &session.snapshot.actions)
            || (session.focus_lost && command.action == MediaAction::Play)
        {
            return false;
        }
        if command.reason == Some(MediaReason::User)
            && matches!(
                command.action,
                MediaAction::Play | MediaAction::Pause | MediaAction::Stop
            )
        {
            session.may_resume = false;
            session.expected = None;
        }
        if let Some(output) = &mut session.output {
            output.0.command(command);
        } else {
            let mut message = json!(command);
            message["type"] = "media.command".into();
            message["sessionId"] = id.into();
            send(&session.snapshot.window_id, message);
        }
        true
    }

    pub(super) fn focus(&mut self, id: &str, focused: bool, send: &mut SendMessage<'_>) {
        let Some(session) = self.sessions.get_mut(id) else {
            return;
        };
        if focused != session.focus_lost {
            return;
        }
        session.focus_lost = !focused;
        let state = session.snapshot.state.as_ref();
        let (action, reason) = if focused {
            if !std::mem::take(&mut session.may_resume)
                || !state.is_some_and(|s| {
                    s.status == MediaStatus::Paused && s.reason == Some(MediaReason::FocusLost)
                })
                || !session.snapshot.actions.contains(&MediaAction::Play)
            {
                session.expected = None;
                return;
            }
            (MediaAction::Play, MediaReason::FocusGained)
        } else {
            if !state
                .is_some_and(|s| matches!(s.status, MediaStatus::Playing | MediaStatus::Buffering))
            {
                return;
            }
            if !session.snapshot.actions.contains(&MediaAction::Pause) {
                self.end(id, MediaReason::Policy, true, send);
                return;
            }
            session.may_resume = state.is_some_and(|s| s.status == MediaStatus::Playing);
            (MediaAction::Pause, MediaReason::FocusLost)
        };
        session.expected = Some(reason);
        self.command_session(
            id,
            MediaPlaybackCommand {
                action,
                value: None,
                reason: Some(reason),
            },
            send,
        );
    }
}
