# Alpha status

Use Kehto Rust to build and test a host before relying on its API for a release. The NIP-5D draft, individual NAPs and the public Rust signatures can all change. The [comparison suite](./parity.md) pins a web revision so a new upstream commit cannot silently change what a test means.

## What to verify for your host

1. Confirm the parent document enforces its frame policy and that native handlers reject calls from subframes.
2. Keep the signer, encryption operations, relay credentials and privileged device handles on the host side.
3. Exercise teardown when the user closes, reloads or replaces a document. Test a late result while the window name is being reused.
4. Configure budgets for the resources you expose. Test permission denial, storage failure, unavailable providers and cancellation.
5. Check every domain you advertise against its [contract revision](./reference/protocols.md). A mock can demonstrate an exchange without providing a device or network service.

The supplied browser tests exercise the included parent module. Platform-specific IPC and webview settings still need tests in your application. See [using your own webview](./how-tos/webviews.md).

## Scope

The example has opinions about layout, local storage and grants. None of those choices is a required runtime dependency. A Rust equivalent of Paja and a combined documentation site are deferred. The web project continues to own browser authoring workflows.
