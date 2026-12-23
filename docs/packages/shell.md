# Browser shell

The shell binds a verified applet to a sandboxed iframe and a Rust runtime. Its trusted parent is a small JavaScript module that can run inside a webview. Your app chooses the view, event loop and IPC.

| Package | `kehto-shell` |
| --- | --- |
| Version | `0.1.0` |
| Web counterpart | [`@kehto/shell`](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d/packages/shell) |
| Reference | [Rust API](/api/kehto_shell/index.html) · [Crate README](https://github.com/kehto/rust/tree/main/crates/shell) |

## Pick an integration

| Starting point | Entry point |
| --- | --- |
| Existing runtime | `create_shell_bridge(runtime)` |
| Custom policy or event observers | `ShellBridge::with_options` and `ShellBridgeOptions` |
| Approved browser sources | `BrowserAdmissionRequest` and `admit_browser_document` |
| Nonblocking permission UI | `begin_browser_admission`, `poll_browser_admission` and `answer_browser_admission` |
| Trusted parent in a webview | `WEB_PROJECTION_JS` and its `mountNapplet` export |
| Local interval requests with transferable buffers | [FLOW processor](../how-tos/flow.md) with `WEB_FLOW_JS` and `ShellBridge::flow_command` |
| Separate service or runtime thread | [Worker placement](../how-tos/worker-placement.md) |

Use `resolve_shell_environment` to inspect the available domains for a verified identity. `CapabilityHooks` can consult host availability and configuration. The bridge checks the prepared set again before binding. Detect a changed grant with `can_mount` after any delay.

## Mount and retire

1. Call `prepare_napplet` or `prepare_instance` with a verified artifact and a host-approved upper bound on domains.
2. Keep the `FrameId` in a trusted record. Mount `srcdoc` with the bundled module. Only the exact child window can perform the one-time channel handoff.
3. Use `accept_hello`, `handle_message` and `drain_deliveries`. The optional `shell` domain answers readiness independently of the transport.
4. Close with `close_frame` and dispose of the DOM mount. Observe `on_napplet_revoked` when Rust starts teardown. Release a pending slot even if preparation never reached a hello.

The [webview recipe](../how-tos/webviews.md) shows a parent adapter. The [browser approval UI](../how-tos/browser-approvals.md) is optional. Host renderers can instead present their own native prompts.

To [deliver an intent](../how-tos/intent-handoff.md), keep the chosen handler's catalog ID with the queued request. After the target binds, use `bridge.deliver_intent` to check the selected frame before sending.

## Lower-level pieces

The crate exposes CSP renderers, verified document preparation, metadata and persistence helpers, hooks and service proxies. A renderer alone cannot authenticate a browser event. Use the complete [NIP-5D policy](../policies/NIP-5D-CONFORMANCE.md) if you replace a projection component.

See the [shell migration guide](../migrations/SHELL-MIGRATION.md) and [browser binding inventory](../reference/protocols.md).
