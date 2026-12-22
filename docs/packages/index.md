# Choose crates

Build your host around a runtime, choose the providers it needs and add a shell only where a browser is involved. Cargo packages use hyphens, and Rust paths use underscores. For example, `kehto-rate-limit` is imported as `kehto_rate_limit`.

| Package | Use it to… | First call |
| --- | --- | --- |
| [`kehto-acl`](./acl.md) | Compute pure grants, blocks, quotas and message requirements. | `create_state` |
| [`kehto-firewall`](./firewall.md) | Evaluate and store scoped decisions. | `evaluate_permissions` |
| [`kehto-rate-limit`](./rate-limit.md) | Manage prompt, operation and startup budgets. | `create_rate_limiter` |
| [`kehto-runtime`](./runtime.md) | Bind sessions, dispatch envelopes and own subscriptions. | `create_runtime` |
| [`kehto-shell`](./shell.md) | Project a verified document into a webview. | `create_shell_bridge` |
| [`kehto-services`](./services.md) | Connect domains to trusted host providers. | `create_theme_service` |
| [`kehto-mocks`](./mocks.md) | Build a deterministic test environment. | `create_mock_nap_environment` |
| [`kehto-nip`](./nip.md) | Verify an artifact or parse Nostr discovery records. | `verify_artifact` |
| [`kehto-wm`](./wm.md) | Track window state, focus and layout. | `create_wm_service` |
| [`kehto-conformance`](./conformance.md) | Probe a host and render its report. | `run_conformance` |
| [`kehto-cli`](./cli.md) | Run the host checks with a command or local UI. | `run_kehto_cli` |

## Common combinations

### Test a service headlessly

Use `kehto-runtime` with a handler of your own or one from `kehto-mocks`. Supply a trusted test session and a narrow domain list. The [runtime walkthrough](../tutorials/runtime-implementation.md) uses a real theme provider.

### Embed a web applet

Add `kehto-nip` for the event and bytes, `kehto-shell` for the sandbox and `kehto-services` for the providers. Keep UI choices in your app. [Field desk](../tutorials/minimal-host-shell.md) also uses `kehto-wm` for window management. A host that already owns a window manager can skip this dependency.

### Share policy across hosts

The ACL, firewall and rate limiter each work independently. They hold different kinds of state. Share durable grants only within the intended account and profile. Scope session decisions and counters to the correct lifecycle. See [firewall approvals](../firewall-approvals.md).

### Check a release

Use `kehto-cli` to run the supplied target or `kehto-conformance` to implement a target for your host. [The comparison suite](../parity.md) also records exact public declarations and wire behavior for the pinned TypeScript packages.

## Add a path dependency

From a host project, use `cargo add --path /path/to/kehto-rust/crates/runtime`. Replace `runtime` with the directory for the crate you want. Every guide links to the matching [generated API](../reference/api.md) and source. To reproduce the complete workspace, use the checked-in lockfile.
