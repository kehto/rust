# Browser binding

`prelude.html` comes from [Kehto web 0.40.0](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d/packages/shell) under the MIT license. The pinned shell renderer emits the entire binding, URI parser and realm locks. Cargo embeds the resulting template so users need no JavaScript build tools or network access.

The synchronizer checks the revision and the digest of the original output before it makes the following changes.

- Use the private channel adapter in `../port.js`. It captures the port operations before authored scripts run and dispatches a separate local event after the browser event finishes.
- Validate JSON payloads for INC. A topic payload may use up to 1 MiB of compact UTF-8 JSON. Larger payloads throw before sending. Each call to `inc.on` creates an independent registration.
- Keep the host-only LLM utilities outside the exposed namespace.
- State the compatibility warning frequency in the legacy intent listener diagnostic.

To verify the template, build the pinned web checkout with `pnpm install --frozen-lockfile` and `pnpm build`, then run this command from the Rust repository.

```sh
node crates/shell/src/projection/sync-prelude.mjs /path/to/kehto-web --check
```

Omit `--check` to regenerate the file. Review any upstream differences before changing the pinned revision and digest. Run the browser and binding tests after each update.
