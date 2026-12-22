use super::playback::Output;
use super::*;
use serde_json::Value;

pub(super) struct Pending {
    pub(super) snapshot: MediaSessionSnapshot,
    pub(super) controls: MediaControls,
    pub(super) request_id: String,
    live: bool,
}

pub(super) fn creation_failure(id: &str, owner: Option<MediaPlaybackOwner>, error: &str) -> Value {
    let mut reply = json!({"type":"media.session.create.result","id":id,"error":error});
    if let Some(owner) = owner {
        reply["owner"] = json!(owner);
    }
    reply
}

fn metadata(message: &Value) -> Option<MediaMetadata> {
    let mut metadata = MediaMetadata::deserialize(&message["metadata"]).ok()?;
    metadata.duration = metadata.duration.filter(|duration| *duration >= 0.0);
    Some(metadata)
}

fn context(message: &Value) -> Option<MediaSessionContext> {
    let mut context = MediaSessionContext::deserialize(&message["context"]).ok()?;
    if let Some(links) = &mut context.links {
        links.retain(|link| matches!(link.rel.as_str(), "live-chat" | "source-event"));
    }
    Some(context)
}

impl MediaService {
    fn canonical_id(&mut self, window: &str, request: &Value) -> String {
        let mut id = request["sessionId"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_owned();
        while id.is_empty() || self.used.contains_key(&id) {
            self.counter += 1;
            id = format!("media-{}", self.counter);
        }
        self.used.insert(id.clone(), window.to_owned());
        id
    }

    fn prepare(
        &mut self,
        window: &str,
        request: &Value,
        owner: MediaPlaybackOwner,
    ) -> Result<MediaSessionCreateOptions, &'static str> {
        let active = self
            .sessions
            .values()
            .filter(|entry| entry.snapshot.window_id == window)
            .count();
        let pending = self
            .pending
            .values()
            .filter(|entry| entry.snapshot.window_id == window)
            .count();
        if active + pending >= self.options.max_sessions_per_window {
            return Err("session limit exceeded");
        }
        let source = MediaSourceRef::deserialize(&request["source"]).ok();
        if owner == MediaPlaybackOwner::Shell {
            if source.is_none() {
                return Err("missing source");
            }
            if self.options.playback.is_none() {
                return Err("unsupported owner mode");
            }
        }
        Ok(MediaSessionCreateOptions {
            owner,
            source,
            session_id: self.canonical_id(window, request),
            metadata: metadata(request),
            context: context(request),
            capabilities: wire_actions(&request["capabilities"]),
            autoplay: request["autoplay"] == true,
            live: request["live"] == true,
        })
    }

    pub(super) fn create(
        &mut self,
        window: &str,
        request: &Value,
        signal: ApprovalSignal,
        send: &mut SendMessage<'_>,
    ) {
        let id = request["id"].as_str().unwrap_or_default();
        let Ok(owner) = MediaPlaybackOwner::deserialize(&request["owner"]) else {
            send(window, creation_failure(id, None, "missing owner"));
            return;
        };
        let options = match self.prepare(window, request, owner) {
            Ok(options) => options,
            Err(error) => {
                send(window, creation_failure(id, Some(owner), error));
                return;
            }
        };
        let session_id = options.session_id.clone();
        let controls = MediaControls {
            session_id: session_id.clone(),
            signal: signal.clone(),
            tx: self.tx.clone(),
            wake: self.wake.clone(),
        };
        let snapshot = MediaSessionSnapshot {
            owner,
            session_id: session_id.clone(),
            window_id: window.into(),
            metadata: options.metadata.clone(),
            context: options.context.clone(),
            state: None,
            actions: options.capabilities.clone(),
        };
        let pending = Pending {
            snapshot,
            request_id: id.into(),
            controls: controls.clone(),
            live: options.live,
        };
        if let (MediaPlaybackOwner::Shell, Some(backend)) = (owner, &mut self.options.playback) {
            match backend.open(window, &options, signal, MediaPlaybackEvents(controls)) {
                Ok(Some(output)) => self.finish(pending, Ok(Output(output)), send),
                Ok(None) => {
                    self.pending.insert(session_id, pending);
                }
                Err(reason) => self.finish(pending, Err(reason), send),
            }
        } else {
            self.accept(pending, None, send);
        }
    }

    pub(super) fn finish(
        &mut self,
        mut pending: Pending,
        output: Result<Output, String>,
        send: &mut SendMessage<'_>,
    ) {
        let Ok(output) = output else {
            pending.controls.signal.cancel();
            send(
                &pending.snapshot.window_id,
                creation_failure(
                    &pending.request_id,
                    Some(pending.snapshot.owner),
                    "source unavailable or autoplay denied",
                ),
            );
            return;
        };
        pending.snapshot.state = Some(output.0.state().normalized());
        pending.snapshot.actions = normalize_actions(output.0.actions());
        if pending.live {
            pending.snapshot.actions.retain(|a| *a != MediaAction::Seek);
        }
        self.accept(pending, Some(output), send);
    }

    fn accept(&mut self, pending: Pending, output: Option<Output>, send: &mut SendMessage<'_>) {
        let Pending {
            snapshot,
            controls,
            request_id,
            live,
        } = pending;
        let id = snapshot.session_id.clone();
        let window = snapshot.window_id.clone();
        let owner = snapshot.owner;
        self.sessions.insert(
            id.clone(),
            Session {
                snapshot,
                controls,
                output,
                live,
                focus_lost: false,
                may_resume: false,
                expected: None,
            },
        );
        send(
            &window,
            json!({"type":"media.session.create.result","id":request_id,"owner":owner,"sessionId":id}),
        );
        self.activate(Some(id.clone()));
        let snapshot = &self.sessions[&id].snapshot;
        Self::capabilities(snapshot, send);
        if let Some(state) = &snapshot.state {
            Self::send_state(snapshot, state, send);
            if let Some(changed) = &mut self.options.on_state {
                changed(snapshot);
            }
        }
        if let Some(created) = &mut self.options.on_session_create {
            created(snapshot);
        }
        self.changed();
    }
}
