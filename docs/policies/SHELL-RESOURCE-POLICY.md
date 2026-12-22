# Shell resource policy

A host can run an applet without the network, resolve resources for it or approve an exact set of direct browser sources. Each mode changes the risk an applet can create. The bridge records the selected `BrowserLaunchMode` in the prepared document.

| Mode | Browser authority | Host obligations |
| --- | --- | --- |
| `Isolated` | Local content under the baseline CSP | Protect every granted service separately. |
| `MediatedResource` | Ask the host for approved bytes through `resource` | Enforce the [resource proxy contract](./RESOURCE-PROXY.md) and keep direct sources disabled. |
| `DirectNetwork` | Access only the approved directive and origin pairs | Explain the disclosure, recheck approvals and retire the document on withdrawal. |

## Baseline

The [projection](../how-tos/webviews.md) seals ordinary network paths, worker creation, child frames, objects, forms and base changes. The document can run its inline code and use the local resources permitted by the CSP. Keep the realm protections enabled. The native webview still needs an appropriate navigation delegate and a parent-only command interface.

For remote images or artwork, prefer a mediated resolver. Keep signing keys, application cookies and provider tokens out of the applet. The CSP restricts browser behavior. A Rust HTTP client or relay transport requires its own access checks.

## Direct sources

Use `BrowserAdmissionRequest::new` and its `remote_sources` field with `admit_browser_document` for explicitly approved sources. A `BrowserRemoteSource` pairs a CSP directive with one origin. Scope the decision to both. Keep credentials, paths and wildcards out of the origin. A WebSocket destination belongs to `connect-src`. A network grant for an image cannot authorize a remote script.

Direct access may expose address, timing and request data to the remote party. It also lets a permitted remote script change after publication. Only enable it under a deliberate policy. The signed artifact hash covers the original document.

A required `resource` declaration conflicts with direct sources and causes an admission error. An optional `resource` declaration is omitted in direct mode and recorded in `omitted_optional`. A missing approval adapter prevents direct admission. See [draft contracts](./EXPERIMENTAL.md) for the difference between host policy and an applet-facing interface.

## Withdrawal

An admitted document has a fixed browser policy. To narrow that policy, revoke the document, stop outstanding I/O, close the port and mount a fresh copy. Test the transition while a response is queued. A callback captured by the old service must never reach the replacement.
