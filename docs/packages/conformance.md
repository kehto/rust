# Runtime conformance

Use `kehto-conformance` to run protocol probes against a host and render the results. The engine records evidence for both shell-present and shell-absent variants. The [CLI](./cli.md) is a thin way to run the same checks.

| Package | `kehto-conformance` |
| --- | --- |
| Version | `0.1.0` |
| Web counterpart | [`@kehto/conformance`](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d/packages/conformance) |
| Reference | [Rust API](/api/kehto_conformance/index.html) · [Crate README](https://github.com/kehto/rust/tree/main/crates/conformance) |

## Run a target

```rust
use kehto_conformance::{
    ReporterName, RunOptions, create_kehto_target, format_report, run_conformance,
};

let mut host = create_kehto_target();
let run = run_conformance(&mut host, RunOptions::default()).unwrap();
assert!(run.ok);
let document = format_report(&run, ReporterName::Json);
let report: serde_json::Value = serde_json::from_str(&document).unwrap();
assert_eq!(report["schema"], 1);
assert_eq!(report["summary"]["fail"], 0);
```

The default `kehto` feature supplies the Rust target and its fixtures. Disable it for a consumer that only needs the engine, contract types or reporters. Implement `ConformanceTarget` to attach another host. Use `run_conformance_with` for an explicit scenario set and a per-check callback.

## Interpret the result

- A **pass** records the behavior observed for this target and variant.
- A **skip** can indicate an unavailable browser observation, an absent optional domain or a check that has no applicable request or push.
- A **spec gap** identifies a contract ambiguity or disagreement. Read its detail and the pinned source.
- A **failure** has a severity. The CLI's success status depends on error-severity failures.

The summary distinguishes operations with wire coverage from operations with semantic assertions. A successful run can still contain skips, warnings and gaps. Inspect the transcript and revision list before making a claim about a domain.

## Read the current catalog finding

The full profile reports `catalog/package-field-drift` once with NAP-SHELL present and once with it absent. Both variants compare the same contracts.

- [NAP-IDENTITY at `005a70f`](https://github.com/napplet/naps/blob/005a70fd3e3f80f8221219c298c3a74170735b82/naps/NAP-IDENTITY.md) marks `profile` optional in its wire table. The method returns a profile or `null`. Kehto requires the field on success. [Amendment #155](https://github.com/napplet/naps/pull/155) addresses the disagreement.
- [NAP-UPLOAD draft #33 at `f5cc981`](https://github.com/napplet/naps/blob/f5cc981e527e2cc1572793a7a6e5082e5271ac49/naps/NAP-UPLOAD.md) requires `result` in the upload reply table and recommends a top-level error when no upload was created. Kehto checks for data on success, permits that early error and expects a structured result once an upload exists.
- The report also retains the input from `@napplet/nap@0.45.1`. Its query declarations allow successful replies without `info` or `status`. See [the package report](https://github.com/napplet/web/issues/383) and [Web tracking issue](https://github.com/kehto/web/issues/518). The Rust checks still require those fields on success.

For DOM enforcement use the [browser target](./cli.md). For matching behavior across the two toolkits, use [web replay](../parity.md). These exercises answer different questions.
