//! Reproducible identifiers for simulations. No output is a valid signature.

/// State of the Mulberry32 generator used by the web fixtures.
#[derive(Clone, Debug)]
pub struct SeededRng(u32);

/// Start an independent generator at the same seed as a web mock.
///
/// ```
/// use kehto_mocks::create_seeded_rng;
/// assert_eq!(create_seeded_rng(7).int(37), 0);
/// ```
pub fn create_seeded_rng(seed: u32) -> SeededRng {
    SeededRng(seed)
}

impl SeededRng {
    /// Return the next fraction in the half-open interval [0, 1).
    pub fn next_fraction(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6d2b79f5);
        let mut t = (self.0 ^ (self.0 >> 15)).wrapping_mul(self.0 | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        f64::from(t ^ (t >> 14)) / 4294967296.0
    }

    /// Choose an integer below the upper bound. An empty range yields zero.
    pub fn int(&mut self, max: usize) -> usize {
        (self.next_fraction() * max.max(1) as f64) as usize
    }

    /// Choose an element without advancing the generator for empty input.
    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        (!items.is_empty()).then(|| &items[self.int(items.len())])
    }

    /// Generate exactly `length` lowercase hexadecimal digits.
    pub fn hex(&mut self, length: usize) -> String {
        (0..length)
            .map(|_| b"0123456789abcdef"[self.int(16)] as char)
            .collect()
    }

    /// Create a reproducible v4-shaped identifier.
    pub fn uuid(&mut self) -> String {
        format!(
            "{}-{}-4{}-{:x}{}-{}",
            self.hex(8),
            self.hex(4),
            self.hex(3),
            8 + self.int(4),
            self.hex(3),
            self.hex(12)
        )
    }
}

/// FNV-1a over JavaScript UTF-16 code units, including surrogate pairs.
pub fn hash_label(label: &str) -> u32 {
    label.encode_utf16().fold(0x811c9dc5, |hash, unit| {
        (hash ^ u32::from(unit)).wrapping_mul(0x01000193)
    })
}

/// Derive a reproducible hexadecimal string from a label.
pub fn mock_hex(label: &str, length: usize) -> String {
    create_seeded_rng(hash_label(label)).hex(length)
}

/// Public key fixture for a named account.
pub fn mock_pubkey(name: &str) -> String {
    mock_hex(&format!("pubkey:{name}"), 64)
}

/// Event identifier fixture for a label.
pub fn mock_event_id(label: &str) -> String {
    mock_hex(&format!("event:{label}"), 64)
}

/// Return a synthetic signature for assertions. No signing key is involved.
pub fn mock_signature(label: &str) -> String {
    mock_hex(&format!("sig:{label}"), 128)
}

/// Compute the lower-case SHA-256 digest of UTF-8 input for fixture assertions.
pub fn sha256_hex(input: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(input.as_bytes()))
}
