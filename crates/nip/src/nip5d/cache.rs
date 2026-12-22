use super::VerifiedArtifact;

/// Minimum host cache boundary used by the resolver. Implementations should
/// treat unavailable storage as a cache miss and handle write errors locally.
pub trait NappletArtifactCache {
    /// Recover untrusted bytes. The resolver always hashes them before use.
    fn read_blob(&mut self, sha256_hex: &str) -> Option<Vec<u8>>;
    /// Discard a failed cache entry.
    fn delete_blob(&mut self, sha256_hex: &str);
    /// Persist only a complete verified resolution.
    fn write_verified_resolution(&mut self, artifact: &VerifiedArtifact);
}
