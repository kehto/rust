# Browser approval controls

The shell includes the MIT-licensed [Kehto Web approval controls](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d/packages/shell/src)
and their [firewall rule helpers](https://github.com/kehto/web/blob/cce65053597a0145130761c2a3689e3a4649d55d/packages/firewall/src/permission-rules.ts).
The source revision is `cce65053597a0145130761c2a3689e3a4649d55d`. See [LICENSE](LICENSE).

From the Rust workspace, run the following command against the built, pinned
Web checkout. Omit `--check` to regenerate the files.

```sh
node crates/shell/src/approval/sync-ui.mjs /path/to/kehto/web --check
```

The script uses the Web lockfile's esbuild version and checks the unmodified
bundle digest. It replaces the runtime import with the pure rule helpers and
the Web grant prefix. It adds private hooks for asynchronous Rust decisions,
revocation, recovery, status and rule edits. It uses the presenter's default
when editing is disabled, hides standing choices during Rust launch admission,
and warns once about imported rule grants. Answer observers get a frozen
copy. The CSS comes from the same package and stays opt-in. The browser
coverage check uses the digest and changed lines in `patch-lines.json`.

Serve the Rust constant `WEB_APPROVAL_JS` as one ES module in the trusted
parent. The two JavaScript fragments share module scope with `adapter.js`.
