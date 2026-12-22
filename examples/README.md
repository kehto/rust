# Kehto examples

[Field desk](./host-shell/) opens one signed applet in a browser. The Rust host chooses the theme, manages the window and decides whether the applet can keep state.

From the workspace root, run `cargo run --locked -p kehto-host-shell` and open the full URL printed by the process. The example uses a local fixture and needs no relay account, signer or external service.
