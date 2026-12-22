use super::{approval::scoped_runtime, dispatch};
use kehto_runtime::{ApprovalSignal, ServiceHandler};
use kehto_services::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use url::Url;

#[derive(Default)]
struct Os {
    active: Vec<bool>,
    metadata: Option<MediaMetadataLike>,
    state: &'static str,
    actions: BTreeMap<&'static str, MediaSessionActionHandler>,
}

#[derive(Clone, Default)]
struct Surface(Arc<Mutex<Os>>);
impl MediaSessionTarget for Surface {
    fn set_active(&mut self, active: bool) {
        self.0.lock().unwrap().active.push(active);
    }
    fn set_metadata(&mut self, metadata: Option<MediaMetadataLike>) {
        self.0.lock().unwrap().metadata = metadata;
    }
    fn set_playback_state(&mut self, state: &'static str) {
        self.0.lock().unwrap().state = state;
    }
    fn set_action_handler(
        &mut self,
        action: &'static str,
        callback: Option<MediaSessionActionHandler>,
    ) {
        let mut os = self.0.lock().unwrap();
        if let Some(callback) = callback {
            os.actions.insert(action, callback);
        } else {
            os.actions.remove(action);
        }
    }
}

fn changes(handler: &mut MediaService) -> Vec<Value> {
    let mut changes = vec![];
    handler.drain_messages(&mut |window, reply| {
        assert_eq!(window, "editor");
        changes.push(reply);
    });
    changes
}

#[test]
fn maps_browser_controls_without_remote_artwork_and_disarms_inactive_callbacks() {
    let os = Surface::default();
    let mut media = create_media_service(MediaServiceOptions {
        host_bridge: Some(Box::new(create_browser_media_bridge(os.clone()))),
        ..Default::default()
    });
    let request = json!({"type":"media.session.create","id":"c","owner":"napplet","sessionId":"song",
        "metadata":{"title":"Night","artwork":{"url":"https://example.com/song.jpg"}},
        "capabilities":DEFAULT_MEDIA_ACTIONS});
    dispatch(&mut media, "editor", request);
    assert_eq!(
        os.0.lock().unwrap().metadata.as_ref().unwrap(),
        &MediaMetadataLike {
            title: "Night".into(),
            album: String::new(),
            artist: String::new()
        }
    );
    let handlers = os.0.lock().unwrap().actions.clone();
    for (name, expected) in [
        ("play", "play"),
        ("pause", "pause"),
        ("nexttrack", "next"),
        ("previoustrack", "prev"),
        ("seekto", "seek"),
    ] {
        handlers[name](Some(12.5));
        let output = changes(&mut media);
        assert_eq!(output[0]["action"], expected);
        assert_eq!(output[0].get("value").is_some(), expected == "seek");
    }
    for (status, mirrored) in [
        ("playing", "playing"),
        ("buffering", "paused"),
        ("paused", "paused"),
        ("stopped", "none"),
    ] {
        dispatch(
            &mut media,
            "editor",
            json!({"type":"media.state","sessionId":"song","status":status}),
        );
        assert_eq!(os.0.lock().unwrap().state, mirrored);
    }
    dispatch(
        &mut media,
        "editor",
        json!({"type":"media.session.create","id":"d","owner":"napplet","sessionId":"book","capabilities":["pause"]}),
    );
    assert!(os.0.lock().unwrap().metadata.is_none());
    assert_eq!(os.0.lock().unwrap().actions.len(), 1);
    handlers["play"](None);
    assert!(changes(&mut media).is_empty());
    assert!(media.retire("book", MediaReason::Destroyed));
    assert_eq!(os.0.lock().unwrap().actions.len(), 5);
    media.destroy();
    let os = os.0.lock().unwrap();
    assert_eq!(os.active, [true, false]);
    assert!(os.actions.is_empty());
    assert!(os.metadata.is_none());
}

#[test]
fn reference_player_formats_metadata_state_and_action_availability_then_unmounts() {
    let mut service = create_media_service(MediaServiceOptions::default());
    let rows = Arc::new(Mutex::new(Vec::new()));
    let output = rows.clone();
    let mounted = mount_media_player(&service, move |entries| *output.lock().unwrap() = entries);
    assert!(rows.lock().unwrap().is_empty());
    let options = json!({"type":"media.session.create","owner":"napplet","sessionId":"video",
        "metadata":{"artist":"Ada","album":"Night","duration":180},
        "context":{"label":"Music","detail":"Disc 2"},"capabilities":["play","pause","stop","next","seek","volume"]});
    dispatch(&mut service, "editor", options);
    let initial = rows.lock().unwrap()[0].clone();
    assert_eq!(initial.title, "Untitled media");
    assert_eq!(initial.detail, "Ada · Night · Music · Disc 2");
    assert_eq!(initial.status, "Ready · 0:00 / 3:00");
    assert_eq!(
        initial.buttons,
        [MediaAction::Play, MediaAction::Stop, MediaAction::Next]
    );
    assert!(initial.volume_enabled && initial.seek_enabled);
    assert_eq!(initial.volume, 1.0);
    dispatch(
        &mut service,
        "editor",
        json!({
            "type":"media.session.update","sessionId":"video","metadata":{"title":"Night"}
        }),
    );
    assert_eq!(rows.lock().unwrap()[0].title, "Night");
    for status in ["buffering", "playing", "paused", "stopped"] {
        dispatch(
            &mut service,
            "editor",
            json!({"type":"media.state","status":status,"sessionId":"video","duration":600,"position":72.5,"volume":0.2,"reason":if status=="stopped"{"error"}else{"user"}}),
        );
        let row = rows.lock().unwrap()[0].clone();
        assert_eq!(
            row.buttons.contains(&MediaAction::Play),
            status != "playing"
        );
        assert_eq!(
            row.buttons.contains(&MediaAction::Pause),
            matches!(status, "playing" | "buffering")
        );
        assert_eq!(row.status.contains("Playback failed"), status == "stopped");
        assert!(row.status.contains("1:12 / 10:00"));
        assert_eq!(row.volume, 0.2);
        assert_eq!(row.position, 72.5);
        assert_eq!(row.duration, 600.0);
    }
    initial
        .controls
        .command(MediaPlaybackCommand::new(MediaAction::Seek, Some(12.0)));
    assert_eq!(changes(&mut service)[0]["value"], 12.0);
    drop(mounted);
    assert!(rows.lock().unwrap().is_empty());
    service.destroy();
}

struct Radio;
impl MediaStreamFetcher for Radio {
    fn resolve(&self, url: &Url) -> Result<Vec<IpAddr>, ResourceServiceError> {
        let address = match url.host_str().unwrap() {
            "private.example" => "192.168.1.1",
            "v6.example" => "::1",
            "radio.example" | "203.0.113.31" => "203.0.113.31",
            _ => panic!("blocked URL reached DNS"),
        };
        Ok(vec![address.parse().unwrap()])
    }

    fn get(
        &self,
        url: &Url,
        addresses: &[IpAddr],
        signal: &ApprovalSignal,
    ) -> Result<Box<dyn Read + Send>, ResourceServiceError> {
        assert!(!signal.aborted());
        assert_eq!(addresses, &["203.0.113.31".parse::<IpAddr>().unwrap()]);
        let bytes = match url.path() {
            "/id3" => b"ID3\x03payload".to_vec(),
            "/aac" => vec![0xff, 0xf1, 0x50, 0x80, 0x11],
            "/bad" => b"<html>not audio".to_vec(),
            "/reserved" => vec![0xff, 0xfb, 0xfc, 0x00],
            "/short" => vec![0xff],
            "/stream" => vec![0xff, 0xfb, 0x90, 0x64, 0x00],
            _ => panic!("unapproved stream reached the transport"),
        };
        let split = Cursor::new(bytes[..1].to_vec()).chain(Cursor::new(bytes[1..].to_vec()));
        Ok(Box::new(split))
    }
}

pub(super) fn resources() -> ResourceService {
    let mut options = ResourceServiceOptions::new(|url, init| {
        assert_eq!(init.window_id(), "editor");
        match url {
            "https://radio.example/bad" => {
                Ok(ResourceResponse::classified(b"not audio", "text/plain"))
            }
            "https://radio.example/video" => Ok(ResourceResponse::classified(b"test", "video/mp4")),
            _ if url.starts_with("blossom:") => {
                assert!(url.ends_with(".bin"));
                Ok(ResourceResponse::classified(b"test", "audio/mpeg"))
            }
            _ => panic!("unsupported reference reached the finite resolver"),
        }
    });
    options.stream = Some(create_browser_media_stream_fetch(Radio));
    create_resource_service(options)
}

#[test]
fn stream_classifier_replays_a_split_signature_and_never_relies_on_header_hints() {
    let resource = resources();
    for (url, mime, prefix) in [
        (
            "https://radio.example/stream",
            "audio/mpeg",
            vec![0xff, 0xfb, 0x90, 0x64, 0x00],
        ),
        (
            "https://203.0.113.31/aac",
            "audio/aac",
            vec![0xff, 0xf1, 0x50, 0x80, 0x11],
        ),
        (
            "https://radio.example/id3",
            "audio/mpeg",
            b"ID3\x03payload".to_vec(),
        ),
    ] {
        let signal = ApprovalSignal::default();
        let mut stream = resource.open_stream("editor", url, signal.clone()).unwrap();
        assert_eq!(stream.mime, mime);
        let mut bytes = vec![];
        stream.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, prefix);
        signal.cancel();
        assert!(stream.read(&mut [0]).is_err());
    }
    for url in [
        "https://radio.local/stream",
        "https://127.0.0.1/stream",
        "https://10.1.1.1/stream",
        "https://198.18.0.2/stream",
        "https://[::1]/stream",
        "data:audio/mpeg,test",
        "https://private.example/stream",
        "https://v6.example/stream",
        "https://localhost/stream",
        "https://user:pass@radio.example/stream",
        "http://radio.example/stream",
        "https://radio.example/bad",
        "https://radio.example/reserved",
        "https://100.64.0.2/stream",
        "https://radio.example/short",
    ] {
        assert!(
            resource
                .open_stream("editor", url, ApprovalSignal::default())
                .is_err(),
            "{url}"
        );
    }
}

pub(super) struct Audio(pub(super) ApprovalSignal);
impl MediaPlayback for Audio {
    fn state(&self) -> MediaPlaybackState {
        MediaPlaybackState::new(MediaStatus::Paused)
    }
    fn actions(&self) -> Vec<MediaAction> {
        vec![MediaAction::Play, MediaAction::Pause]
    }
    fn command(&mut self, _: MediaPlaybackCommand) {}
    fn destroy(&mut self) {
        assert!(self.0.aborted());
    }
}

#[test]
fn browser_backend_receives_only_classified_bytes_and_tracks_scope_cancellation() {
    let reads = Arc::new(Mutex::new(Vec::new()));
    let output = reads.clone();
    let mut options = BrowserMediaPlaybackOptions::new(resources(), move |mut playback| {
        assert_eq!(playback.window_id, "editor");
        let mut bytes = Vec::new();
        playback.source.read_to_end(&mut bytes).unwrap();
        output
            .lock()
            .unwrap()
            .push((playback.session_id, playback.source.mime, bytes));
        if playback.autoplay {
            return Err("autoplay denied by OS".into());
        }
        Ok(Some(Box::new(Audio(playback.signal))))
    });
    options.stream = true;
    let backend = create_browser_media_playback(options);
    let mut runtime = scoped_runtime(&["media", "resource"], true);
    let media = create_media_service(MediaServiceOptions {
        playback: Some(Box::new(backend)),
        ..Default::default()
    });
    let handle = media.handle();
    runtime.register_service("media", media);
    let hash = hex::encode_upper(Sha256::digest(b"test"));
    for (index, (source, live, autoplay, ok)) in [
        (
            json!({"url":"https://radio.example/video","mimeType":"image/png"}),
            false,
            false,
            true,
        ),
        (json!({"blossomHash":hash}), false, false, true),
        (json!({"blossomHash":"a".repeat(64)}), false, false, false),
        (
            json!({"url":"https://radio.example/stream"}),
            true,
            false,
            true,
        ),
        (
            json!({"url":"https://radio.example/bad"}),
            false,
            false,
            false,
        ),
        (
            json!({"nostr":{"eventId":"a".repeat(64)}}),
            false,
            false,
            false,
        ),
        (
            json!({"url":"https://radio.example/video"}),
            false,
            true,
            false,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let msg = json!({"type":"media.session.create","id":format!("c{index}"),"owner":"shell","source":source,"live":live,"autoplay":autoplay});
        let responses = runtime.handle_message("editor", &msg);
        assert_eq!(
            responses[0].message.get("sessionId").is_some(),
            ok,
            "{:?}",
            responses[0]
        );
    }
    assert_eq!(handle.get_sessions().len(), 3);
    assert!(handle.get_element("media-1").is_none());
    let reads = reads.lock().unwrap();
    assert_eq!(reads.len(), 4);
    assert_eq!(
        reads[0],
        ("media-1".into(), "video/mp4".into(), b"test".to_vec())
    );
    assert_eq!(reads[1].1, "audio/mpeg");
    assert_eq!(reads[2].2, [0xff, 0xfb, 0x90, 0x64, 0]);
    runtime.unregister_service("media");
    assert!(handle.get_sessions().is_empty());
}

#[test]
fn dropping_an_active_bridge_releases_the_target_and_silences_old_buttons() {
    let os = Surface::default();
    let mut handler = create_media_service(MediaServiceOptions::default());
    dispatch(
        &mut handler,
        "editor",
        json!({"type":"media.session.create","id":"c","owner":"napplet","sessionId":"song","capabilities":["play"]}),
    );
    let mut bridge = create_browser_media_bridge(os.clone());
    bridge.set_active_session(handler.controls("song"), &[MediaAction::Play]);
    bridge.set_metadata("other", &MediaMetadata::default());
    bridge.set_playback_state("other", MediaStatus::Playing);
    let play = os.0.lock().unwrap().actions["play"].clone();
    assert_eq!(os.0.lock().unwrap().state, "none");
    drop(bridge);
    play(None);
    assert!(changes(&mut handler).is_empty());
    assert_eq!(os.0.lock().unwrap().active, [true, false]);
}
