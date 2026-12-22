# Working on Kehto Rust

## Start each session

1. Run `git status`, `git branch --show-current` and `git log --oneline -5`. Identify any work in progress before editing. Keep other contributors' changes intact.
2. **Start Codebase Memory yourself.** When `codebase-memory-mcp` is installed, check its daemon before the first graph lookup. If the startup hook reports that graph augmentation was skipped, perform this check immediately. Run the following in the same environment as the MCP server.

   ```sh
   if state="$(codebase-memory-mcp daemon status 2>&1)"; then
     printf '%s\n' "$state"
   else
     case "$state" in
       "daemon: not running"*)
         codebase-memory-mcp daemon start
         codebase-memory-mcp daemon status
         ;;
       *) printf '%s\n' "$state" >&2 ;;
     esac
   fi
   ```

   Reuse an active daemon. Confirm `daemon: active` before relying on it. Leave it running for other sessions. If startup fails, record the error and check the binary version, `CBM_CACHE_DIR` and `CBM_RUNTIME_DIR` against the MCP configuration. Preserve other processes and their indexes.
3. Use the installed `codebase-memory` skill. Confirm that `index_status` shows this checkout's absolute path. Run `index_repository` for this root if missing or stale, then verify the published index. Inspect symbols with `search_graph`, follow relationships with `trace_path` and use `get_code_snippet` for source. Check `check_index_coverage` on every path you rely on and read any missed ranges directly. If MCP disconnected, use `codebase-memory-mcp cli --quiet <tool> '<JSON arguments>'`. Report any gaps and verify against source. See the [CBM daemon guide](https://github.com/DeusData/codebase-memory-mcp/blob/v0.13.0/README.md).

## Change a contract

Use the GSD workflow for the size of the change. Keep scope and verification in `.planning/`. Work on a descriptive branch cut from current `main`. Keep additional worktrees in `~/.worktrees/kehto/`.

Check [protocols.lock.json](./protocols.lock.json) and read the owning document at the exact merged or draft revision before changing a wire type, fixture, policy or protocol explanation. Follow the [conformance policy](./docs/policies/NIP-5D-CONFORMANCE.md). Compare with the pinned web package and its floorplan. Cover dispatch, grants, the public API, affected reference services and mocks, the browser projection and teardown together. Record deliberate differences in [parity](./docs/parity.md).

Keep host choices out of the protocol crates. Link old behavior to its replacement, bound any warning on use and test both paths. Record limitations and retirement criteria in the [compatibility register](./docs/compatibility.md).

## Verify and ship

Run the focused crate tests while working. Use the [verification guide](./docs/guides/index.md) for workspace checks, parity, browser tests, coverage, docs and packaging. Commit code, tests and docs on the same branch. Stage paths explicitly, make small conventional commits and credit the authoring agent in a `Co-Authored-By` trailer.

Push the branch and open a PR against `kehto/rust`. Give the reason, exact protocol revisions, checks run, gaps and release impact. Route releases through [GitHub Actions](./docs/maintainers/releasing.md).
