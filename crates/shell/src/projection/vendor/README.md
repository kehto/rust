# Browser binding

`prelude.html` comes from [Kehto web 0.40.0](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d/packages/shell) under the MIT license. The pinned shell renderer emits the entire binding, URI parser and realm locks. Cargo embeds the resulting template so users need no JavaScript build tools or network access.

The synchronizer checks the revision and the digest of the original output before it makes the following changes.

- Use the private channel adapter in `../port.js`. It captures the port operations before authored scripts run and dispatches a separate local event after the browser event finishes.
- Keep each operation's wire type and request ID under the binding's control when projecting user-supplied fields.
- Validate JSON payloads for INC. Strings and keys must be valid Unicode. Use plain objects, dense arrays and at most 120 nested containers, leaving room for the native IPC envelope. A topic payload may use up to 1 MiB of compact UTF-8 JSON. Invalid and oversized topic payloads throw before sending. Each call to `inc.on` creates an independent registration.
- Use the independently pinned FLOW expression only for documents granted `flow`. Guest callbacks run in a fresh task so a real message event never exposes its port.
- Keep the host-only LLM utilities outside the exposed namespace.
- State the compatibility warning frequency in the legacy intent listener diagnostic.

The host can set `NappletCompatOptions.intent_over_inc` to false for strict NAP-INTENT buffering. With the web-compatible default, an exact-topic legacy listener can consume a delivery in the absence of `intent.onDelivery`. It warns once per frame. The binding never sends intents through the runtime as INC messages.

To verify the template, build the pinned web checkout with `pnpm install --frozen-lockfile` and `pnpm build`, then run this command from the Rust repository.

```sh
node crates/shell/src/projection/sync-prelude.mjs /path/to/kehto-web --check
```

Omit `--check` to regenerate the template and `patch-lines.json`. This manifest records the finished file's SHA-256 and one-based line numbers of local edits for browser coverage. The separate `port.js` adapter has its own coverage target. Review any upstream differences before changing the pinned revision and digest. Run the browser and binding tests after each update.

Run the standalone binding tests and reproduce both sets of generated files in a temporary directory with Node 22 or newer.

```sh
node --test crates/shell/src/projection/binding.test.mjs
node crates/shell/src/projection/check-maintainers.mjs /path/to/kehto-web
```

The second command requires 100% line, branch and function coverage in the selected generators. Each generated event must verify. The comparison allows fresh signing randomness while checking every other field, including event IDs.

## FLOW assets

`flow.lock.json` pins [napplet/web](https://github.com/napplet/web/tree/08cd0ade620126edac8a1ea089c4583a261d2100)
and its MIT license. The `@napplet/core` binding and inspector are standalone
expressions inserted into the existing guest prelude and trusted parent.
The renderer does not install a second namespace or open another port.

```sh
sdk="$(mktemp -d)/sdk"
git clone --filter=blob:none --no-checkout https://github.com/napplet/web.git "$sdk"
git -C "$sdk" checkout --detach 08cd0ade620126edac8a1ea089c4583a261d2100
pnpm --dir "$sdk" install --frozen-lockfile --filter @napplet/core... --ignore-scripts
pnpm --dir "$sdk" --filter @napplet/core build
node crates/shell/src/projection/sync-flow.mjs "$sdk" --check
node crates/shell/src/projection/check-maintainers.mjs /path/to/kehto-web "$sdk"
```

Omit `--check` to rewrite the two expressions and `LICENSE.napplet`.
The synchronizer verifies the revision, source and rendered bytes first.
Review those inputs and the draft protocols before updating a digest.
