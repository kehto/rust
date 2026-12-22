# Register a service

Use `ServiceHandler` when your host already has the provider. This example serves a fixed palette. It handles one request and returns the request ID. The [reference service](./add-reference-service.md) also supports live updates.

```rust
use kehto_runtime::{Runtime, ServiceDescriptor, ServiceHandler};
use serde_json::{Value, json};

struct Paper;

impl ServiceHandler for Paper {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("theme", "1.0.0")
    }

    fn handle_message(&mut self, _: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        if message["type"] != "theme.get" {
            return;
        }
        let Some(id) = message["id"].as_str() else { return };
        send(json!({
            "type": "theme.get.result",
            "id": id,
            "theme": { "colors": {
                "background": "#fffef9", "text": "#152f29", "primary": "#206349"
            }}
        }));
    }
}

fn install(runtime: &mut Runtime) {
    runtime.register_service("theme", Paper);
    assert!(runtime.has_service("theme"));
}
```

The registration key is the domain. The descriptor identifies the implementation. Use the runtime to [grant the read](./grant-capability.md) and the bridge to expose `theme`. Calling a handler directly in a unit test skips runtime policy.

## Deferred results

Retain the `ServiceRuntimeContext` passed to `on_registered`. Before starting work, obtain an `endpoint(window_id)` from the authenticated argument. If a provider needs a scoped grant, call `authorize_with_signal` for the operation and its exact requirements. Check the signal before each delayed side effect. Do not retain an applet payload as the source of authority.

Use `endpoint.reply(value)` for a later response to an already admitted request. Use `endpoint.push(value)` for an event. When an individual stream can close before the host drains an event, use `endpoint.push_with_signal(value, &signal)` and cancel the signal on close. A false result means the event was refused or the queue is full. Let the host drain the runtime and route deliveries by their original tokens.

## Cleanup

Release provider resources in `on_window_destroyed`, `on_capability_revoked`, `on_permission_revoked` and `on_unregistered` as appropriate. Replacing a service retires the previous context. Test a delayed response while a window name is being reused.

A custom host domain can declare request and push maps with `message_capabilities` and `push_capabilities`. The host must explicitly expose the extension to that session. The bundled web projection provides only the [documented browser bindings](../reference/protocols.md). A native extension needs its own client binding.
