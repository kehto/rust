# Debug the port handoff

The parent accepts one window-level bootstrap message from the mounted child. Domain traffic belongs on the transferred port. Follow one request from launch to reply and stop at the first missing observation.

## Before the first message

1. Check the original event, signature and digest. A changed newline can invalidate a signed file. Inspect the failure from `verify_artifact` or `resolve_napplet`.
2. Check `prepare_napplet`. An occupied slot, missing required domain, unsafe document or declined admission prevents a mount.
3. Verify that `can_mount(frame_id)` still succeeds after any delay. Enforce `frame-src 'none'` on the parent. Confirm the iframe uses `srcdoc` and the sole sandbox token `allow-scripts`.
4. Inspect the inherited CSP in developer tools. The verified inline bootstrap must run before applet scripts. Keep the restrictions on navigation and nested contexts in place.

## At the channel boundary

The trusted parent compares `event.source` with the exact child window. An opaque origin by itself identifies no particular child. Only a `napplet.hello` with one transferred port can bind the document. The parent starts the port and invokes its private `onHello` callback. The Rust bridge accepts the matching pending frame once.

If you see a second hello, a window-level domain message, a second load, a nested frame or a closed port, expect teardown. Do not retry on the existing iframe. Close the Rust record and create a fresh mount.

## At the runtime

Use a theme request as a narrow probe. With `theme` exposed, call `window.napplet.theme.get()` from the applet. A registered provider and approved `theme:read` should produce `theme.get.result` with the original ID. There is no prerequisite `shell.ready` exchange.

| Symptom | Check |
| --- | --- |
| Namespace property missing | Look at the signed declarations, host ceiling, binding list and actual provider availability. |
| Port bound but no handler call | Check direction, exact message type, grant, deferred filter and registration token. Unknown types receive no reply. |
| Prompt never finishes | Drive the host's approval polling and expiry clock. Verify a replacement has not retired the request. |
| Reply queued but invisible | Drain deliveries, find the live destination frame and check the return value of `send`. |
| First open works, reload fails | Close the previous mount, retire the pending slot and generate a new frame handle. |

Trace message types, drop reasons and timing. Avoid payloads, private keys, signed tokens and raw device data. [Field desk](../tutorials/minimal-host-shell.md) shows a local message log. For a reproducible browser run, see [verification](../guides/index.md).
