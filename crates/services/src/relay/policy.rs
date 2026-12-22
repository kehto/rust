use std::net::{Ipv4Addr, Ipv6Addr};
use url::{Host, Url};

/// Parse a WebSocket relay URL without accepting credentials or URL rewrites.
///
/// The caller still decides which destinations its network policy permits.
///
/// ```
/// use kehto_services::parse_relay_url;
/// assert!(parse_relay_url("wss://groups.example/room").is_some());
/// assert!(parse_relay_url("wss://user@relay.example").is_none());
/// ```
pub fn parse_relay_url(value: &str) -> Option<Url> {
    if value.bytes().any(|b| matches!(b, 0..=32 | b'\\' | b'#')) {
        return None;
    }
    let (_, rest) = value.split_once("://")?;
    let authority = rest.split(['/', '?']).next()?;
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let url = Url::parse(value).ok()?;
    matches!(url.scheme(), "ws" | "wss").then_some(url)
}

/// Return the relay origin used in scoped approvals, preserving non-default ports.
///
/// ```
/// use kehto_services::relay_origin;
/// assert_eq!(relay_origin("wss://EXAMPLE.org:443/notes").as_deref(), Some("wss://example.org"));
/// ```
pub fn relay_origin(value: &str) -> Option<String> {
    Some(parse_relay_url(value)?.origin().ascii_serialization())
}

/// Reject private literals and local names unless the host configured that exact URL.
///
/// DNS, redirects and the final address remain the transport's responsibility.
/// A private host in the fallback list does not authorize another path on that host.
///
/// ```
/// use kehto_services::default_relay_allowed;
/// let host = vec!["ws://127.0.0.1:8080/allowed".to_string()];
/// assert!(default_relay_allowed(&host[0], &host));
/// assert!(!default_relay_allowed("ws://127.0.0.1:8080/other", &host));
/// ```
pub fn default_relay_allowed(value: &str, configured_relays: &[String]) -> bool {
    let Some(url) = parse_relay_url(value) else {
        return false;
    };
    if configured_relays
        .iter()
        .any(|s| parse_relay_url(s).as_ref() == Some(&url))
    {
        return true;
    }
    url.host().is_some_and(|host| match host {
        Host::Ipv4(address) => public_ipv4(address),
        Host::Ipv6(address) => public_ipv6(address),
        Host::Domain(host) => {
            let name = host.trim_end_matches('.');
            name.contains('.')
                && !matches!(
                    name.rsplit('.').next(),
                    Some("localhost" | "local" | "internal")
                )
        }
    })
}

fn public_ipv4(address: Ipv4Addr) -> bool {
    !matches!(
        address.octets(),
        [0 | 10 | 127 | 224..=255, ..]
            | [100, 64..=127, ..]
            | [169, 254, ..]
            | [172, 16..=31, ..]
            | [192, 168, ..]
            | [198, 18..=19, ..]
    )
}

fn public_ipv6(address: Ipv6Addr) -> bool {
    !matches!(address.segments()[0], 0 | 0xfc00..=0xfdff | 0xfe80..=0xffff)
}
