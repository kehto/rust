# Protocol revisions

The port compares against [kehto/web at cce65053](https://github.com/kehto/web/tree/cce65053597a0145130761c2a3689e3a4649d55d).
Use these revisions when reproducing a wire difference. A later proposal can change the expected result.

- [NIP-5D, draft 2303](https://github.com/dskvr/nips/blob/c56ab13d448b9995db58885813e9901569a96218/5D.md) defines the signed artifact, parent policy and private channel.
- [NIP-5A, draft 2287](https://github.com/hzrd149/nips/blob/79e6c6c145eb666566160e966e159c902ea1bba1/5A.md) defines the aggregate used when reading older publications.
- [The web projection](https://github.com/napplet/naps/blob/005a70fd3e3f80f8221219c298c3a74170735b82/projections/web.md) maps a granted domain to a property on `window.napplet`.

FLOW also requires [Web payloads and single-recipient transfers](https://github.com/napplet/naps/blob/e52e4538d4b4f20ab644c51eadb8063fc2ff4adb/projections/web.md) from [draft 166](https://github.com/napplet/naps/pull/166).

## Domain contracts

Each revision links to the contract text. A bundled binding still needs a host grant and a working handler.
The registry also includes domains used for mock and conformance work. Their presence here grants no applet access.

| Domain | Source | Revision | Web prelude |
| --- | --- | --- | --- |
| `ble` | [PR 62](https://github.com/napplet/naps/pull/62) | [b46b86913](https://github.com/napplet/naps/blob/b46b86913c23cd509d2ace14f1de55b0c451e0f9/naps/NAP-BLE.md) | Available to grant |
| `blossom` | [PR 71](https://github.com/napplet/naps/pull/71) | [5e74daa48](https://github.com/napplet/naps/blob/5e74daa4808290a3efb8de117502d52ba2e0d2a5/naps/NAP-BLOSSOM.md) | No bundled binding |
| `capture` | [PR 94](https://github.com/napplet/naps/pull/94) | [438b37612](https://github.com/napplet/naps/blob/438b37612cd3c54763d791ef85164059a689723e/naps/NAP-CAPTURE.md) | No bundled binding |
| `catalog` | [PR 95](https://github.com/napplet/naps/pull/95) | [1020ae538](https://github.com/napplet/naps/blob/1020ae53884a177b7ffc58a679126bc8800d0c6d/naps/NAP-CATALOG.md) | No bundled binding |
| `common` | [PR 67](https://github.com/napplet/naps/pull/67) | [8cd0eae85](https://github.com/napplet/naps/blob/8cd0eae8550575771bb616a384e2dfbcade31673/naps/NAP-COMMON.md) | Available to grant |
| `config` | [PR 14](https://github.com/napplet/naps/pull/14) | [bed9cb5b1](https://github.com/napplet/naps/blob/bed9cb5b1e7c9b5babee8870aa18b12949af1d62/naps/NAP-CONFIG.md) | Available to grant |
| `count` | [PR 69](https://github.com/napplet/naps/pull/69) | [9353a0c6c](https://github.com/napplet/naps/blob/9353a0c6c02c595f7e65ebd6df3802a7a45fc6bf/naps/NAP-COUNT.md) | Available to grant |
| `cvm` | [PR 31](https://github.com/napplet/naps/pull/31) | [28cf1bdb5](https://github.com/napplet/naps/blob/28cf1bdb5c6412bfbfcecb79a5a5121e18376f2f/naps/NAP-CVM.md) | Available to grant |
| `display` | [PR 97](https://github.com/napplet/naps/pull/97) | [2c2e1b5ca](https://github.com/napplet/naps/blob/2c2e1b5ca3849dbab8c3a721704e30646a641079/naps/NAP-DISPLAY.md) | No bundled binding |
| `dm` | [PR 74](https://github.com/napplet/naps/pull/74) | [2c4e4423f](https://github.com/napplet/naps/blob/2c4e4423f40e72675822225acacea2ee5889ade2/naps/NAP-DM.md) | Available to grant |
| `email` | [PR 139](https://github.com/napplet/naps/pull/139) | [a63c592c7](https://github.com/napplet/naps/blob/a63c592c78eb74ce59a6c7d315603c748cc1c61a/naps/NAP-EMAIL.md) | No bundled binding |
| `flow` | [PR 170](https://github.com/napplet/naps/pull/170) | [6a8139cd7](https://github.com/napplet/naps/blob/6a8139cd79629c8c0c44ac62d8e10f3d4ffd9de8/naps/NAP-FLOW.md) | Available to grant |
| `fs` | [PR 88](https://github.com/napplet/naps/pull/88) | [bd1b9e912](https://github.com/napplet/naps/blob/bd1b9e912f05203bf38f7a1b04f920744fe6d625/naps/NAP-FS.md) | Available to grant |
| `gamepad` | [PR 130](https://github.com/napplet/naps/pull/130) | [0b28f77e3](https://github.com/napplet/naps/blob/0b28f77e3dfa0f07dd7c0f9d61a7090ee99f3a5e/naps/NAP-GAMEPAD.md) | Available to grant |
| `git` | [PR 137](https://github.com/napplet/naps/pull/137) | [a73bf8de1](https://github.com/napplet/naps/blob/a73bf8de19db9061a9f40503c3c12c8ff4c261a1/naps/NAP-GIT.md) | No bundled binding |
| `hashtree` | [PR 73](https://github.com/napplet/naps/pull/73) | [67997706a](https://github.com/napplet/naps/blob/67997706ac6208761dfd1b1d02fe8f13713d7f32/naps/NAP-HASHTREE.md) | No bundled binding |
| `identity` | master | [005a70fd3](https://github.com/napplet/naps/blob/005a70fd3e3f80f8221219c298c3a74170735b82/naps/NAP-IDENTITY.md) | Available to grant |
| `inc` | master | [005a70fd3](https://github.com/napplet/naps/blob/005a70fd3e3f80f8221219c298c3a74170735b82/naps/NAP-INC.md) | Available to grant |
| `intent` | master | [005a70fd3](https://github.com/napplet/naps/blob/005a70fd3e3f80f8221219c298c3a74170735b82/naps/NAP-INTENT.md) | Available to grant |
| `keys` | [PR 9](https://github.com/napplet/naps/pull/9) | [f3292a154](https://github.com/napplet/naps/blob/f3292a15479a5a99520e89176abba51d6d9a9cef/naps/NAP-KEYS.md) | Available to grant |
| `link` | [PR 53](https://github.com/napplet/naps/pull/53) | [100e5c939](https://github.com/napplet/naps/blob/100e5c939ae6b1ea82cc58587c6da45a1cf8a760/naps/NAP-LINK.md) | Available to grant |
| `lists` | [PR 68](https://github.com/napplet/naps/pull/68) | [7cf00cdb7](https://github.com/napplet/naps/blob/7cf00cdb7bca6bb59dc5ef082e9fe8ac9278fa46/naps/NAP-LISTS.md) | Available to grant |
| `location` | [PR 125](https://github.com/napplet/naps/pull/125) | [24d2039cf](https://github.com/napplet/naps/blob/24d2039cf2d1609e588a17e63a1f8829759504cc/naps/NAP-LOCATION.md) | No bundled binding |
| `media` | [PR 10](https://github.com/napplet/naps/pull/10) | [7806f4385](https://github.com/napplet/naps/blob/7806f438530251fce5129f8e6239d6b642278759/naps/NAP-MEDIA.md) | Available to grant |
| `motion` | [PR 124](https://github.com/napplet/naps/pull/124) | [3069a9452](https://github.com/napplet/naps/blob/3069a945271f6ff20ff9aadb2ec00ee5b62fe683/naps/NAP-MOTION.md) | No bundled binding |
| `navigation` | [PR 126](https://github.com/napplet/naps/pull/126) | [9a4b179ea](https://github.com/napplet/naps/blob/9a4b179ea5fe76e90ae986b2fbf77a3f8b84672d/naps/NAP-NAVIGATION.md) | No bundled binding |
| `neighbor` | [PR 146](https://github.com/napplet/naps/pull/146) | [e17ceb62a](https://github.com/napplet/naps/blob/e17ceb62a74f6bbbc29b80cce014ddaee9fb9b6b/naps/NAP-NEIGHBOR.md) | No bundled binding |
| `notify` | [PR 11](https://github.com/napplet/naps/pull/11) | [67877ef6c](https://github.com/napplet/naps/blob/67877ef6c31ec8acee3125c1d8b4c781010e37dc/naps/NAP-NOTIFY.md) | Available to grant |
| `nzb` | [PR 136](https://github.com/napplet/naps/pull/136) | [3a426fe43](https://github.com/napplet/naps/blob/3a426fe433d4caad8a7a0a86cd848793b0700365/naps/NAP-NZB.md) | No bundled binding |
| `outbox` | [PR 32](https://github.com/napplet/naps/pull/32) | [8865f73d5](https://github.com/napplet/naps/blob/8865f73d52a4864afee145f28d26520476273927/naps/NAP-OUTBOX.md) | Available to grant |
| `pow` | [PR 39](https://github.com/napplet/naps/pull/39) | [d85b4252f](https://github.com/napplet/naps/blob/d85b4252f26fccd6c61bba18429ca9a6c0559210/naps/NAP-POW.md) | No bundled binding |
| `relay` | [PR 2](https://github.com/napplet/naps/pull/2) | [9f30b3505](https://github.com/napplet/naps/blob/9f30b3505335a52c574ff570576687d6467021ff/naps/NAP-RELAY.md) | Available to grant |
| `resource` | [PR 80](https://github.com/napplet/naps/pull/80) | [ae5b9c64a](https://github.com/napplet/naps/blob/ae5b9c64ab8a4d8909f288829a01e99d6bd713bc/naps/NAP-RESOURCE.md) | Available to grant |
| `serial` | [PR 61](https://github.com/napplet/naps/pull/61) | [0c6e88ab8](https://github.com/napplet/naps/blob/0c6e88ab8003f5bf88c8ddee5b5e3cd382ab7e1c/naps/NAP-SERIAL.md) | Available to grant |
| `shell` | master | [005a70fd3](https://github.com/napplet/naps/blob/005a70fd3e3f80f8221219c298c3a74170735b82/naps/NAP-SHELL.md) | Available to grant |
| `soulseek` | [PR 135](https://github.com/napplet/naps/pull/135) | [892ed8d49](https://github.com/napplet/naps/blob/892ed8d4909c28ab5c1a469ef8984721b75d6c8f/naps/NAP-SOULSEEK.md) | No bundled binding |
| `storage` | [PR 3](https://github.com/napplet/naps/pull/3) | [4f4cf0ca7](https://github.com/napplet/naps/blob/4f4cf0ca7ecbd24c284a5d63bcd85e3de6af37ca/naps/NAP-STORAGE.md) | Available to grant |
| `system` | [PR 64](https://github.com/napplet/naps/pull/64) | [43a112db9](https://github.com/napplet/naps/blob/43a112db9d1c22aaa644939a673d126d31fca8a6/naps/NAP-SYSTEM.md) | No bundled binding |
| `theme` | master | [005a70fd3](https://github.com/napplet/naps/blob/005a70fd3e3f80f8221219c298c3a74170735b82/naps/NAP-THEME.md) | Available to grant |
| `torrent` | [PR 72](https://github.com/napplet/naps/pull/72) | [bc99787e3](https://github.com/napplet/naps/blob/bc99787e3cf049229da5e6bde55362a040724096/naps/NAP-TORRENT.md) | No bundled binding |
| `upload` | [PR 33](https://github.com/napplet/naps/pull/33) | [f5cc981e5](https://github.com/napplet/naps/blob/f5cc981e527e2cc1572793a7a6e5082e5271ac49/naps/NAP-UPLOAD.md) | Available to grant |
| `value` | [PR 30](https://github.com/napplet/naps/pull/30) | [e468764d9](https://github.com/napplet/naps/blob/e468764d9f8a4f40107244cebed921bbebc0a0bf/naps/NAP-VALUE.md) | No bundled binding |
| `webmcp` | [PR 150](https://github.com/napplet/naps/pull/150) | [93cab21be](https://github.com/napplet/naps/blob/93cab21beea9892d493bc4ce51e14cece86e79dd/naps/NAP-WEBMCP.md) | No bundled binding |
| `webrtc` | [PR 59](https://github.com/napplet/naps/pull/59) | [fb4dd6f0e](https://github.com/napplet/naps/blob/fb4dd6f0e6294e1837733d2af61931e3e114bd97/naps/NAP-WEBRTC.md) | Available to grant |
| `worker` | [PR 107](https://github.com/napplet/naps/pull/107) | [597ce9932](https://github.com/napplet/naps/blob/597ce9932f3627d216ff43d1dfc716e1164094c5/naps/NAP-WORKER.md) | No bundled binding |

## Updating a revision

Run `node scripts/protocols.mjs --live` to compare each pinned head with GitHub.
Review the affected message directions, errors, lifecycle and grant checks before updating `protocols.lock.json`.
Regenerate this page with `node scripts/protocols.mjs --write`, then replay the [web comparisons](../parity.md).
