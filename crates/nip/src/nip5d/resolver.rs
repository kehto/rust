use super::decoding::{Decoder, PublicationText, TextDecode};
use super::legacy::{index_path, warn_legacy_manifest};
use super::manifest::parse_with_text;
use super::{
    ManifestFormat, NappletArtifactCache, NappletManifest, NappletResolutionError as Error,
    NappletResolutionErrorCode as Code, ResolutionResult,
};
use crate::{NostrEvent, compute_aggregate_hash, verify_blob_hash, verify_manifest_signature};
use indexmap::IndexMap;
use std::{fmt, sync::Arc};

/// The shell's evidence that both a NIP-01 event and its complete artifact
/// passed verification. No public constructor or deserializer bypasses these
/// checks. Clones share immutable bytes.
///
/// ```compile_fail
/// let untrusted = "{}";
/// let artifact: kehto_nip::VerifiedArtifact = serde_json::from_str(untrusted).unwrap();
/// ```
#[derive(Clone)]
pub struct VerifiedArtifact(Arc<Resolution>);

/// The successful result of [`resolve_napplet`].
pub type ResolvedNapplet = VerifiedArtifact;

struct Resolution {
    event: NostrEvent,
    manifest: NappletManifest,
    files: IndexMap<String, Vec<u8>>,
    index: String,
    html: String,
}

impl fmt::Debug for VerifiedArtifact {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VerifiedArtifact")
            .field("id", &self.event().id)
            .field("artifact_hash", &self.artifact_hash())
            .finish_non_exhaustive()
    }
}

impl VerifiedArtifact {
    /// Original signed event, including all of its tags.
    pub fn event(&self) -> &NostrEvent {
        &self.0.event
    }

    /// Verified declarations. A declaration never grants an operation.
    pub fn manifest(&self) -> &NappletManifest {
        &self.0.manifest
    }

    /// Named identifier from the signed manifest, empty for root and snapshot.
    pub fn d_tag(&self) -> &str {
        &self.manifest().d_tag
    }

    /// SHA-256 of the current artifact, or the verified legacy aggregate.
    pub fn artifact_hash(&self) -> &str {
        &self.manifest().artifact_hash
    }

    /// Web compatibility alias. Use [`Self::artifact_hash`] for both
    /// single artifacts and verified multi-file aggregates.
    #[deprecated(note = "KEHTO_COMPAT_AGGREGATE_HASH: use artifact_hash()")]
    pub fn aggregate_hash(&self) -> &str {
        static WARNING: std::sync::Once = std::sync::Once::new();
        WARNING.call_once(|| {
            eprintln!("[KEHTO_COMPAT_AGGREGATE_HASH] Use artifact_hash() for single artifacts and legacy aggregates. This warning appears once per process.");
        });
        self.artifact_hash()
    }

    /// Publisher from the verified signature.
    pub fn pubkey(&self) -> &str {
        &self.event().pubkey
    }

    /// Opaque catalog identity for NAP-INTENT.
    pub fn catalog_id(&self) -> &str {
        &self.manifest().catalog_id
    }

    /// Exact entry bytes, before the host adds CSP or a bootstrap.
    pub fn bytes(&self) -> &[u8] {
        &self.0.files[&self.0.index]
    }

    /// Entry document as UTF-8, excluding a leading BOM like TextDecoder.
    pub fn index_html(&self) -> &str {
        &self.0.html
    }

    /// All verified files in declaration order. The keys retain their signed spellings.
    pub fn files(&self) -> &IndexMap<String, Vec<u8>> {
        &self.0.files
    }
}

/// Try each server in order until the returned bytes match `sha256_hex`.
/// The fetcher chooses allowed destinations, redirect policy, timeouts and
/// response size limits. Never assume that a manifest's server hint is trusted.
pub fn fetch_blob<E>(
    servers: &[String],
    sha256_hex: &str,
    mut fetch_bytes: impl FnMut(&str) -> Result<Vec<u8>, E>,
) -> ResolutionResult<Vec<u8>> {
    try_servers(servers, sha256_hex, &mut |url| fetch_bytes(url).ok())
}

fn try_servers(
    servers: &[String],
    sha256_hex: &str,
    fetch_bytes: &mut dyn FnMut(&str) -> Option<Vec<u8>>,
) -> ResolutionResult<Vec<u8>> {
    let mut mismatched = Vec::new();
    for server in servers {
        let base = server.strip_suffix('/').unwrap_or(server);
        if let Some(bytes) = fetch_bytes(&format!("{base}/{sha256_hex}")) {
            if verify_blob_hash(&bytes, sha256_hex) {
                return Ok(bytes);
            }
            mismatched.push(base);
        }
    }
    Err(no_matching_server(sha256_hex, &mismatched))
}

/// Async version of [`fetch_blob`]. Requests run in server order on the
/// caller's executor. Cancellation follows the host transport's drop behavior.
pub async fn fetch_blob_async<E>(
    servers: &[String],
    sha256_hex: &str,
    mut fetch_bytes: impl AsyncFnMut(&str) -> Result<Vec<u8>, E>,
) -> ResolutionResult<Vec<u8>> {
    let mut mismatched = Vec::new();
    for server in servers {
        let base = server.strip_suffix('/').unwrap_or(server);
        if let Ok(bytes) = fetch_bytes(&format!("{base}/{sha256_hex}")).await {
            if verify_blob_hash(&bytes, sha256_hex) {
                return Ok(bytes);
            }
            mismatched.push(base);
        }
    }
    Err(no_matching_server(sha256_hex, &mismatched))
}

fn no_matching_server(sha256_hex: &str, mismatched: &[&str]) -> Error {
    let mut message = format!("no server served blob {sha256_hex}");
    if !mismatched.is_empty() {
        message.push_str(&format!(
            "; {} returned bytes that do not match sha256 {sha256_hex}",
            mismatched.join(", ")
        ));
    }
    Error::new(Code::BlobUnavailable, message)
}

/// Resolution inputs. The host resolves the event from a relay and controls
/// all network access. No cache is required.
pub struct ResolveNappletOptions<'a, F> {
    /// Candidate signed event.
    pub event: &'a NostrEvent,
    /// Callback receiving the hash and untrusted Blossom server hints.
    pub fetch_blob: F,
    /// Optional UTF-8 decoder for the signed entry bytes. See [`Self::with_text_decode`].
    pub text_decode: Option<TextDecode<'a>>,
    /// Optional cache. Every successful read still undergoes digest verification.
    pub cache: Option<&'a mut dyn NappletArtifactCache>,
}

impl<'a, F> ResolveNappletOptions<'a, F> {
    /// Start a network-only resolution with a host-supplied fetcher.
    pub fn new(event: &'a NostrEvent, fetch_blob: F) -> Self
    where
        F: FnMut(&str, &[String]) -> ResolutionResult<Vec<u8>>,
    {
        Self {
            event,
            fetch_blob,
            text_decode: None,
            cache: None,
        }
    }

    /// Build options for [`resolve_napplet_async`] with an async network callback.
    pub fn new_async(event: &'a NostrEvent, fetch_blob: F) -> Self
    where
        F: AsyncFnMut(&str, &[String]) -> ResolutionResult<Vec<u8>>,
    {
        Self {
            event,
            fetch_blob,
            text_decode: None,
            cache: None,
        }
    }

    /// Supply the host's UTF-8 decoder. It runs once on the verified entry
    /// after every file passes its hash check, including on a warm cache.
    /// Decoders may omit a leading byte order mark. Other changes to the
    /// text fail resolution, because the shell can execute [`VerifiedArtifact::index_html`].
    ///
    /// ```
    /// use kehto_nip::{NostrEvent, ResolveNappletOptions, resolve_napplet};
    /// # fn example(event:&NostrEvent, bytes:&[u8]) -> kehto_nip::ResolutionResult<()> {
    /// let options = ResolveNappletOptions::new(event, |_, _| Ok(bytes.to_vec()))
    ///     .with_text_decode(|verified| Ok(String::from_utf8_lossy(verified).into_owned()));
    /// let artifact = resolve_napplet(options)?;
    /// assert_eq!(artifact.bytes(), bytes);
    /// # Ok(()) }
    /// ```
    pub fn with_text_decode(
        mut self,
        decode: impl FnOnce(&[u8]) -> ResolutionResult<String> + Send + 'a,
    ) -> Self {
        self.text_decode = Some(Box::new(decode));
        self
    }

    /// Reuse a host cache for verified bytes.
    pub fn with_cache(mut self, cache: &'a mut dyn NappletArtifactCache) -> Self {
        self.cache = Some(cache);
        self
    }
}

fn authenticate(event: &NostrEvent, text: PublicationText) -> ResolutionResult<NappletManifest> {
    if !verify_manifest_signature(event) {
        return Err(Error::new(
            Code::InvalidSignature,
            "manifest signature is invalid",
        ));
    }
    let manifest = parse_with_text(event, text)?;
    if manifest.format == ManifestFormat::Legacy
        && compute_aggregate_hash(&manifest.paths) != manifest.artifact_hash
    {
        return Err(Error::new(
            Code::AggregateMismatch,
            "recomputed aggregate differs from manifest",
        ));
    }
    Ok(manifest)
}

fn check_blob(bytes: &[u8], hash: &str, path: &str) -> ResolutionResult<()> {
    if verify_blob_hash(bytes, hash) {
        Ok(())
    } else {
        Err(Error::new(
            Code::BlobHashMismatch,
            format!("blob for {path} does not match hash {hash}"),
        ))
    }
}

fn cached_blob(cache: &mut Option<&mut dyn NappletArtifactCache>, hash: &str) -> Option<Vec<u8>> {
    let cache = cache.as_deref_mut()?;
    let bytes = cache.read_blob(hash)?;
    if verify_blob_hash(&bytes, hash) {
        return Some(bytes);
    }
    cache.delete_blob(hash);
    None
}

fn finish(
    event: &NostrEvent,
    manifest: NappletManifest,
    files: IndexMap<String, Vec<u8>>,
    decoder: Decoder<'_>,
    cache: Option<&mut dyn NappletArtifactCache>,
) -> ResolutionResult<VerifiedArtifact> {
    let (path, bytes) = files
        .iter()
        .find(|(path, _)| index_path(path))
        .ok_or_else(|| Error::new(Code::MissingIndex, "manifest has no /index.html entry"))?;
    let index = path.clone();
    let html = decoder.decode(bytes)?;
    let result = VerifiedArtifact(Arc::new(Resolution {
        event: event.clone(),
        manifest,
        files,
        index,
        html,
    }));
    if let Some(cache) = cache {
        cache.write_verified_resolution(&result);
    }
    if result.manifest().format == ManifestFormat::Legacy {
        warn_legacy_manifest();
    }
    Ok(result)
}

/// Verify a current, single-artifact manifest against bytes already supplied by
/// the host. A gateway cannot override any signed field. For a legacy aggregate
/// use [`resolve_napplet`] so that every file is fetched and checked.
pub fn verify_artifact(event: &NostrEvent, bytes: &[u8]) -> ResolutionResult<VerifiedArtifact> {
    let manifest = authenticate(event, PublicationText::Strict)?;
    if manifest.format != ManifestFormat::Current {
        return Err(Error::invalid("legacy aggregates require resolve_napplet"));
    }
    check_blob(bytes, &manifest.artifact_hash, "/index.html")?;
    let files = IndexMap::from([("/index.html".into(), bytes.to_vec())]);
    finish(event, manifest, files, Decoder::default(), None)
}

/// Resolve a signed artifact or legacy aggregate. Verification precedes
/// transport access and cache hits are rehashed. Only a fully verified
/// resolution is written back. An error must stop playback.
///
/// ```
/// use kehto_nip::{NostrEvent, ResolveNappletOptions, fetch_blob, resolve_napplet};
/// # fn example(event: &NostrEvent, fetch: fn(&str) -> Result<Vec<u8>, ()>) -> kehto_nip::ResolutionResult<()> {
/// let options = ResolveNappletOptions::new(event, |hash, servers| {
///     fetch_blob(servers, hash, fetch)
/// });
/// let artifact = resolve_napplet(options)?;
/// assert_eq!(artifact.event().id, event.id);
/// # Ok(()) }
/// ```
pub fn resolve_napplet<F>(
    options: ResolveNappletOptions<'_, F>,
) -> ResolutionResult<ResolvedNapplet>
where
    F: FnMut(&str, &[String]) -> ResolutionResult<Vec<u8>>,
{
    resolve_napplet_with_text(options, PublicationText::Strict)
}

/// Like [`resolve_napplet`], with an explicit text policy. Choose
/// [`PublicationText::Web`] for Web description, lineage and entry checks.
/// A custom [`ResolveNappletOptions::with_text_decode`] callback
/// requires [`PublicationText::Strict`].
pub fn resolve_napplet_with_text<F>(
    options: ResolveNappletOptions<'_, F>,
    policy: PublicationText,
) -> ResolutionResult<ResolvedNapplet>
where
    F: FnMut(&str, &[String]) -> ResolutionResult<Vec<u8>>,
{
    let ResolveNappletOptions {
        event,
        mut fetch_blob,
        text_decode,
        cache,
    } = options;
    let decoder = Decoder {
        policy,
        custom: text_decode,
    };
    resolve(event, &mut fetch_blob, decoder, cache)
}

type Fetcher<'a> = dyn FnMut(&str, &[String]) -> ResolutionResult<Vec<u8>> + 'a;

fn resolve(
    event: &NostrEvent,
    fetch_blob: &mut Fetcher<'_>,
    decoder: Decoder<'_>,
    mut cache: Option<&mut dyn NappletArtifactCache>,
) -> ResolutionResult<ResolvedNapplet> {
    let manifest = authenticate(event, decoder.policy)?;
    let mut files = IndexMap::new();
    for entry in &manifest.paths {
        let bytes = match cached_blob(&mut cache, &entry.sha256) {
            Some(bytes) => bytes,
            None => {
                let bytes = fetch_blob(&entry.sha256, &manifest.servers)?;
                check_blob(&bytes, &entry.sha256, &entry.path)?;
                bytes
            }
        };
        files.insert(entry.path.clone(), bytes);
    }
    finish(event, manifest, files, decoder, cache)
}

/// Resolve a signed artifact with an asynchronous host fetcher. Just like
/// [`resolve_napplet`], this verifies the signature before asking for bytes
/// and checks every digest before publishing the result to the cache.
/// Cache operations remain synchronous and should be short.
///
/// ```
/// use kehto_nip::{NostrEvent, ResolveNappletOptions, fetch_blob_async, resolve_napplet_async};
/// # async fn example(event: &NostrEvent) -> kehto_nip::ResolutionResult<()> {
/// # async fn download(url: &str) -> Result<Vec<u8>, ()> { Err(()) }
/// let options = ResolveNappletOptions::new_async(event, async |hash, servers| {
///     fetch_blob_async(servers, hash, download).await
/// });
/// let artifact = resolve_napplet_async(options).await?;
/// assert_eq!(artifact.event().id, event.id);
/// # Ok(()) }
/// ```
pub async fn resolve_napplet_async<F>(
    options: ResolveNappletOptions<'_, F>,
) -> ResolutionResult<ResolvedNapplet>
where
    F: AsyncFnMut(&str, &[String]) -> ResolutionResult<Vec<u8>>,
{
    resolve_napplet_async_with_text(options, PublicationText::Strict).await
}

/// Asynchronous [`resolve_napplet_with_text`]. Entry decoding follows
/// verification of the entire artifact, including cache hits.
pub async fn resolve_napplet_async_with_text<F>(
    options: ResolveNappletOptions<'_, F>,
    policy: PublicationText,
) -> ResolutionResult<ResolvedNapplet>
where
    F: AsyncFnMut(&str, &[String]) -> ResolutionResult<Vec<u8>>,
{
    let ResolveNappletOptions {
        event,
        mut fetch_blob,
        text_decode,
        mut cache,
    } = options;
    let decoder = Decoder {
        policy,
        custom: text_decode,
    };
    let manifest = authenticate(event, policy)?;
    let mut files = IndexMap::new();
    for entry in &manifest.paths {
        let bytes = match cached_blob(&mut cache, &entry.sha256) {
            Some(bytes) => bytes,
            None => {
                let bytes = fetch_blob(&entry.sha256, &manifest.servers).await?;
                check_blob(&bytes, &entry.sha256, &entry.path)?;
                bytes
            }
        };
        files.insert(entry.path.clone(), bytes);
    }
    finish(event, manifest, files, decoder, cache)
}
