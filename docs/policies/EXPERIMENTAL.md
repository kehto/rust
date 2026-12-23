# Draft and experimental contracts

Kehto Rust follows a pinned set of NAPs. A draft can be part of the implementation while its pull request is still open. [The revision table](../reference/protocols.md) distinguishes merged text from a draft and records which domains the bundled browser code can project.

## Decide what to implement

1. Check the owning contract and whether the domain is on the NAP implementation track. Read its wire table, errors, lifecycle, caller identity and security requirements at the exact revision.
2. Compare the upstream typed package, web implementation, Rust handler, mock, binding and tests. A named export alone cannot settle a wire disagreement.
3. Preserve a documented compatibility path where permitted. Test its warning and canonical replacement. If the contract forbids older behavior, reject it and record the reason.
4. Recheck the upstream revision before shipping a change. Update fixtures only after reviewing their behavior. The [comparison guide](../parity.md) explains how to replay the reference.

## Current limits

[Draft FLOW](../how-tos/flow.md) uses the existing bound port with a
separate payload and transfer proposal. Both its Web prerequisite and
matching NIP-5D wire wording are pending. It stays opt-in. The [revision
table](../reference/protocols.md) pins both proposals.

The tracked registry excludes the [LLM proposal](https://github.com/napplet/naps/pull/134) and defers the [CLASS family](https://github.com/napplet/naps/pull/16) and [CONNECT proposal](https://github.com/napplet/naps/pull/19). Their proposed applet APIs are outside this release. The [model provider helpers](../llm.md) belong to the host. A [browser source decision](./SHELL-RESOURCE-POLICY.md) belongs to the host as well.

Kehto Web includes experimental switches on certain realm protections. This projection keeps the nested-context and resource-hint protections enabled. A private host extension must have explicit routes and grants. It cannot change a standard NAP's request direction or stand in for an unavailable required domain.

For an upstream update, record the affected field, expected wire result, actual result and a minimal fixture that can run independently. Keep the local decision, comparison and retirement conditions in the [compatibility register](../compatibility.md).
