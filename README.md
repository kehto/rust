<div align="center">

# Kehto Runtime Toolkit for Rust

Build a Nostr applet host in Rust. Bring your own webview, window manager and providers.

[![CI](https://img.shields.io/github/actions/workflow/status/kehto/rust/ci.yml?style=for-the-badge&label=CI)](https://github.com/kehto/rust/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/Rust-1.95%2B-8f4129?style=for-the-badge&logo=rust)](./Cargo.toml)
[![Manual](https://img.shields.io/badge/Kehto-Rust%20docs-116851?style=for-the-badge)](./docs/index.md)
[![License](https://img.shields.io/badge/License-MIT-334640?style=for-the-badge)](./LICENSE)

</div>

Kehto verifies a signed NIP-5D applet, grants access to selected services and routes messages between the applet and your host. You can use the protocol engine headlessly or let the shell crate prepare a sandboxed iframe and inject the browser API before the applet runs.

The crates follow [Kehto Web](https://github.com/kehto/web) package boundaries. Rust uses `snake_case` functions and keeps the same wire names. The [applet SDK](https://github.com/napplet/web) stays on the other side of the channel.

> [!IMPORTANT]
> **Alpha.** The protocol drafts and Rust APIs can change. Your host owns process isolation, prompts, resource limits and the trust boundary around native calls. Read the [alpha notes](./docs/alpha-status.md) before deploying a shell.

## Start here

With Rust 1.95 or later and a current browser, run **Field desk** from a checkout.

```sh
cargo run --locked -p kehto-host-shell
```

Open the complete loopback URL the command prints. Check **Water bottle**, wait for **Saved** and reload the applet. Switch **Allow storage** off to see the same signed checklist run without access to the saved list. **Stop host** clears the in-memory store.

[![Field desk showing the Trail kit checklist, host controls and messages between the applet and Rust](./examples/host-shell/screenshots/desktop.png)](./examples/host-shell/)

Follow the [minimal shell tutorial](./docs/tutorials/minimal-host-shell.md) to trace a message, or read the [example source](./examples/host-shell/src/desk.rs) to see which choices belong to the application. On macOS, the [Swift example test](./tests/webkit/README.md) runs Field desk in a native WKWebView. A Rust equivalent of Paja will follow work on rustic-applesauce.

## Compose a host

Start with just the crates you need. From your application, point Cargo at a checkout.

```sh
cargo add --path /path/to/kehto-rust/crates/runtime
cargo add --path /path/to/kehto-rust/crates/services
cargo add --path /path/to/kehto-rust/crates/shell
```

This host installs one service. Its restrictive ACL requires a separate grant for each verified applet.

```rust
use kehto_runtime::{DefaultPolicy, RuntimeAdapter, create_runtime};
use kehto_services::{Theme, create_theme_service};
use kehto_shell::create_shell_bridge;

let mut runtime = create_runtime(RuntimeAdapter {
    acl_default_policy: DefaultPolicy::Restrictive,
    ..Default::default()
});
let theme = create_theme_service(Theme::new("#1a1a2e", "#e0e0e0", "#6c3ce0"));
runtime.register_service("theme", theme.clone());

let bridge = create_shell_bridge(runtime);
assert!(bridge.runtime().has_service("theme"));
```

Next, [verify the publication](./docs/how-tos/verify-gateway-artifact.md), grant `theme:read` and [connect your webview](./docs/how-tos/webviews.md). The Rust bridge keeps each frame's identity. The trusted parent owns the DOM and forwards messages from that frame's private port.

## Packages

| Crate and source | Use it for | Guide |
| --- | --- | --- |
| [`kehto-acl`](./crates/acl/) | Pure grants, blocks, quotas and message capability checks | [ACL](./docs/packages/acl.md) |
| [`kehto-firewall`](./crates/firewall/) | Decisions about a principal, operation and destination | [Firewall](./docs/packages/firewall.md) |
| [`kehto-rate-limit`](./crates/rate-limit/) | Separate time budgets for operations and prompts | [Rate limits](./docs/packages/rate-limit.md) |
| [`kehto-runtime`](./crates/runtime/) | Dispatch, sessions, storage, subscriptions and service registration | [Runtime](./docs/packages/runtime.md) |
| [`kehto-shell`](./crates/shell/) | Verified frames, injected browser API, lifecycle and worker placement | [Shell](./docs/packages/shell.md) |
| [`kehto-services`](./crates/services/) | Reference handlers that connect to host providers | [Services](./docs/packages/services.md) |
| [`kehto-mocks`](./crates/mocks/) | Deterministic services and controls for tests | [Mocks](./docs/packages/mocks.md) |
| [`kehto-nip`](./crates/nip/) | NIP-5D verification, artifact caches and Nostr discovery helpers | [NIP](./docs/packages/nip.md) |
| [`kehto-wm`](./crates/wm/) | Window state, focus and host-defined layout | [Window management](./docs/packages/wm.md) |
| [`kehto-conformance`](./crates/conformance/) | Runtime probes, targets and reports | [Conformance](./docs/packages/conformance.md) |
| [`kehto-cli`](./crates/cli/) | Run `kehto conformance` from the terminal | [CLI](./docs/packages/cli.md) |

## Documentation map

The [Rust manual](./docs/index.md) and its [GitHub Pages site](https://kehto.github.io/rust/) cover this workspace independently of the web manual.

| Task | Start with |
| --- | --- |
| Decide which pieces to embed | [Architecture](./docs/concepts/architecture.md) · [Runtime and shell boundaries](./docs/concepts/runtime-shell-boundaries.md) |
| Add a service or an approval prompt | [Registration](./docs/how-tos/register-service.md) · [Grants](./docs/how-tos/grant-capability.md) · [Firewall](./docs/firewall-approvals.md) |
| Adapt an applet | [Napplet integration](./docs/tutorials/napplet-integration.md) · [Missing domains](./docs/how-tos/unsupported-requires.md) |
| Reuse verified bytes safely | [Artifact cache](./docs/how-tos/implement-napplet-artifact-cache.md) · [Host policies](./docs/policies/index.md) |
| Move a host from TypeScript | [Migration](./docs/migrations/index.md) · [API lookup](./docs/reference/lookup.md) · [Parity evidence](./docs/parity.md) · [Rust API](./docs/reference/api.md) |
| Maintain a release | [Checks](./docs/guides/index.md) · [Publishing](./docs/maintainers/releasing.md) |

## Development

```text
crates/      Public Cargo packages
docs/        VitePress manual
examples/    Field desk and its signed applet
scripts/     Verification, comparison and release commands
tests/       Browser, documentation and cross-language tests
Cargo.toml   Workspace versions and dependencies
protocols.lock.json
```

```sh
cargo test --workspace --locked --all-features
cargo run --locked -p kehto-cli -- conformance --profile minimal
npm ci --prefix docs
scripts/ci.sh
```

The [verification guide](./docs/guides/index.md) lists the tools for browser tests, coverage and comparison with a pinned web checkout. Consumers of the Rust crates can use the bundled browser code without installing Node.

## NIP-5D event compatibility

Current publications sign a direct `x` hash over the original HTML. The shell checks the signed event and bytes before adding the prelude to `srcdoc`. Older aggregate events have a separate reader. See the [compatibility register](./docs/compatibility.md) and [protocol revisions](./docs/reference/protocols.md) for the execution rules and draft heads.

## License

[MIT](./LICENSE) © 2026 Kehto contributors.
