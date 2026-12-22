---
outline: false
---

<script setup>
import ApiLookup from '../.vitepress/theme/ApiLookup.vue'
</script>

# Web to Rust lookup

Search a Web export, Rust name or a method such as `WmService.window.move`. Open a Rust link for the full API. Expand a result to compare the declarations.

<ApiLookup />

## How to read the results

The [Web snapshot](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d) counts re-exports at each import path. A Rust candidate is a name match or a mapped receiver. Check the arguments, return type and [behavioral comparisons](../parity.md) before substituting a call.

A browser binding runs in the [trusted parent](../how-tos/webviews.md). An unmatched member may live on a differently named trait, a nested adapter or the host itself. The [migration guides](../migrations/index.md) explain the larger changes in responsibility.

Reading on GitHub? Use the [interactive lookup on Pages](https://kehto.github.io/rust/reference/lookup.html) or [generate the Markdown report locally](../parity.md#find-a-matching-rust-api).
