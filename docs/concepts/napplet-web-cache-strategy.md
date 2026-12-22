# Artifact cache strategy

Separate content reuse from publication freshness. A digest identifies immutable bytes. A named coordinate can point to a newer signed event while an older window still runs.

| Record | Purpose | On a hit |
| --- | --- | --- |
| Blob by SHA-256 | Reuse the same bytes across publications | Rehash it against the current signed event |
| Coordinate and observed time | Decide when to look for an update | Check the selected event and refresh policy |
| Active aggregate | Protect a running build during ordinary eviction | Release the pin when its last view closes |
| Applet storage | Save the user's data for a verified publication and build | Use a separate NAP-STORAGE backend |

## Freshness and capacity

The built-in cache defaults to 15 minutes of foreground freshness and one hour in the background. The coordinate timestamps can inform refresh. They never authorize execution. A pinned snapshot still needs the exact requested event.

With a storage estimate, the cache uses soft and hard limits derived from 10% and 20% of quota and capped by the configured ceilings. Active pins can survive normal eviction. The hard limit can evict even a pinned blob. Without an estimate, use the configured unknown-size budget or require an estimate and let the cache decline to open.

## Failure behavior

Keep one writer per cache namespace. Treat a backend read failure as a miss. If the digest is wrong, drop that entry and fetch a new candidate. Cache only a complete verified resolution. A failed write can cost a future download without changing the integrity of the current result.

Store the cache outside the applet's origin. Use separate namespaces for profiles. The browser's opaque sandbox cannot manage host storage. A Rust host can choose process memory, a local store or a bridge to its own persistent cache.

Follow [the implementation guide](../how-tos/implement-napplet-artifact-cache.md) for a memory-backed example and [the resource policy](../policies/SHELL-RESOURCE-POLICY.md) for media obtained after launch.
