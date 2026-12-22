# Choose a tutorial

Start with the example if you want to see a signed document run. The other tutorials focus on one side of the channel. They use the same theme messages, so you can follow a request across the boundary.

| Tutorial | What you will do | Tools |
| --- | --- | --- |
| [Minimal host shell](./minimal-host-shell.md) | Verify a checklist and decide which objects appear in its iframe | Rust 1.95+, browser |
| [Runtime implementation](./runtime-implementation.md) | Route `theme.get` and retire a document without creating a webview | Rust 1.95+ |
| [Napplet integration](./napplet-integration.md) | Listen for theme changes and cope with unavailable storage | JavaScript in the applet |

Check out [kehto/rust](https://github.com/kehto/rust) and run commands from its root. The [package guide](../packages/index.md) explains how to add the same crates to another project.

The tutorials use a local signed fixture. For a network loader, continue with [gateway verification](../how-tos/verify-gateway-artifact.md) and [cache policy](../concepts/napplet-web-cache-strategy.md).
