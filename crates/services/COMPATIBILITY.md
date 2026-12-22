# Service compatibility register

`kehto-services` owns the paths below. Each host-only path keeps an existing
web integration usable while a shell adopts scoped approval. The service warns
on first use of that path, once per service instance, through
[`LegacyWarning`](src/approval.rs). A host can redirect that message to its
diagnostic sink. The warning contains migration advice and a stable ID.
Canonical calls stay quiet. [The host tests](tests/host/approval.rs) check
the rate limit and distinguish a denial from an unavailable approval system.

## Host-only authorization

For each row, configure `RuntimeAdapter.permissions` and attach the verified
manifest key and artifact hash before exposing the domain. The last column
names the additional work a shell must complete before the old path can go.
Every row also requires migrating supported callers and announcing a removal
release. No removal release has been set.

| Warning ID | Retained behavior | Source and warning site | Tests | Replacement and removal prerequisite |
| --- | --- | --- | --- | --- |
| `FW-COMMON-LEGACY-001` | Social reads and writes can use host-selected relays. | [Common](src/social/common/mod.rs) | [Common](tests/social_common.rs), [runtime](tests/social_runtime.rs) | Provide `CommonServiceOptions.plan_relays` and use the exact approved destinations. |
| `FW-COUNT-LEGACY-001` | A host counter can run without a scoped approval. | [Count](src/relay/count.rs) | [Count](tests/relay_count.rs) | Bind the counter to runtime approvals for the requested relay and filters. |
| `FW-DM-LEGACY-001` | A host DM adapter can manage its own destination policy. | [DM](src/social/dm/service.rs) | [DM service and runtime](tests/social_dm_service.rs) | Implement `DmAdapter::plan_relays` and bind each operation to that approved plan. |
| `FW-FS-LEGACY-001` | The filesystem backend controls path access on its own. | [Filesystem](src/files/fs.rs) | [Filesystem](tests/files_fs.rs), [permissions](tests/files_permissions.rs) | Use scoped path approvals and preserve the sandbox boundary in the backend. |
| `FW-LINK-LEGACY-001` | A host can open a link under its own policy. | [Links](src/social/link.rs) | [Links](tests/social_link.rs), [runtime](tests/social_runtime.rs) | Check the interface and exact target URL before forwarding it to the OS. |
| `FW-LISTS-LEGACY-001` | List mutation hooks choose the resource and destination. | [Lists](src/social/lists/mod.rs) | [Lists](tests/social_lists.rs), [runtime](tests/social_runtime.rs) | Supply `ListsServiceOptions.plan_mutation` and use its immutable list and relay plan. |
| `FW-NOTIFY-LEGACY-001` | The shell can present notifications or update badges without scoped approval. | [Notify](src/notify/mod.rs) | [Notify](tests/host/notify.rs) | Obtain approval for each channel and badge effect. Retire prompts and interactions with the endpoint. |
| `FW-OUTBOX-LEGACY-001` | The router can process unhinted requests under host policy. Standalone explicit destinations fail closed. | [Outbox](src/relay/outbox.rs) | [Outbox](tests/relay_outbox.rs), [policy](tests/relay_outbox_policy.rs) | Bind discovery, reads and publishes to an approved relay set that includes required destinations. |
| `FW-RESOURCE-LEGACY-001` | The resolver can enforce resource policy by itself. | [Resource authorization](src/files/resource_authorization.rs) | [Resources](tests/files_resource.rs), [permissions](tests/files_permissions.rs) | Approve the resource and check the actual network destination after DNS resolution on every hop. |
| `FW-UPLOAD-LEGACY-001` | The uploader can choose its own network target. | [Upload](src/files/upload.rs) | [Upload](tests/files_upload.rs), [permissions](tests/files_permissions.rs) | Implement `Uploader::plan_upload` and send only to approved rails. |

## NIP-96 payload encoding

`FW-UPLOAD-NIP96-HEX-001` preserves an explicit opt-in for servers that
expect the hex payload tag emitted by the web implementation. New integrations
should keep `Nip96PayloadEncoding::Base64`, the default. The
[HTTP uploader](src/files/http_uploader.rs) warns once per uploader on the
first NIP-96 operation using `Hex`. [The transport tests](tests/files_http.rs)
cover both encodings and warning frequency. Remove the opt-in after compatible
web releases and supported server configurations have migrated to Base64
and the removal release has been announced.

## Wire boundaries and aliases

The old web notification registry used `notify.create`, `notify.list` and
`notify.read`. These messages have no NAP-NOTIFY contract in draft #11 at
`67877ef`. The [host registry](src/notification.rs) implements their local
operations through Rust methods. Applets use `notify.send` and `notify.dismiss`.
[Negative wire tests](tests/host/notify.rs) check retired names, and
[composition tests](tests/host/notification.rs) exercise the replacement.
Rust has no legacy wire handler that could emit `FW-NOTIFICATION-LEGACY-001`.

[`HostCacheBridge`](src/cache.rs) re-exports `CacheServiceOptions`.
Both names refer to the same trait, so no runtime call can distinguish them.
[Cache tests](tests/host/cache.rs) exercise the shared backend. Both names
remain supported.

## Protocol decisions in the Rust port

The following cases have one accepted behavior. They need no compatibility
switch or legacy warning. The reference for the comparison is
[Kehto Web at cce65053](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d/packages/services).

| Contract | What a host migrating from Web should expect | Tests |
| --- | --- | --- |
| [NAP-KEYS #9](https://github.com/napplet/naps/pull/9) at `f3292a1` | A shortcut already assigned in another window stays with its first owner. The new action has no binding. | [Shortcuts](tests/host/keys.rs) |
| [NAP-CONFIG #14](https://github.com/napplet/naps/pull/14) at `bed9cb5` | An explicit value wins over the property's own default, which wins over an ancestor's default. An object default cannot supply a secret. A version change retires older settings dialogs in the same scope. | [Settings](tests/host/config.rs) |
| [NAP-MEDIA #10](https://github.com/napplet/naps/pull/10) at `7806f43` and [NAP-RESOURCE #80](https://github.com/napplet/naps/pull/80) at `ae5b9c6` | Shell playback turns a bare `blossomHash` into a BUD-10 URI with a generic `.bin` extension. The resolver classifies the bytes. A native host can schedule resource reads on its own executor without changing playback messages. | [Playback](tests/host/media_browser.rs), [workers](tests/host/media_workers.rs) |
| [NAP-DM #74](https://github.com/napplet/naps/pull/74) at `2c4e442` | Cordn needs a host-supplied authenticated codec or client. NDR rejects a send addressed to multiple recipients so the caller can choose another transport. | [Cordn](tests/social_dm_cordn.rs), [NDR](tests/social_dm_ndr.rs) |
