# Rust API reference

The [published manual](https://kehto.github.io/rust/) includes rustdoc for the same commit under `/rust/api/`. Follow a crate link to see its modules, types, trait implementations and examples. Use the guide for integration choices and the first call for a concrete signature.

| Crate | Guide | First call |
| --- | --- | --- |
| [`kehto_acl`](/api/kehto_acl/index.html) | [acl](../packages/acl.md) | [`create_state`](/api/kehto_acl/fn.create_state.html) |
| [`kehto_firewall`](/api/kehto_firewall/index.html) | [firewall](../packages/firewall.md) | [`evaluate_permissions`](/api/kehto_firewall/fn.evaluate_permissions.html) |
| [`kehto_rate_limit`](/api/kehto_rate_limit/index.html) | [rate-limit](../packages/rate-limit.md) | [`create_rate_limiter`](/api/kehto_rate_limit/fn.create_rate_limiter.html) |
| [`kehto_runtime`](/api/kehto_runtime/index.html) | [runtime](../packages/runtime.md) | [`create_runtime`](/api/kehto_runtime/fn.create_runtime.html) |
| [`kehto_shell`](/api/kehto_shell/index.html) | [shell](../packages/shell.md) | [`create_shell_bridge`](/api/kehto_shell/fn.create_shell_bridge.html) |
| [`kehto_services`](/api/kehto_services/index.html) | [services](../packages/services.md) | [`create_theme_service`](/api/kehto_services/fn.create_theme_service.html) |
| [`kehto_mocks`](/api/kehto_mocks/index.html) | [mocks](../packages/mocks.md) | [`create_mock_nap_environment`](/api/kehto_mocks/fn.create_mock_nap_environment.html) |
| [`kehto_nip`](/api/kehto_nip/index.html) | [nip](../packages/nip.md) | [`verify_artifact`](/api/kehto_nip/nip5d/fn.verify_artifact.html) |
| [`kehto_wm`](/api/kehto_wm/index.html) | [wm](../packages/wm.md) | [`create_wm_service`](/api/kehto_wm/fn.create_wm_service.html) |
| [`kehto_conformance`](/api/kehto_conformance/index.html) | [conformance](../packages/conformance.md) | [`run_conformance`](/api/kehto_conformance/fn.run_conformance.html) |
| [`kehto_cli`](/api/kehto_cli/index.html) | [cli](../packages/cli.md) | [`run_kehto_cli`](/api/kehto_cli/fn.run_kehto_cli.html) |

## Build a local copy

```sh
RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --all-features --no-deps
cargo doc --locked --no-deps -p kehto-shell --open
```

Open `target/doc/kehto_runtime/index.html` or the corresponding crate directory. For the matching searchable manual, run `npm ci --prefix docs` and `scripts/docs.sh`, then follow [the preview instructions](../guides/docs-site-runbook.md).

## Find a TypeScript name

Look in [the migration guides](../migrations/index.md) for common call patterns. Run `node scripts/parity.mjs audit` after building rustdoc to compare public signatures with the pinned Web inventory. Some operations that touch the DOM run in the [parent module](../how-tos/webviews.md). Wire names keep their original capitalization.
