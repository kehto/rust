# Use your own webview

Kehto needs a trusted parent document and a way to exchange data with Rust. Your application creates the native view. The shell crate supplies the iframe, prelude, browser module and Rust bridge.

## 1. Reserve a trusted parent

Load a document your application controls. Reject unexpected main-frame navigations. Keep native messaging available only to that document. If an engine exposes the same privileged API to every subframe, isolate the parent or choose a separate authenticated transport before loading untrusted HTML.

Install the embedding policy in the parent response or in its head **before** creating any applet frame. The module also installs a fresh enforcing policy. A dedicated parent avoids interfering with unrelated frames.

```html
<meta http-equiv="Content-Security-Policy" content="frame-src 'none'">
<meta name="referrer" content="no-referrer">
<main id="applet"></main>
<script type="module" src="./parent.js"></script>
```

Keep credentials out of the parent URL and any inherited base URL. For a generated head, use `render_napplet_host_base()` and `render_napplet_referrer_policy_meta()`. Account for policy inheritance when composing a stricter parent CSP. The child needs to run its inline bootstrap.

## 2. Supply one channel per prepared document

Use [`prepare_napplet`](../tutorials/minimal-host-shell.md) in Rust. Keep the resulting `FrameId` in a trusted, per-mount record and send `srcdoc` across as a string. Serve the bytes of `kehto_shell::WEB_PROJECTION_JS` at `./projection.js` with a JavaScript content type. The following adapter shows the entire interface expected of a host in this example.

```js
import { mountNapplet } from './projection.js'

export function attach(container, srcdoc, host) {
  let retired = false
  let frame
  function close(reason) {
    if (retired) return
    retired = true
    host.close(reason)
  }
  try {
    frame = mountNapplet(container, srcdoc, {
      onHello: () => host.acceptHello(),
      onMessage: message => host.dispatch(message),
      onClose: close,
    })
  } catch (error) {
    close('mount-failed')
    throw error
  }
  return {
    deliver(message) { return !retired && frame.send(message) },
    close() { frame.destroy() },
  }
}
```

Here `host` is an object your parent creates for **one** prepared frame. The method names in this snippet describe your adapter. Map them to Rust as follows.

| Adapter operation | What to implement |
| --- | --- |
| `host.acceptHello()` | Call `bridge.accept_hello(frame_id)`. Resolve to the resulting boolean. Reject on transport errors. |
| `host.dispatch(message)` | Call `bridge.handle_message(frame_id, &message)` and route **every** result to its own destination. |
| `host.close(reason)` | Arrange reliable, idempotent `bridge.close_frame(frame_id)` and remove this mount from your delivery map. |
| `mount.deliver(message)` | Check `bridge.can_deliver(&delivery)`. Use the parent map to send only `delivery.message` to the mount for `delivery.frame_id`. |
| `mount.close()` | Remove the frame and close its port. Have Rust's `on_napplet_revoked` callback request the same cleanup. |

Keep `host.close` reliable even during native view destruction. Dispose of pending frames if a page never starts, a deadline expires or the webview exits. Reject any queued callback whose native handle belongs to a previous mount. A failed `deliver` means the message did not reach a live port. Never retry that message against a new window occupant.

For diagnostics, `mountNapplet` accepts an optional `onUnroutedMessage` callback. It receives the origin, an optional type and the reason `no-source-window` or `unregistered-window` for traffic from outside all mounted frames. Treat these labels as untrusted. Keep diagnostics separate from the authenticated port.

## 3. Connect the event loop

Preserve request ordering at the Rust boundary. Do long-running I/O outside the foreground callback. A cancel request must be able to arrive while the original operation is pending. Poll `bridge.drain_deliveries()` when a worker, timer or provider signals new data. Hold the frame map on the UI side or marshal sends back to its owning thread.

Recheck `bridge.can_mount(frame_id)` after any wait between preparation and insertion. At delivery time, `can_deliver` can temporarily refuse a send while a policy check holds a lock. Queue the original reply in order only while `bridge.is_live(delivery.frame_id)` and `!delivery.is_revoked()` both hold. Recheck before writing. Discard revoked replies even if the applet has since regained access. The [worker guide](./worker-placement.md) covers wakeups and contention.

| Host | Suggested division of work |
| --- | --- |
| Tauri | Own the bridge in Rust state. Route private commands only from the trusted application document. Verify which frame can call each command. |
| Swift | Retain the bridge behind your chosen Rust binding. Let the webview delegate check the main document and relay structured values. Keep UI updates on the owning actor. |
| Iced | Let the application own the view and convert trusted callbacks to application messages. Feed deliveries back through a subscription or the host's event loop. |

The [Swift test](https://github.com/kehto/rust/tree/main/tests/webkit) opens [Field desk](https://github.com/kehto/rust/tree/main/examples/host-shell) in a nonpersistent WKWebView. It drives the trusted parent through a private loopback connection and checks storage access, theme updates and remounts. The Tauri and Iced rows describe integration patterns. Platform-specific adapters, entitlements and lifecycle callbacks belong to the embedding app.

## 4. Test the transport

Verify that no subframe can call the parent-only native interface directly. Verify a successful theme request with `shell` absent. Send a message from another window and confirm it cannot claim the document's port. Close the applet while a reply is pending, reuse the same window name, and confirm the replacement sees no old reply. Repeat on each supported platform.

The [port checklist](./debug-postmessage.md) and [host policy](../policies/index.md) cover failure cases. Keep `sandbox="allow-scripts"` and the injected policy intact throughout.
