# Choose a task

The guides assume you can already run [Field desk](../tutorials/minimal-host-shell.md). Pick the change you want to make in your own shell.

| Change | Guide |
| --- | --- |
| Load an event and HTML from separate providers | [Verify a gateway artifact](./verify-gateway-artifact.md) |
| Save downloads across repeated opens | [Cache verified bytes](./implement-napplet-artifact-cache.md) |
| Decide whether an applet can run | [Handle missing domains](./unsupported-requires.md) |
| Attach the Rust host to an existing application | [Use your own webview](./webviews.md) |
| Expose one operation or revoke access | [Grant a capability](./grant-capability.md) |
| Bring a host provider into the runtime | [Register a service](./register-service.md) |
| Reuse an existing implementation | [Add a reference service](./add-reference-service.md) |
| Process clocked intervals on one local session | [Run a local FLOW processor](./flow.md) |
| Let an applet open a feed in another applet | [Hand off an intent](./intent-handoff.md) |
| Run work outside the foreground loop | [Place services on workers](./worker-placement.md) |
| Diagnose an empty frame or missing response | [Debug the port handoff](./debug-postmessage.md) |

Use the [Rust API](../reference/api.md) for all parameters and return types. The [migration guide](../migrations/index.md) maps common names from TypeScript.
