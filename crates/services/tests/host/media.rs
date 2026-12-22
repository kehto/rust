use super::{approval::scoped_runtime, dispatch};
use kehto_runtime::{ApprovalSignal, ServiceHandler};
use kehto_services::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct Backend {
    pending: bool,
    failed: bool,
    callbacks: Arc<Mutex<Vec<MediaPlaybackEvents>>>,
    outputs: Arc<Mutex<Vec<Value>>>,
}

impl Backend {
    fn callback(&self, index: usize) -> MediaPlaybackEvents {
        self.callbacks.lock().unwrap()[index].clone()
    }
    fn player(&self) -> Box<dyn MediaPlayback> {
        Box::new(Player(self.clone()))
    }
    fn handler(&self) -> MediaService {
        create_media_service(MediaServiceOptions {
            playback: Some(Box::new(self.clone())),
            ..Default::default()
        })
    }
}

impl MediaPlaybackBackend for Backend {
    fn open(
        &mut self,
        window: &str,
        options: &MediaSessionCreateOptions,
        signal: ApprovalSignal,
        events: MediaPlaybackEvents,
    ) -> MediaOpenResult {
        assert_eq!(window, "editor");
        assert!(!signal.aborted());
        assert_eq!(options.owner, MediaPlaybackOwner::Shell);
        assert!(options.source.is_some());
        self.callbacks.lock().unwrap().push(events);
        if self.failed {
            return Err("private backend details".into());
        }
        Ok((!self.pending).then(|| self.player()))
    }
}

struct Player(Backend);
impl MediaPlayback for Player {
    fn state(&self) -> MediaPlaybackState {
        MediaPlaybackState::new(MediaStatus::Playing)
    }
    fn actions(&self) -> Vec<MediaAction> {
        vec![
            MediaAction::Play,
            MediaAction::Pause,
            MediaAction::Seek,
            MediaAction::Volume,
        ]
    }
    fn command(&mut self, command: MediaPlaybackCommand) {
        self.0.outputs.lock().unwrap().push(json!(command));
    }
    fn destroy(&mut self) {
        self.0.outputs.lock().unwrap().push(json!("destroyed"));
    }
    fn element(&self) -> Option<MediaElement> {
        Some(Arc::new("video-output"))
    }
}

fn create(owner: &str) -> Value {
    json!({"type":"media.session.create","id":"c1","owner":owner,"sessionId":" tune ","source":{"url":"https://example.com/song.mp3"},
        "capabilities":["play","not-an-action","pause","play"],"metadata":{"title":"Night","duration":120,"artwork":{"url":"https://example.com/album.jpg"}},
        "context":{"label":"Favorites","links":[{"rel":"live-chat"},{"rel":"unknown"}]}})
}

fn state(status: &str, reason: &str) -> Value {
    json!({"type":"media.state","sessionId":"tune","status":status,"reason":reason,"volume":2,"duration":-2,"position":1.5})
}

fn command(action: &str, value: Value) -> Value {
    json!({"type":"media.command","sessionId":"tune","action":action,"value":value,"reason":"focus-gained"})
}

fn destroy() -> Value {
    json!({"type":"media.session.destroy","sessionId":"tune"})
}

fn drain(service: &mut MediaService) -> Vec<Value> {
    let mut messages = vec![];
    service.drain_messages(&mut |window, reply| {
        assert_eq!(window, "editor");
        messages.push(reply);
    });
    messages
}

#[test]
fn shell_output_is_authoritative_and_stops_before_terminal_delivery() {
    let backend = Backend::default();
    let mut service = backend.handler();
    let view = service.handle();
    let changes = Arc::new(Mutex::new(Vec::new()));
    let output = changes.clone();
    let sub = view.subscribe(move |sessions| output.lock().unwrap().push(sessions.len()));
    let responses = dispatch(&mut service, "editor", create("shell"));
    assert_eq!(
        responses[0],
        json!({"type":"media.session.create.result","id":"c1","sessionId":"tune","owner":"shell"})
    );
    assert_eq!(responses[1]["type"], "media.capabilities");
    assert_eq!(
        responses[2]["controls"],
        json!(["play", "pause", "seek", "volume"])
    );
    assert_eq!(
        responses[3],
        json!({"type":"media.state","sessionId":"tune","status":"playing"})
    );
    assert_eq!(
        view.get_element("tune").unwrap().downcast_ref::<&str>(),
        Some(&"video-output")
    );
    let event = backend.callback(0);
    for msg in [
        state("stopped", "ended"),
        json!({"type":"media.capabilities","sessionId":"tune","actions":[]}),
        command("seek", json!(-1)),
        command("volume", json!(1.1)),
        command("next", Value::Null),
        command("seek", Value::Null),
    ] {
        assert!(dispatch(&mut service, "editor", msg).is_empty());
    }
    assert!(dispatch(&mut service, "intruder", command("pause", Value::Null)).is_empty());
    assert!(backend.outputs.lock().unwrap().is_empty());
    dispatch(&mut service, "editor", command("seek", json!(12.5)));
    assert_eq!(
        *backend.outputs.lock().unwrap(),
        [json!({"action":"seek","value":12.5,"reason":"user"})]
    );
    let mut completed = MediaPlaybackState::new(MediaStatus::Stopped);
    completed.reason = Some(MediaReason::Ended);
    completed.volume = Some(0.75);
    completed.duration = Some(120.0);
    completed.position = Some(120.0);
    assert!(event.changed(completed, vec![MediaAction::Play]));
    let updates = drain(&mut service);
    assert_eq!(updates[0]["reason"], "ended");
    assert_eq!(updates[1]["actions"], json!(["play"]));
    assert_eq!(updates[2]["controls"], json!(["play"]));
    assert_eq!(view.get_sessions().len(), 1);
    let controls = view.controls("tune").unwrap();
    assert!(!view.command("tune", MediaPlaybackCommand::new(MediaAction::Pause, None)));
    assert!(view.command("tune", MediaPlaybackCommand::new(MediaAction::Play, None)));
    assert!(drain(&mut service).is_empty());
    assert_eq!(backend.outputs.lock().unwrap()[1]["action"], "play");
    let mut terminal = vec![];
    service.handle_message("editor", &destroy(), &mut |message| {
        assert_eq!(backend.outputs.lock().unwrap()[2], "destroyed");
        terminal.push(message);
    });
    assert_eq!(
        terminal,
        [json!({"type":"media.session.ended","sessionId":"tune","reason":"destroyed"})]
    );
    assert!(!controls.command(MediaPlaybackCommand::new(MediaAction::Play, None)));
    assert!(!event.exited(Some(MediaReason::Ended)));
    assert!(dispatch(&mut service, "editor", destroy()).is_empty());
    assert!(view.get_sessions().is_empty());
    assert_eq!(*changes.lock().unwrap(), [0, 1, 1, 0]);
    drop(sub);
    service.destroy();
    assert!(dispatch(&mut service, "editor", create("napplet")).is_empty());
}

#[test]
fn pending_opens_reserve_ids_and_teardown_stops_late_outputs() {
    let backend = Backend {
        pending: true,
        ..Default::default()
    };
    let mut service = create_media_service(MediaServiceOptions {
        playback: Some(Box::new(backend.clone())),
        max_sessions_per_window: 2,
        ..Default::default()
    });
    for _ in 0..2 {
        assert!(dispatch(&mut service, "editor", create("shell")).is_empty());
    }
    assert_eq!(
        dispatch(&mut service, "editor", create("shell"))[0]["error"],
        "session limit exceeded"
    );
    assert!(backend.callback(1).opened(Ok(backend.player())));
    assert_eq!(drain(&mut service)[0]["sessionId"], "media-1");
    service.on_capability_revoked("editor", Some("state:read"));
    assert!(drain(&mut service).is_empty());
    service.on_capability_revoked("editor", Some("media:control"));
    let effects = drain(&mut service);
    assert_eq!(effects[0]["error"], "permission revoked");
    assert_eq!(effects[1]["reason"], "policy");
    assert!(!backend.callback(0).opened(Ok(backend.player())));
    assert_eq!(*backend.outputs.lock().unwrap(), ["destroyed", "destroyed"]);
    assert!(dispatch(&mut service, "editor", create("shell")).is_empty());
    assert!(backend.callback(2).opened(Err("blocked".into())));
    let failed = drain(&mut service);
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0]["error"], "source unavailable or autoplay denied");
    dispatch(&mut service, "editor", create("shell"));
    service.on_window_destroyed("intruder");
    service.on_window_destroyed("editor");
    assert!(!backend.callback(3).opened(Ok(backend.player())));
    assert!(drain(&mut service).is_empty());
    dispatch(&mut service, "editor", create("shell"));
    service.on_unregistered();
    assert_eq!(drain(&mut service)[0]["error"], "media service unavailable");
    assert!(!backend.callback(4).opened(Ok(backend.player())));
}

#[test]
fn applet_owned_state_and_context_are_filtered_without_fetching_advisory_sources() {
    let backend = Backend::default();
    let mut service = backend.handler();
    dispatch(&mut service, "editor", create("napplet"));
    assert!(backend.callbacks.lock().unwrap().is_empty());
    assert!(dispatch(&mut service, "editor", command("play", Value::Null)).is_empty());
    dispatch(&mut service, "editor", state("unrecognized", "ended"));
    assert!(service.get_sessions()[0].state.is_none());
    dispatch(&mut service, "editor", state("paused", "unrecognized"));
    dispatch(
        &mut service,
        "editor",
        json!({"type":"media.session.update","sessionId":"tune","metadata":{"artist":"Ada","duration":-3}}),
    );
    let snapshot = &service.get_sessions()[0];
    assert_eq!(
        json!(snapshot.state),
        json!({"status":"paused","position":1.5})
    );
    let metadata = snapshot.metadata.as_ref().unwrap();
    assert_eq!(metadata.title.as_deref(), Some("Night"));
    assert_eq!(metadata.artist.as_deref(), Some("Ada"));
    assert_eq!(metadata.duration, Some(120.0));
    assert_eq!(
        snapshot
            .context
            .as_ref()
            .unwrap()
            .links
            .as_ref()
            .unwrap()
            .len(),
        1
    );
    assert!(
        dispatch(
            &mut service,
            "editor",
            json!({"type":"media.session.update","sessionId":"tune","metadata":false})
        )
        .is_empty()
    );
    assert!(service.command("tune", MediaPlaybackCommand::new(MediaAction::Play, None)));
    assert_eq!(
        drain(&mut service),
        [json!({"type":"media.command","sessionId":"tune","action":"play","reason":"user"})]
    );
    assert!(service.retire("tune", MediaReason::Preempted));
    assert_eq!(drain(&mut service)[0]["reason"], "preempted");
    assert!(service.get_sessions().is_empty());
}

#[test]
fn focus_resumes_only_prior_playing_output_that_has_not_been_superseded() {
    let mut service = create_media_service(MediaServiceOptions::default());
    dispatch(&mut service, "editor", create("napplet"));
    for resume in ["automatic", "user", "error"] {
        dispatch(&mut service, "editor", state("playing", "user"));
        assert!(service.set_audio_focus("tune", false));
        assert!(service.set_audio_focus("tune", false));
        let pause = drain(&mut service);
        assert_eq!(
            pause,
            [
                json!({"type":"media.command","sessionId":"tune","action":"pause","reason":"focus-lost"})
            ]
        );
        dispatch(&mut service, "editor", state("paused", "focus-lost"));
        if resume == "user" {
            service.command("tune", MediaPlaybackCommand::new(MediaAction::Pause, None));
            assert_eq!(drain(&mut service)[0]["reason"], "user");
        } else if resume == "error" {
            dispatch(&mut service, "editor", state("stopped", "error"));
        }
        service.set_audio_focus("tune", true);
        let resumed = drain(&mut service);
        if resume == "automatic" {
            assert_eq!(
                resumed,
                [
                    json!({"type":"media.command","sessionId":"tune","action":"play","reason":"focus-gained"})
                ]
            );
        } else {
            assert!(resumed.is_empty());
        }
    }
    service.set_audio_focus("tune", false);
    assert!(drain(&mut service).is_empty());
    assert_eq!(
        dispatch(&mut service, "editor", state("playing", "user"))[0]["reason"],
        "policy"
    );
    assert!(!service.set_audio_focus("tune", true));
    service.on_window_destroyed("editor");
    dispatch(&mut service, "editor", create("napplet"));
    dispatch(&mut service, "editor", state("playing", "user"));
    dispatch(
        &mut service,
        "editor",
        json!({"type":"media.capabilities","sessionId":"tune","actions":[]}),
    );
    service.set_audio_focus("tune", false);
    assert_eq!(drain(&mut service)[0]["reason"], "policy");
}

#[test]
fn live_playback_suppresses_seek_and_propagates_focus_and_backend_exit() {
    let backend = Backend::default();
    let mut service = backend.handler();
    let mut request = create("shell");
    request["live"] = true.into();
    assert_eq!(
        dispatch(&mut service, "editor", request)[1]["actions"],
        json!(["play", "pause", "volume"])
    );
    let output = backend.callback(0);
    for (focus, status, reason) in [
        (false, MediaStatus::Paused, "focus-lost"),
        (true, MediaStatus::Playing, "focus-gained"),
    ] {
        service.set_audio_focus("tune", focus);
        assert!(drain(&mut service).is_empty());
        assert_eq!(
            backend.outputs.lock().unwrap().last().unwrap()["reason"],
            reason
        );
        output.changed(
            MediaPlaybackState::new(status),
            vec![
                MediaAction::Play,
                MediaAction::Pause,
                MediaAction::Volume,
                MediaAction::Seek,
            ],
        );
        let reports = drain(&mut service);
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0]["reason"], reason);
    }
    assert!(output.exited(None));
    assert_eq!(drain(&mut service)[0]["reason"], "backend-exited");
}

#[test]
fn scoped_runtime_delivers_deferred_creation_before_state_and_never_touches_denied_output() {
    for granted in [false, true] {
        let backend = Backend {
            pending: true,
            ..Default::default()
        };
        let mut runtime = scoped_runtime(&["media"], granted);
        runtime.register_service("media", backend.handler());
        let reply = runtime.handle_message("editor", &create("shell"));
        if granted {
            assert!(reply.is_empty());
            assert!(backend.callback(0).opened(Ok(backend.player())));
            let responses = runtime.poll();
            assert_eq!(responses[0].message["type"], "media.session.create.result");
            assert_eq!(responses[1].message["type"], "media.capabilities");
            assert_eq!(responses[2].message["type"], "media.controls");
            assert_eq!(responses[3].message["type"], "media.state");
            assert!(backend.callback(0).exited(Some(MediaReason::Error)));
            assert_eq!(runtime.poll()[0].message["reason"], "error");
        } else {
            assert_eq!(
                reply[0].message,
                json!({"type":"media.session.create.result","id":"c1","error":"user-denied"})
            );
            assert!(backend.callbacks.lock().unwrap().is_empty());
        }
    }
}

#[test]
fn rejected_creation_never_retires_and_invalid_commands_remain_silent() {
    let backend = Backend {
        failed: true,
        ..Default::default()
    };
    let mut service = backend.handler();
    let result = dispatch(&mut service, "editor", create("shell"));
    assert_eq!(result.len(), 1);
    assert_eq!(result[0]["error"], "source unavailable or autoplay denied");
    assert!(drain(&mut service).is_empty());
    assert!(
        !backend
            .callback(0)
            .changed(MediaPlaybackState::new(MediaStatus::Paused), vec![])
    );
    assert!(!valid_media_command(
        &MediaPlaybackCommand::new(MediaAction::Seek, Some(f64::NAN)),
        &[MediaAction::Seek]
    ));
    assert!(valid_media_command(
        &MediaPlaybackCommand::new(MediaAction::Volume, Some(0.5)),
        &[MediaAction::Volume]
    ));
}

#[derive(Clone, Default)]
struct Surface(Arc<Mutex<Vec<Value>>>);

impl HostMediaBridge for Surface {
    fn set_active_session(&mut self, active: Option<MediaControls>, actions: &[MediaAction]) {
        self.0.lock().unwrap().push(
            json!({"active":active.as_ref().map(MediaControls::session_id),"actions":actions}),
        );
    }
    fn set_metadata(&mut self, id: &str, metadata: &MediaMetadata) {
        assert!(metadata.artwork.is_none());
        self.0
            .lock()
            .unwrap()
            .push(json!({"id":id,"title":metadata.title}));
    }
    fn set_playback_state(&mut self, id: &str, status: MediaStatus) {
        self.0
            .lock()
            .unwrap()
            .push(json!({"id":id,"status":status}));
    }
}

fn observer(log: &Arc<Mutex<Vec<String>>>, kind: &'static str) -> Option<MediaSessionHook> {
    let log = log.clone();
    Some(Box::new(move |snapshot| {
        log.lock()
            .unwrap()
            .push(format!("{} {kind}", snapshot.session_id))
    }))
}

#[test]
fn active_session_switches_on_play_and_controls_cannot_be_replayed() {
    let surface = Surface::default();
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut handler = create_media_service(MediaServiceOptions {
        host_bridge: Some(Box::new(surface.clone())),
        playback: Some(Box::new(Backend::default())),
        on_session_create: observer(&log, "start"),
        on_session_destroy: observer(&log, "end"),
        on_session_update: observer(&log, "metadata"),
        on_capabilities: observer(&log, "controls"),
        on_state: observer(&log, "state"),
        ..Default::default()
    });
    let ui = handler.handle();
    dispatch(&mut handler, "editor", create("napplet"));
    dispatch(
        &mut handler,
        "editor",
        json!({"type":"media.session.create","id":"r","owner":"shell","source":{"url":"https://example.com/song.mp3"},"context":{"label":"Album"}}),
    );
    assert_eq!(surface.0.lock().unwrap().last().unwrap()["id"], "media-1");
    dispatch(&mut handler, "editor", state("playing", "user"));
    assert_eq!(surface.0.lock().unwrap().last().unwrap()["id"], "tune");
    dispatch(
        &mut handler,
        "editor",
        json!({"type":"media.session.update","sessionId":"tune","metadata":{"title":"Night 2"}}),
    );
    dispatch(
        &mut handler,
        "editor",
        json!({"type":"media.capabilities","sessionId":"tune","actions":["play","pause"]}),
    );
    assert!(ui.set_audio_focus("tune", false));
    assert_eq!(drain(&mut handler)[0]["reason"], "focus-lost");
    assert!(ui.retire("tune", MediaReason::User));
    assert!(ui.command("tune", MediaPlaybackCommand::new(MediaAction::Play, None)));
    assert_eq!(drain(&mut handler).len(), 1);
    assert_eq!(surface.0.lock().unwrap().last().unwrap()["id"], "media-1");
    assert!(!handler.command("tune", MediaPlaybackCommand::new(MediaAction::Play, None)));
    assert!(!handler.retire("tune", MediaReason::Destroyed));
    assert!(!handler.set_audio_focus("tune", true));
    handler.on_window_destroyed("editor");
    assert!(surface.0.lock().unwrap().last().unwrap()["active"].is_null());
    assert_eq!(
        *log.lock().unwrap(),
        [
            "tune start",
            "media-1 state",
            "media-1 start",
            "tune state",
            "tune metadata",
            "tune controls",
            "tune end",
            "media-1 end"
        ]
    );
}

#[test]
fn decoder_events_before_open_have_no_session_authority() {
    let backend = Backend {
        pending: true,
        ..Default::default()
    };
    let mut service = backend.handler();
    dispatch(&mut service, "editor", create("shell"));
    let event = backend.callback(0);
    event.changed(MediaPlaybackState::new(MediaStatus::Buffering), vec![]);
    assert!(drain(&mut service).is_empty());
    assert!(service.get_sessions().is_empty());
    event.opened(Ok(backend.player()));
    assert_eq!(
        drain(&mut service)[0]["type"],
        "media.session.create.result"
    );
    assert!(service.handle().set_audio_focus("tune", false));
    service.on_window_destroyed("editor");
    dispatch(&mut service, "editor", create("napplet"));
    assert!(drain(&mut service).is_empty());
}

#[test]
fn closing_an_inactive_window_discards_its_queued_host_commands() {
    let mut service = create_media_service(MediaServiceOptions::default());
    dispatch(&mut service, "editor", create("napplet"));
    dispatch(&mut service, "reader", create("napplet"));
    assert!(service.command("tune", MediaPlaybackCommand::new(MediaAction::Play, None)));
    service.on_window_destroyed("editor");
    assert!(drain(&mut service).is_empty());
    assert_eq!(service.get_sessions()[0].window_id, "reader");
}
