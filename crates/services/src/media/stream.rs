use crate::{
    AuthorizeNetwork, ResourceErrorCode, ResourceServiceError, ResourceStream,
    ResourceStreamResolver,
};
use kehto_runtime::ApprovalSignal;
use std::io::{Cursor, Read};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use url::{Host, Url};

/// A host transport for continuous, policy-checked audio. Keep networking out
/// of the applet. DNS lookup and connection are separate so approval can
/// address the exact, pinned destination.
pub trait MediaStreamFetcher: Send + Sync {
    /// Resolve the host to the addresses the transport would connect to.
    fn resolve(&self, url: &Url) -> Result<Vec<IpAddr>, ResourceServiceError>;

    /// Issue an HTTPS GET to one of the approved addresses. Verify the TLS
    /// hostname, reject redirects and non-success responses, and omit ambient
    /// credentials and referrers. Respect cancellation and a host read timeout.
    fn get(
        &self,
        url: &Url,
        addresses: &[IpAddr],
        signal: &ApprovalSignal,
    ) -> Result<Box<dyn Read + Send>, ResourceServiceError>;
}

fn blocked() -> ResourceServiceError {
    ResourceServiceError::new(
        ResourceErrorCode::BlockedByPolicy,
        "live media requires a public HTTPS URL without credentials",
    )
}

fn public_v4(address: Ipv4Addr) -> bool {
    let [first, second, ..] = address.octets();
    !(address.is_private()
        || address.is_loopback()
        || address.is_link_local()
        || first == 0
        || first >= 224
        || (first == 100 && (64..128).contains(&second))
        || (first == 198 && matches!(second, 18 | 19)))
}

fn public_url(raw: &str) -> Result<Url, ResourceServiceError> {
    let url = Url::parse(raw).ok().ok_or_else(blocked)?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return Err(blocked());
    }
    match url.host() {
        Some(Host::Domain(domain)) => {
            let hostname = domain.trim_end_matches('.');
            if !hostname.contains('.')
                || [".local", ".localhost", ".internal"]
                    .iter()
                    .any(|suffix| hostname.ends_with(suffix))
            {
                return Err(blocked());
            }
        }
        Some(Host::Ipv4(address)) if public_v4(address) => {}
        _ => return Err(blocked()),
    }
    Ok(url)
}

fn audio_mime(bytes: [u8; 4]) -> Result<&'static str, ResourceServiceError> {
    if &bytes[..3] == b"ID3" {
        return Ok("audio/mpeg");
    }
    if bytes[0] == 0xff && bytes[1] & 0xe0 == 0xe0 && bytes[1] & 0x18 != 0x08 {
        if bytes[1] & 0x06 != 0 && bytes[2] & 0xf0 != 0xf0 && bytes[2] & 0x0c != 0x0c {
            return Ok("audio/mpeg");
        }
        if bytes[1] & 0xf6 == 0xf0 {
            return Ok("audio/aac");
        }
    }
    Err(ResourceServiceError::new(
        ResourceErrorCode::DecodeFailed,
        "unsupported live audio bytes",
    ))
}

/// Build a NAP-RESOURCE stream callback for MP3 and AAC. The resolver reads
/// exactly four bytes for classification and replays them to the player. A
/// chunked response can begin playback without buffering the whole source.
pub fn create_browser_media_stream_fetch(
    fetcher: impl MediaStreamFetcher + 'static,
) -> Arc<ResourceStreamResolver> {
    Arc::new(move |raw, init| {
        let url = public_url(raw)?;
        let addresses = fetcher.resolve(&url)?;
        if addresses
            .iter()
            .any(|ip| matches!(ip.to_canonical(),IpAddr::V4(v4) if !public_v4(v4)))
        {
            return Err(blocked());
        }
        init.authorize_network(url.as_str(), &addresses)?;
        let mut reader = fetcher.get(&url, &addresses, init.signal())?;
        let mut prefix = [0; 4];
        reader.read_exact(&mut prefix).map_err(|_| {
            ResourceServiceError::new(ResourceErrorCode::DecodeFailed, "empty live audio")
        })?;
        let mime = audio_mime(prefix)?;
        Ok(ResourceStream::new(
            mime,
            Cursor::new(prefix).chain(reader),
            init.signal().clone(),
        ))
    })
}
