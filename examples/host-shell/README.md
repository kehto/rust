# Field desk

A Rust shell for one signed applet. The **Trail kit** checklist runs in a sandboxed iframe. The shell chooses its theme, grants storage and shows the message types crossing the boundary.

![Field desk showing two saved items, the theme picker and live storage messages](./screenshots/desktop.png)

[View the mobile layout](./screenshots/mobile.png)

## Run locally

From the workspace root, run the following command and open the complete URL it prints in one browser tab.

```sh
cargo run --locked -p kehto-host-shell
```

The example binds to a free port on `127.0.0.1`. Append `-- --port 4175` to choose a port. Keep the printed URL private. Its fragment carries a random key for this process. The parent saves the key in tab storage and removes the fragment before mounting the applet.

If Field desk shows **Disconnected** after you open the bare address, paste the complete URL into the same tab. Field desk accepts the key before it loads the applet. Changing the fragment of a connected tab leaves its session intact.

## Try changing a grant

1. Check **Water bottle**. Wait for **Saved**, then select **Reload applet**. The box stays checked because the Rust process keeps the list in memory.
2. Select **Clay**. The applet changes color in place. The message log shows `theme.changed`.
3. Switch **Allow storage** off. Field desk closes the old port and opens a new document without `window.napplet.storage`. The applet starts a fresh list labeled **This window only**. Refresh the page in the same tab. Storage stays off and the Clay theme stays selected.
4. Switch storage back on. The last saved list returns. Select **Verified** to inspect the signed event and original HTML digest.
5. Select **Stop host** and confirm. The process exits and drops the saved list. Closing the tab alone leaves the process running.

## Where the choices live

| File | Responsibility |
| --- | --- |
| [applet/index.html](./applet/index.html) | Uses the injected theme and storage objects when present. Its bytes match the single `x` tag in [manifest.json](./applet/manifest.json). |
| [src/desk.rs](./src/desk.rs) | Verifies the embedded artifact with `kehto-nip`, creates a restrictive `kehto-runtime`, registers a `kehto-services` theme, tracks a `kehto-wm` window and prepares a fresh `kehto-shell` document. |
| [src/http.rs](./src/http.rs) | Serves the trusted parent and forwards authenticated commands to Rust. Checks the exact Host and Origin, a per-process key, JSON content type and body size. |
| [web/desk.js](./web/desk.js) | Mounts the prepared `srcdoc`, forwards the authenticated hello, serializes requests and discards late replies for retired windows. |

The browser connection is local example code. To use a native webview, replace the parent’s `call` function and the HTTP adapter with a trusted host channel. Expose that channel only to the parent document. Keep the frame handle in Rust, allow only the projection's private port to carry applet messages and destroy the mount when its registration ends.

Field desk checks each `FrameDelivery` with `ShellBridge::can_deliver` before encoding the HTTP response. The server sends that response before handling the next command. If your UI queues replies, keep the full delivery until the final send and check again there. Revoking a grant invalidates older replies even if the host later restores the grant.

## Verify or change the fixture

Run `cargo test --locked -p kehto-host-shell` to exercise the actual binary, including origin rejection, duplicate handoff, remounts and storage isolation. The [browser tests](../../tests/browser/specs/example.spec.mjs) also cover a missing launch key, malformed saved data and a rejected write. Follow the [Playwright setup](../../tests/browser/README.md) to check JavaScript line coverage.

With `cargo-llvm-cov` 0.9.4 or newer, include the example's Rust sources in the line coverage report.

```sh
cargo llvm-cov --include-examples --fail-under-lines 100 --fail-uncovered-lines 0 -p kehto-host-shell
```

Changing any HTML byte invalidates the signed hash. To rebuild the fixture after an edit, point the signing script at a [kehto/web checkout](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d) with dependencies installed.

```sh
node examples/host-shell/applet/sign.mjs /path/to/kehto-web
cargo test --locked -p kehto-host-shell
```

The script generates a disposable signing key, writes a new local manifest and discards the key. It sends nothing to relays. The fixture supplies both the event and blob locally so the example can run offline after Cargo fetches dependencies.
