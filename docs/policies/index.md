# Host responsibilities

A verified document can still ask for expensive or sensitive operations. The signature identifies what ran. Your application decides which resources it can reach and how to ask the user.

## Before opening a window

- Match the requested publication. Check the signature and original bytes. Stop if the signed digest or required domains fail. Follow the [NIP-5D policy](./NIP-5D-CONFORMANCE.md).
- Decide which providers actually work. Offer a limited set of domains for this launch. Start from a restrictive ACL and supply [scoped approvals](../firewall-approvals.md) when a request can act outside the document.
- Configure a trusted parent and verify that subframes cannot invoke native commands. Set explicit resource limits, navigation policy and a mount deadline.
- Pick [a network policy](./SHELL-RESOURCE-POLICY.md) for the frame. Check each provider independently, including a relay or media backend that operates outside the iframe's CSP.

## While the applet runs

| Host boundary | What to keep on the trusted side |
| --- | --- |
| Identity | Frame handles, verified principal, stable instance slots and registration tokens |
| Account | Keys, credentials, signing, encryption and account selection |
| Data | Per-publication storage, quotas, device handles and private caches |
| Network | Destination selection, DNS and redirect checks, [resource decoding](./RESOURCE-PROXY.md) and cancellation |
| Interaction | Prompts, focus, visibility, notification actions and device pickers |
| Diagnostics | Redaction, retention and access to logs |

When a session ends, close the port and release subscriptions, provider jobs, approval waits and any pinned cache entries. Keep persistent user data until the user chooses to remove it. Reject late work even if another document now uses the same slot.

## Before calling a host ready

Run [the verification suite](../guides/index.md), test revocation with your real providers and exercise the native IPC boundary in each target webview. A passing mock, a conformance report and an engine test answer different questions. Review [the experimental contract policy](./EXPERIMENTAL.md) whenever a draft changes.
