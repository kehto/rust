# Kehto Rust

Build a shell that runs Nostr applets in a sandboxed iframe. Kehto verifies the publication, injects the domains your host allows and routes calls to Rust services. You choose the webview, window layout, storage and providers.

Start with **Field desk**, a small shell that opens a signed packing checklist. Change the theme while the applet runs. Then turn storage off and open the same artifact again. The applet sees a different set of capabilities without a change to its signed bytes.

```sh
cargo run -p kehto-host-shell
```

Open the complete loopback URL printed by the process. The [minimal host tutorial](./tutorials/minimal-host-shell.md) walks through the Rust and browser sides.

![Field desk with two packed items, the theme picker and the message log](../examples/host-shell/screenshots/desktop.png)

## Find your starting point

| If you want to… | Start here |
| --- | --- |
| Use a webview embedded in an existing app | [Connect a trusted parent](./how-tos/webviews.md) |
| Write a host without choosing a UI | [Drive the runtime](./tutorials/runtime-implementation.md) |
| Choose a crate for one part of a host | [Package guide](./packages/index.md) and [Rust API](./reference/api.md) |
| Write a napplet that adapts to the host | [Use the injected namespace](./tutorials/napplet-integration.md) |
| Move a host from TypeScript | [Migration guide](./migrations/index.md) and [parity evidence](./parity.md) |
| Review what a host must protect | [Security boundaries](./policies/index.md) and [protocol revisions](./reference/protocols.md) |
| Reproduce the release checks | [Verification guide](./guides/index.md) |

## What ships here

The Rust workspace follows the [web toolkit](https://github.com/kehto/web) package boundaries. A little JavaScript stays in the browser because the iframe's private channel and source checks belong to that environment. The Rust kernel has no webview dependency.

The project is [alpha](./alpha-status.md). This manual covers Rust independently. Paja remains in the web project while work on rustic-applesauce continues.
