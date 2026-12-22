# Domain discovery and grants

An applet discovers what the current document can use by reading `window.napplet`. The host decides which properties to inject before applet code runs.

## Five questions before a call

| Question | Where to look |
| --- | --- |
| What does the publisher require? | Every `R` tag on the selected, verified event. `O` marks an optional integration. |
| Can this host implement the interface? | The runtime's services, built-in handlers and the [available browser bindings](../reference/protocols.md). |
| Will the host expose it here? | Host policy, launch approval and the `grants` passed to the bridge. |
| Is the operation allowed? | Session liveness, request direction, the sender's ACL and any scoped decision or time budget. |
| Can a later event reach the applet? | A live registration, recipient policy and the original port. |

For a theme reader, a complete host registers a `theme` service, grants `theme:read` and offers `theme` for the frame. The ACL grant alone creates no browser object. A grant cannot turn a missing provider into an implementation.

## Optional readiness

The web projection can inject `theme` with no `shell`. A napplet checks `window.napplet?.theme` directly. If `shell` is exposed, `shell.supports("theme")` reads the local namespace.

The receiver installs its listener before it sends `shell.ready`. The binding retains the first trusted `shell.init` snapshot for readiness and the service list. Grants and identity already belong to the document. Neither a later init nor a fabricated list of service names can widen them.

## Changing a decision

Revoke the applicable operation when access ends. Drop delayed deliveries for retired endpoints. To give a document a different set of domain objects, close its port and prepare a fresh frame from the verified bytes. Field desk does this when a user changes storage access. It can publish a new palette in place because the theme domain itself stays available.

The [grant guide](../how-tos/grant-capability.md) covers the host calls. The [missing domain guide](../how-tos/unsupported-requires.md) shows how to report a failed launch.
