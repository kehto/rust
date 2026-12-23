# Run a local FLOW processor

Use [draft NAP-FLOW](https://github.com/napplet/naps/blob/6a8139cd79629c8c0c44ac62d8e10f3d4ffd9de8/naps/NAP-FLOW.md)
when the shell chooses a processor and requests work at positions on a clock.
Each flow belongs to one verified document. The shell can request overlapping
intervals, accept results out of order and cancel work that has lost its value.

::: warning Draft Web binding
The Web binding requires [the payload and transfer proposal](https://github.com/napplet/naps/blob/e52e4538d4b4f20ab644c51eadb8063fc2ff4adb/projections/web.md).
The [pinned NIP-5D wire wording](https://github.com/dskvr/nips/blob/c56ab13d448b9995db58885813e9901569a96218/5D.md)
specifies JSON objects. Binary FLOW remains experimental until that wording
allows these payloads and the projection prerequisite lands.
:::

## Choose a document

Build the [browser host example](https://github.com/kehto/rust/tree/main/examples/flow-web)
and include its three static assets with the trusted parent. Provide a live
container, the signed manifest event and the original HTML as a `Uint8Array`.
Make the user's processor selection before mounting. The example verifies
the event and exact bytes with `kehto-nip` and grants only `flow`. A format
name cannot admit a document.

```js
import { createHost } from "./host.js";

const host = createHost({
  authorize: (slot, offer) => slot === "preview" && offer.format === "example.invert",
});
const view = host.mount("preview", container, manifestEvent, originalBytes);
if (!await view.ready) throw new Error("Processor unavailable");
const processor = host.flow.open("preview", {
  format: "example.invert", ticksPerSecond: 25, capacity: 2,
}, {
  onResult(result) {
    if ("error" in result) return showFailure(result.id, result.error);
    if (result.payload instanceof Uint8Array) showPreview(result.id, result.payload);
  },
  onClosed(reason) { clearPreview(reason); },
});
if (!processor) throw new Error("Opening refused");
```

The example keeps `Processor`, the Rust frame identifier and the service in
the trusted parent. `view.ready` resolves after the original iframe hands
off its private port. No extra connection or discovery step is required.
The shell may narrow the selected registration with `authorize` at each
opening. Use `view.revoke()` on withdrawal and `view.frame.destroy()` when
removing the component. Both retire pending work.

## Request an interval

```js
const input = new Uint8Array([0, 100, 255]);
const id = processor.pull(20, 1, input, { transfer: [input.buffer] });
if (id === null) keepForLater(input);
```

Tick 20 starts at 0.8 seconds on this clock. The exclusive end is 21.
Use an explicit `null` for no input. Successful transfer detaches the listed
buffer at handoff. Omitting `transfer` or passing an empty list takes a
snapshot. A view carries **every byte of its backing buffer**. Isolate
private bytes before sending. A local refusal leaves ownership with the caller.

| Host operation | Local result |
| --- | --- |
| `pull(start, length, value, options?)` | Fresh ID or `null` if unavailable, invalid interval, over the local budget or at capacity |
| `cancel(id, "cancelled")` or `cancel(id, "expired")` | `true` for a retired pull handed off to the processor. A later result is ignored. |
| `signal(value, options?)` | `true` if posted. Install an `onSignal(value)` observer for formats with inbound signals. |
| `close(reason?)` | `true` only for the first local close. The default reason is `closed`. |

A return value describes local acceptance. The shell releases the pull's
place before `onResult` runs. Inspect `processor.outstanding` to decide when
to issue more work. The shell owns deadlines. Signal traffic never frees
a place. A failed result ends just that pull. A missing signal handler,
throwing consumer or failed handoff closes the flow with `failed`.

## Handle the opening in the napplet

Install the listener in the signed document. A processor can reject a format
or clock by closing immediately.

```js
window.napplet.flow.onOpened(handle => {
  if (handle.format !== "example.invert" || handle.ticksPerSecond !== 25) {
    handle.close();
    return;
  }
  handle.onPull(({ id, payload }) => {
    if (!(payload instanceof Uint8Array)) return handle.fail(id, "Expected bytes");
    const output = payload.map(value => 255 - value);
    handle.reply(id, output, { transfer: [output.buffer] });
  });
});
```

Register `onPull`, `onCancel`, `onSignal` and `onClosed` during the opening
when order across kinds matters. Each returns an unsubscribe function.
The binding queues deliveries for the first listener of each kind.
Cancellation removes undelivered work. An answer to a cancelled or settled
ID returns `false`. A late `onClosed` listener still receives the terminal reason.

## Keep the data local

After loading the host and selecting a verified artifact, every FLOW operation
works offline. No message goes to a signer, relay or network service. Treat
the format, error text and every payload as data even when a value looks
like a URL or contains a second operation. Validate the output against the
agreed format. To chain two processors, submit that value in a **new pull**
on the next processor. Never forward the first envelope.

Values can contain finite numbers, booleans, text, null, plain records,
dense arrays, fixed `ArrayBuffer` objects and numeric typed arrays including
BigInt views. Aliases, view offsets and floating-point bits survive handoff.
Cycles, shared or resizable storage, `DataView`, ports and handles are excluded.
A transfer list contains distinct, attached buffers reachable from the value.
Invalid values and lists throw before sending. Local size exhaustion refuses
the send. An invalid incoming message on a live flow closes it as `invalid`.
Resource exhaustion closes it as `overloaded`.

| Host policy | Limit |
| --- | --- |
| Flows per registration | 256 |
| Outstanding pulls per flow | Offered capacity from 1 to 1,024 |
| One value and combined outstanding inputs per registration | 256 MiB each, counting every distinct backing store in full once per value |
| Signals per registration | 4,096 and 256 MiB per direction in a one-second window |
| Format and result error | 4,096 and 65,536 UTF-16 code units respectively |
| Web inspection | 65,536 visited nodes and depth 32 |
| Pending guest deliveries | 1,024 per kind, subject to a 256 MiB shared payload budget and a 1,024-event task queue |

## Integrate a different host

Register `FlowService::new(on_withdrawal)` under `flow` on the runtime owning
the sessions. Set explicit domain grants and use the [capability hooks](./grant-capability.md)
to limit availability by verified identity. For scoped admission on Wasm,
provide the permission adapter with a monotonic platform clock.

Use `WEB_FLOW_JS` in the trusted parent. Pass `flow.bind(windowId, gate)` as the
`flow` option to `mountNapplet`. Model the synchronous gate on the example's
`Processor` methods. They call `ShellBridge::flow_command` with the original
`FrameId` for every operation. This works with a local runtime or a runtime
worker. Keep payload objects and the transfer list in the projection. Rust
receives control fields and validated sizes. The general JSON dispatch,
message filters and delivery queue cannot carry these values.

Use the withdrawal hook to schedule `binding.withdraw(flowId)` on the exact
registration that lost its grant. Return from the hook before reentering
Rust. A replacement can reuse the same window name. Do not select a
destination by any name or field supplied by processor code.
