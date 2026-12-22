# Documentation site

The Rust manual and rustdoc share one Pages artifact. VitePress builds the
manual into `site/`. The documentation script copies the matching Rust API
into `site/api/` and checks the links between them. It also generates the
[Web to Rust lookup](../reference/lookup.md) from the checked-in Web declarations
and this build of rustdoc. The Web manual has its own build and release.

## Build and preview

From the repository root, use the [CI toolchain](./index.md#match-the-ci-toolchain)
and install the documentation dependencies from their lockfile.

```sh
npm ci --prefix docs
scripts/docs.sh
npm --prefix docs run preview
```

Open the printed URL under `/rust/`. Follow a package's Rust API link and
confirm it reaches a page from the same build. Stop the preview server
with Ctrl+C.

| While editing | Command |
| --- | --- |
| Preview live Markdown changes | `npm --prefix docs run dev` |
| Exercise the documentation and pin checks offline | `node --test scripts/ci-docs.test.mjs` |
| Check protocol links against the local pins | `node scripts/protocols.mjs --check` |
| Check pages, README links and navigation | `node scripts/check-docs.mjs` |
| Build the public Rust API for the manual and Web comparison | `scripts/rustdoc.sh` |
| Compile and run Rust examples from the manual | `cargo test --locked --doc -p kehto-doc-tests` |
| Recheck an assembled artifact | `node scripts/check-docs.mjs --built` |

Run `scripts/docs.sh` before submitting changes. It treats rustdoc warnings
as errors. Use the built preview for the Rust API and the lookup. The live
Markdown server only serves the manual.

## Add a guide or how-to

1. Put a task in `docs/how-tos/`, an explanation in `docs/concepts/` or
   a maintenance procedure in `docs/guides/`.
2. Add a link from the nearest index and a sidebar entry in
   `docs/.vitepress/navigation.mjs`. Sidebar paths omit the extension.
   A trailing slash selects that directory's `index.md`.
3. Link between Markdown pages with relative `.md` paths. VitePress applies
   the configured `/rust/` base to the published site.
4. For a Rust code block, add the source document to `tests/docs/src/lib.rs`
   following the existing `include_str!` entries. The same check covers
   Rust examples in the project, crate and host READMEs.

## Add or update a package page

Each public package needs `crates/<slug>/README.md` and
`docs/packages/<slug>.md`. Add its slug to the `packages` list in
`docs/.vitepress/navigation.mjs` and link it from `docs/packages/index.md`.
Describe the package boundary, dependencies and first useful call.

Copy the exact version from Cargo metadata into the package table. A
workspace release at 0.1.0 uses this row.

```md
| Version | `0.1.0` |
```

For a library, link to the generated crate index. For example,
`kehto-rate-limit` uses `/api/kehto_rate_limit/index.html`. The CLI page
covers the executable and links to `/api/kehto_cli/index.html` for embedders.
If a link fails, inspect the generated files in
`site/api/`, correct the source Markdown and rebuild.

## Update protocol references

The [revision table](../reference/protocols.md) comes from `protocols.lock.json`.
Run `node scripts/protocols.mjs --live` to compare pinned heads with GitHub.
Review changes against the affected wire contracts and [Web comparisons](../parity.md).
After an intentional pin change, run `node scripts/protocols.mjs --write`
and inspect the generated diff.

## Publish from main

The [Pages workflow](https://github.com/kehto/rust/blob/main/.github/workflows/pages.yml)
builds on a push to `main` or a manual run from `main`. Set the Pages
source to GitHub Actions as described in [release setup](../maintainers/releasing.md#publish-documentation).
The build checks `site/index.html` before uploading `site/`. The deploy
job uses the `github-pages` environment and reports the resulting URL.

For a failed build, reproduce `scripts/docs.sh` at the workflow commit.
For a successful build followed by a failed deployment, check the Pages
source and the environment's branch rules. Publishing the manual does not
publish a crate.
