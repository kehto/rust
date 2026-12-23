# Bind authorized NAP-FLOW sessions

Implement [draft 170](https://github.com/napplet/naps/blob/6a8139cd79629c8c0c44ac62d8e10f3d4ffd9de8/naps/NAP-FLOW.md) on the existing NIP-5D Web projection. The shell selects a verified registration and a format. The runtime keeps the open descriptor, issues IDs and accounts for pending requests. The Web binding requires [the payload and transfer revision](https://github.com/napplet/naps/blob/e52e4538d4b4f20ab644c51eadb8063fc2ff4adb/projections/web.md).

1. Reserve the domain and bind the runtime service to exact registration tokens and the host's grants. Exercise intervals, capacity, correlation, cancellation, overload, expiry and teardown on the native host and worker.
2. Pin the guest binding and payload inspector from napplet/web. Reproduce the offline assets and exercise them in the locked namespace on real signed documents. Keep buffers inside the authenticated Web transport.
3. Exercise the same synchronous runtime from a browser Wasm host. Verify transfer, aliases, policy changes, registration reuse and failure. Record revision differences, limitations and the tested coverage in the verification summary.
