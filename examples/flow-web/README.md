# Local FLOW host

This example embeds the Rust scheduler in the trusted browser parent.
It verifies the signed document locally, grants only the draft FLOW domain
and uses the existing private port. All FLOW operations work offline.

## Build the static assets

Run from the workspace root with a WebAssembly-capable Clang and LLVM archiver.
If your system compiler lacks this target, set `CC_wasm32_unknown_unknown`
and `AR_wasm32_unknown_unknown` to the corresponding `clang` and `llvm-ar` paths.

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
cargo build --locked --release --target wasm32-unknown-unknown -p kehto-flow-web
wasm-bindgen --target web --out-dir target/flow-web \
  target/wasm32-unknown-unknown/release/kehto_flow_web.wasm
cp examples/flow-web/host.js target/flow-web/
```

Bundle `host.js`, `kehto_flow_web.js` and `kehto_flow_web_bg.wasm` together.
The example loads the Wasm asset at module startup, then imports two local
modules from embedded source with Blob URLs. Configure the trusted parent
to allow those imports and WebAssembly, set a `no-referrer` policy and
keep the sandbox's own policy intact. A bundler can also ship the
`WEB_PROJECTION_JS` and `WEB_FLOW_JS` strings as static modules.

A release can retain local dependency and checkout paths in panic messages.
For distribution, use Rust's `--remap-path-prefix` for both directories and
the equivalent Clang `-ffile-prefix-map` for native dependencies. The
`wasm-bindgen` options `--remove-name-section --remove-producers-section`
remove optional metadata. Inspect the final bytes before sharing a build.

## Use it

[Run a local FLOW processor](../../docs/how-tos/flow.md) shows a matching
host and napplet. The host chooses each publication explicitly. Only the
signed manifest crosses the JS/Wasm boundary as JSON. Buffer ownership,
shape validation and the authenticated transport remain in the browser.

The example follows [draft 170](https://github.com/napplet/naps/blob/6a8139cd79629c8c0c44ac62d8e10f3d4ffd9de8/naps/NAP-FLOW.md)
and requires [the Web projection update](https://github.com/napplet/naps/blob/e52e4538d4b4f20ab644c51eadb8063fc2ff4adb/projections/web.md).
Binary transport is experimental pending the matching NIP-5D wire wording.

Run `cargo test --locked -p kehto-flow-web` for the native control API and
the [browser checks](../../docs/guides/index.md#exercise-the-browser-boundary)
for signed documents executing on real ports with the Wasm host.
