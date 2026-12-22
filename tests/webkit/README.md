# Run Field desk in a native WKWebView

This smoke test opens [Field desk](../../examples/host-shell/README.md) in the system WebKit view on macOS. Swift starts the Rust process and drives the trusted parent page. The applet uses the same private channel and loopback transport it uses in a browser.

## Run locally

Use macOS 14 or later with Xcode's Swift 6 toolchain and the workspace Rust toolchain. From the repository root, run

```sh
cargo build --locked -p kehto-host-shell
xcrun swiftc -parse-as-library -swift-version 6 -warnings-as-errors tests/webkit/NativeHost.swift -o target/kehto-webkit-smoke
target/kehto-webkit-smoke target/debug/kehto-host-shell
```

The test runs separately from `cargo test`. It needs no browser download, visible window or user input. A successful run prints one line and exits with status zero.

## What it checks

1. Rust binds an available loopback port. Swift reads the launch URL through a private pipe and loads it in a nonpersistent view. The parent removes the secret fragment and reports a successful private hello.
2. The parent mounts one `srcdoc` iframe with `sandbox="allow-scripts"` and `referrerpolicy="no-referrer"`. Its activity log shows the shell handshake, a theme request and a storage read, each with a reply.
3. Switching palettes delivers a theme update to the same frame. Disabling storage replaces the frame and leaves theme updates working. Restoring the grant replaces the frame again and brings back the storage exchange.
4. Closing the applet removes its frame. Stopping Field desk exits the Rust process cleanly.

[NativeHost.swift](NativeHost.swift) observes the main document in an isolated JavaScript world. It installs no native message handler and never reads the child document. The [browser suite](../browser/README.md) checks applet behavior, including writes and restored checklist items.

On failure, the test reports the stage without printing the launch URL. It allows up to 10 seconds for startup, 30 seconds for the view and 3 seconds for a clean exit. It terminates a remaining child process and forces it to exit if needed.
