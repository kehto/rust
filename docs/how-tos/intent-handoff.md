# Hand off an intent to another applet

A reader asks to open the user's feed with
`napplet:feed/open?filters=following`. The host chooses an installed handler,
queues the request and tells the reader whether it accepted the work.
The reader can then close, even if the feed applet has yet to start.

## Advertise an action

The feed applet's [signed manifest](../migrations/NIP-5D-EVENT-SCHEMA.md)
advertises the role and action with these two tags.

```json
[
  ["z", "feed"],
  ["i", "napplet:feed/open", "filters"]
]
```

The role must match the URI's first segment. Either tag can come first.
The resolver matches the exact convention `napplet:feed/open`. The remaining
`i` values name parameters. The target decides which values it accepts.
For this example, `filters=following` selects the accounts the user follows.

Expose `intent` to both documents through [ordinary admission](./grant-capability.md).
Give the caller `intent:write` for invocation and `intent:read` for discovery
and results. Give the target `intent:read` to receive deliveries. The tags
alone grant no access. Neither applet needs `shell` or `inc`.

## Verify the catalog and retain the work

This test uses two signed publications of the same HTML from
`crates/nip/tests/fixtures`. The root publication calls the named one.
Only the named publication is in this example's handler catalog.
The test calls a handler directly. It never mounts the fixture HTML.
Run it with `cargo test --locked --doc -p kehto-doc-tests`.

```rust
use kehto_nip::{NostrEvent, verify_artifact};
use kehto_runtime::ServiceHandler;
use kehto_services::{
    CatalogIntentResolverOptions, IntentError, IntentServiceOptions,
    create_catalog_intent_resolver, create_intent_service, manifest_to_intent_catalog_entry,
};
use kehto_shell::normalize_intent_uri;
use serde_json::json;
use std::{fs, path::Path, sync::mpsc};

let dir = Path::new("../../crates/nip/tests/fixtures");
let bytes = fs::read(dir.join("named.html")).unwrap();
let load = |name: &str| {
    let data = fs::read(dir.join(format!("{name}.json"))).unwrap();
    let event: NostrEvent = serde_json::from_slice(&data).unwrap();
    verify_artifact(&event, &bytes).unwrap()
};
let source = load("root");
let target = load("named");
let entry = manifest_to_intent_catalog_entry(target.manifest()).unwrap();
let (queue, pending) = mpsc::sync_channel(8);
let resolver = create_catalog_intent_resolver(CatalogIntentResolverOptions::new(
    move || Ok(vec![entry.clone()]),
    move |job| queue.try_send(job).map_err(|_| IntentError::Rejected),
));
let sender = source.catalog_id().to_owned();
let mut service = create_intent_service(IntentServiceOptions::new(
    resolver,
    move |window| (window == "reader").then(|| sender.clone()),
));

let request = normalize_intent_uri("napplet:feed/open?filters=following", None).unwrap();
let invoke = json!({"type": "intent.invoke", "id": "open", "request": request});
let mut replies = Vec::new();
service.handle_message("reader", &invoke, &mut |reply| replies.push(reply));
assert_eq!(replies.len(), 1);
assert_eq!(replies[0]["id"], "open");
assert_eq!(replies[0]["result"]["ok"], true);
let job = pending.try_recv().unwrap();
assert_eq!(job.handler, target.catalog_id());
assert_eq!(job.delivery.sender, source.catalog_id());
assert_eq!(job.delivery.payload.as_ref().unwrap()["filters"], "following");
```

In a host, [register the service](./register-service.md) with
`runtime.register_service("intent", service)`. Direct calls skip runtime
policy. Replace the test's fixed callbacks with three host operations.

| Callback | Responsibility |
| --- | --- |
| `load_catalog` | Read [verified](./verify-gateway-artifact.md), installed handlers that policy permits, including ones that have no open window. |
| `resolve_sender` | Look up the current authenticated registration's catalog ID. Retire that association on close or replacement. Never take a sender from the payload. |
| `targets` | Accept an owned `IntentDispatchParams` only after confirming the target can run and retaining its delivery. A full or disconnected queue rejects the invocation. |

Keep catalog IDs opaque. Read the user's default with `get_default_handler`
and offer a choice through `choose_handler`. An explicit catalog ID requires
`authorize_explicit_handler`. A URI's `#naddr` fragment can recommend a
handler. Verify any discovery result before letting it influence selection.

## Invoke from the reader

Call this function from a user action. The injected binding normalizes the
URI before sending it. Query values stay text, and a literal `+` stays a
plus sign. For structured data, pass `{ payload }` with a queryless URI.

```js
async function openFeed() {
  const intent = window.napplet?.intent
  if (!intent) return 'Feed handoff unavailable'
  try {
    const result = await intent.invoke('napplet:feed/open?filters=following')
    return result.ok ? 'Request accepted' : 'Could not open feed'
  } catch {
    return 'Could not confirm handoff'
  }
}
```

Send the reader its `intent.invoke.result` before closing it. Once the host
accepts the work, keep it independent of the reader's lifetime. A later
target failure belongs to host retry or error handling. The reader receives
one result.

## Deliver to the selected applet

1. Find or start the approved target for `job.handler`. Wait for its private
   port to bind. Keep `job.source_window_id` and `job.behavior` in the host.
2. Call `bridge.deliver_intent(frame_id, &job.handler, &job.delivery)`.
   The [shell bridge](../packages/shell.md) checks that the frame belongs
   to the chosen catalog entry, still advertises this exact convention and
   has permission to receive it.
3. If you get `None`, the host still owns the job. Drain earlier replies
   with `bridge.drain_deliveries()` and recheck the target before retrying.
   Record a terminal failure if the target is no longer eligible.
4. For `Some(delivery)`, check `bridge.can_deliver(&delivery)` at the
   [final send](./webviews.md). Only `delivery.message` crosses the port.
   Keep the job until the mount accepts its `intent.deliver` envelope.

The feed applet registers a listener. The binding buffers a delivery until a
listener attaches. The host attests the sender. The target still validates
the payload before using it.

```js
const intent = window.napplet?.intent
if (intent) {
  const listener = intent.onDelivery(({ convention, payload }) => {
    if (convention !== 'napplet:feed/open') return
    if (payload?.filters !== 'following') return
    document.documentElement.dataset.feed = 'following'
  })
  window.addEventListener('pagehide', () => listener.close(), { once: true })
}
```

If you also expose INC, a matching legacy listener can consume a delivery
before the intent listener attaches. To reserve deliveries for `onDelivery`,
set `options.compat.intent_over_inc = false` on your `ShellBridgeOptions`.
See the [compatibility register](../compatibility.md).

Test a missing handler, a full queue and a source that closes after acceptance.
Replace the target while a delivery waits and confirm no other applet gets it.
See [NAP-INTENT](https://github.com/napplet/naps/blob/005a70fd3e3f80f8221219c298c3a74170735b82/naps/NAP-INTENT.md)
for selection order and wire fields.
