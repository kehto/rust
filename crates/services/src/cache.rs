//! Local read-through storage used by relay services.

use kehto_runtime::{CacheAdapter, ServiceDescriptor, ServiceHandler};
use serde_json::{Value, json};

/// Host backend for signed Nostr events. Keep signing and network I/O in the relay.
pub trait CacheServiceOptions: Send {
    /// Return the matching stored events, combining filters with OR.
    fn query(&mut self, filters: &[Value]) -> Result<Vec<Value>, String>;

    /// Save a signed event. A write failure does not invalidate a relay publish.
    fn store(&mut self, event: &Value) -> Result<(), String>;

    /// Whether this backend currently accepts reads and writes.
    fn is_available(&self) -> bool;
}

/// Same backend contract under the name used alongside the other host bridges.
pub use CacheServiceOptions as HostCacheBridge;

// A host that already serves the runtime's fallback relay can pass the same
// backend type to either service factory. The runtime treats writes as best effort.
impl<T: CacheAdapter> CacheServiceOptions for T {
    fn query(&mut self, filters: &[Value]) -> Result<Vec<Value>, String> {
        CacheAdapter::query(self, filters)
    }

    fn store(&mut self, event: &Value) -> Result<(), String> {
        CacheAdapter::store(self, event);
        Ok(())
    }

    fn is_available(&self) -> bool {
        CacheAdapter::is_available(self)
    }
}

/// A one-shot local cache adapter. It has no `cache.*` wire API. Pass this to
/// [`kehto_runtime::RelayOptions::cache`] to share a service backend with the
/// runtime's fallback relay.
pub struct CacheService<T>(T);

impl<T: CacheServiceOptions> CacheAdapter for CacheService<T> {
    fn is_available(&self) -> bool {
        self.0.is_available()
    }

    fn query(&mut self, filters: &[Value]) -> Result<Vec<Value>, String> {
        self.0.query(filters)
    }

    fn store(&mut self, event: &Value) {
        let _ = self.0.store(event);
    }
}

/// Wrap a local cache for internal service composition.
///
/// Only pass messages that the relay service has admitted for local delivery.
/// A filter on an explicit relay belongs to the selected relay, so this cache
/// cannot claim scoped hits. Cache errors still produce end-of-stored-events.
///
/// ```
/// use kehto_services::{CacheServiceOptions, create_cache_service};
/// use kehto_runtime::ServiceHandler;
/// use serde_json::{Value, json};
///
/// struct Offline;
/// impl CacheServiceOptions for Offline {
///     fn query(&mut self, _: &[Value]) -> Result<Vec<Value>, String> { Ok(vec![]) }
///     fn store(&mut self, _: &Value) -> Result<(), String> { Ok(()) }
///     fn is_available(&self) -> bool { false }
/// }
/// let mut replies = Vec::new();
/// create_cache_service(Offline).handle_message("reader",
///     &json!({"type":"relay.subscribe", "subId":"s", "filters":[{}]}),
///     &mut |event| replies.push(event));
/// assert_eq!(replies, [json!({"type":"relay.eose", "subId":"s"})]);
/// ```
pub fn create_cache_service<T: CacheServiceOptions>(options: T) -> CacheService<T> {
    CacheService(options)
}

impl<T: CacheServiceOptions> ServiceHandler for CacheService<T> {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("cache", "1.0.0")
    }

    fn handle_message(&mut self, _: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        match message["type"].as_str() {
            Some("relay.subscribe") => {
                let Some(sub) = message["subId"].as_str() else {
                    return;
                };
                let filters = message["filters"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                if message.get("relay").is_none()
                    && self.0.is_available()
                    && let Ok(events) = self.0.query(filters)
                {
                    for event in events {
                        send(json!({"type":"relay.event", "subId":sub, "result":{"event":event}}));
                    }
                }
                send(json!({"type":"relay.eose", "subId":sub}));
            }
            Some("relay.publish") if message["event"].is_object() && self.0.is_available() => {
                let _ = self.0.store(&message["event"]);
            }
            _ => {}
        }
    }
}
