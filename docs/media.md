# Media playback and controls

Use `create_media_service` when an applet needs a play button in the shell,
a response to a headset key, or a player that can continue outside its view.
Each session has one playback owner for its lifetime.

| Owner | Who plays the track | What the host supplies |
| --- | --- | --- |
| `napplet` | The applet reports state and accepts commands. | A media service and the controls you want to show. Source hints never start a fetch. |
| `shell` | The shell resolves the source and reports playback state. | A `MediaPlaybackBackend` that checks access, opens the player and stops output on teardown. |

The default service accepts applet playback. A request for shell playback
without a backend returns an error. The owner never changes silently.

## Route a play button

This in-process example uses a trusted test window. In a real shell, bind
the sender to a verified document, grant the `media` domain and
`media:control`, and configure [scoped approvals](./firewall-approvals.md)
before delivering messages. A media grant alone does not grant network access.

```rust
use kehto_runtime::{Runtime, SessionEntry};
use kehto_services::{
    MediaAction, MediaPlaybackCommand, MediaServiceOptions, create_media_service,
};
use serde_json::json;

let mut runtime = Runtime::default();
let service = create_media_service(MediaServiceOptions::default());
let player = service.handle();
runtime.register_service("media", service);
let window = runtime.register_session(
    SessionEntry::new("reader", "reader", "a".repeat(64)).with_domains(["media"]),
);

let created = runtime.handle_bound_message(&window, &json!({
    "type": "media.session.create",
    "id": "request-1",
    "owner": "napplet",
    "capabilities": ["play", "pause"],
    "metadata": {"title": "Chapter one"}
}));
assert_eq!(created[0].message["type"], "media.session.create.result");
let id = created[0].message["sessionId"].as_str().unwrap();
let button = player.controls(id).unwrap();

assert!(button.command(MediaPlaybackCommand::new(MediaAction::Play, None)));
let command = runtime.poll();
assert_eq!(command[0].message["type"], "media.command");
assert_eq!(command[0].message["action"], "play");
assert_eq!(command[0].message["sessionId"], id);

runtime.handle_bound_message(&window, &json!({
    "type": "media.state", "sessionId": id, "status": "playing", "position": 3.5
}));
assert_eq!(player.get_sessions()[0].state.as_ref().unwrap().position, Some(3.5));

runtime.destroy_window("reader");
assert!(!button.command(MediaPlaybackCommand::new(MediaAction::Pause, None)));
```

Use the returned session ID even if the request suggested an ID. The service
assigns a new one when a name is missing or already used. Bind each button
to the `MediaControls` you got for that session. A stale button cannot act
on a new player after a window reload.

Schedule `runtime.poll()` in the host event loop. You can use
`RuntimeAdapter.on_deliveries_pending` to wake that loop when a command or
backend callback arrives. Route each delivery to its original token. The
command queues a request. Change the UI to “playing” only after the owner
reports that state.

## Connect a shell player

Implement `MediaPlaybackBackend` directly for an existing player. If the
player consumes classified bytes, `create_browser_media_playback` can
supply them through a dedicated `ResourceService`. The same adapter works
with a native decoder. This setup also connects system keys to a shell
that exposes a browser Media Session API.

```rust
use kehto_services::{
    BrowserMediaPlaybackOptions, MediaOpenResult, MediaOutput, MediaService,
    MediaServiceOptions, MediaSessionTarget, ResourceService, ResourceTask,
    create_browser_media_bridge, create_browser_media_playback, create_media_service,
};

fn shell_player(
    resource: ResourceService,
    target: impl MediaSessionTarget + 'static,
    open: impl FnMut(MediaOutput) -> MediaOpenResult + Send + 'static,
    enqueue: impl FnMut(ResourceTask) + Send + 'static,
) -> MediaService {
    let mut options = BrowserMediaPlaybackOptions::new(resource, open);
    options.executor = Some(Box::new(enqueue));
    let playback = create_browser_media_playback(options);
    create_media_service(MediaServiceOptions {
        playback: Some(Box::new(playback)),
        host_bridge: Some(Box::new(create_browser_media_bridge(target))),
        ..Default::default()
    })
}
```

The example passes each source lookup to your worker queue. Run a task once
or drop it if the queue is full. A dropped task settles the create request
with an error and frees the slot on the next poll. The worker holds the
original caller's authorization, so reloading a window cancels pending
work. Leave `executor` unset for immediate, local lookups. The executor for
applet `resource.bytes` requests is configured separately.

The `open` callback runs on the runtime thread after a successful lookup.
It receives a reader, the classified media type, the caller,
the canonical session ID, a cancellation signal and event callbacks. The
host chooses the audio device, decoder and rendering surface. It also
enforces autoplay policy and any requirement for a user gesture.

1. Return `Ok(Some(player))` for a ready `Box<dyn MediaPlayback>`. To start
   later, return `Ok(None)` and call `events.opened(result)` once. Reject a
   source you cannot open. The applet gets a creation error without private
   backend details.
2. Return the initial state and supported actions from the player. The service
   acknowledges creation before sending capabilities, controls and state.
   Implement `command` to request a change. Use `events.changed(state, actions)`
   to report the actual result and all supported actions.
3. Check `signal.aborted()` before delayed work and stop reading on
   cancellation. In `destroy`, stop output, release temporary object URLs
   and detach callbacks. The service calls it once, even for an output
   that finishes opening after its window closed.
4. Report a track that finished with status `stopped` and reason `ended`
   if the player can be reused. Call `events.exited(None)` when the entire
   backend goes away. A retired session accepts no further commands.

## Resolve files and live streams

The byte adapter accepts a URL or a `blossomHash`. It converts a hash to
`blossom:<lowercase-hex>.bin` for BUD-10. The resolver classifies the
actual bytes, and the resource service checks finite content against its
hash. A Nostr reference by itself needs a host backend that knows how to
resolve it. Render untrusted titles as text. Resolve artwork through
NAP-RESOURCE if needed. The system metadata bridge omits artwork URLs.

For continuous MP3 or AAC, set `ResourceServiceOptions.stream` to
`Some(create_browser_media_stream_fetch(fetcher))` and set
`BrowserMediaPlaybackOptions.stream` to `true`. Requests with `live: true`
then use a streaming reader. The adapter classifies the first four bytes,
replays them to the player and removes seek from the live controls.

Your `MediaStreamFetcher` resolves the HTTPS host before connecting. The
adapter checks the returned addresses and requests approval. Connect only
to those addresses, validate TLS against the original hostname and reject
redirects. Omit cookies, credentials and referrers. Set read timeouts and
check cancellation between reads.

## Render controls in your toolkit

`mount_media_player(&player, render)` sends the current rows immediately and
updates them when sessions change. Keep the returned subscription while the
panel is visible. Dropping it detaches the observer and clears the panel.
Each row includes button actions, position and volume, its own controls
and an optional host-owned video token. Use these values in an Iced view,
a Swift view model or a Tauri event handler. Kehto creates no webview or
DOM element. A native shell can implement `HostMediaBridge` directly.

Call `player.set_audio_focus(id, false)` during a temporary interruption.
The service requests a pause. Restoring focus can resume a previously
playing track only after a confirmed focus-loss pause and no intervening
user stop or pause. To release output permanently, call
`player.retire(id, MediaReason::User)`. The service stops the player before
sending `media.session.ended` to a live, eligible owner.

## Verify the integration

Run `cargo test --locked -p kehto-services --test host media` for lifecycle,
delayed opens, source classification, focus and stale callback tests.
The [service guide](./packages/services.md) covers the other host adapters.

This implementation follows [NAP-MEDIA PR 10](https://github.com/napplet/naps/pull/10)
at `7806f43` and [NAP-RESOURCE PR 80](https://github.com/napplet/naps/pull/80)
at `ae5b9c6`. The Rust projection supplies host interfaces for the DOM and
media elements that Kehto Web manages in the browser.
