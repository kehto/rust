use bech32::primitives::decode::CheckedHrpstring;
use bech32::{Bech32, Checksum, Hrp};
use serde::{Deserialize, Serialize};

const INVALID: &str = "invalid-nip19";
pub(super) const UNSUPPORTED: &str = "unsupported NIP-19 type";

// NAP-COMMON and nostr-tools support identifiers up to 5,000 characters.
// Use the Bech32 checksum unchanged with the NIP-19 length bound.
enum Nip19Checksum {}

impl Checksum for Nip19Checksum {
    type MidstateRepr = u32;
    type CorrectionField = <Bech32 as Checksum>::CorrectionField;
    const ROOT_GENERATOR: Self::CorrectionField = Bech32::ROOT_GENERATOR;
    const ROOT_EXPONENTS: std::ops::RangeInclusive<usize> = Bech32::ROOT_EXPONENTS;
    const CODE_LENGTH: usize = 5_000;
    const CHECKSUM_LENGTH: usize = Bech32::CHECKSUM_LENGTH;
    const GENERATOR_SH: [u32; 5] = Bech32::GENERATOR_SH;
    const TARGET_RESIDUE: u32 = Bech32::TARGET_RESIDUE;
}

/// Public NIP-19 identifiers accepted by NAP-COMMON. Secret keys have no representation.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(
    tag = "type",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum CommonNip19EncodeInput {
    /// A public key.
    Npub {
        /// 32 bytes encoded as lowercase hex.
        hex: String,
    },
    /// A Nostr event ID.
    Note {
        /// 32 bytes encoded as lowercase hex.
        hex: String,
    },
    /// A profile and optional discovery hints.
    Nprofile {
        /// Hex public key.
        pubkey: String,
        /// Advisory relay URLs in input order.
        #[serde(default)]
        relays: Vec<String>,
    },
    /// An event with optional author and kind metadata.
    Nevent {
        /// Hex event ID.
        event_id: String,
        /// Advisory relay URLs.
        #[serde(default)]
        relays: Vec<String>,
        /// Hex public key.
        #[serde(skip_serializing_if = "Option::is_none")]
        author: Option<String>,
        /// Nostr kind number.
        #[serde(skip_serializing_if = "Option::is_none")]
        kind: Option<u32>,
    },
    /// An addressable event.
    Naddr {
        /// Opaque, case-sensitive identifier.
        identifier: String,
        /// Hex public key.
        pubkey: String,
        /// Nostr kind number.
        kind: u32,
        /// Advisory relay URLs.
        #[serde(default)]
        relays: Vec<String>,
    },
    /// A relay URL encoded as UTF-8 by the web COMMON service.
    Nrelay {
        /// Untrusted relay URL.
        relay: String,
    },
}

fn hex_bytes(s: &str) -> Result<[u8; 32], &'static str> {
    let mut bytes = [0; 32];
    if !super::lower_hex(s) {
        return Err(INVALID);
    }
    hex::decode_to_slice(s, &mut bytes).map_err(|_| INVALID)?;
    Ok(bytes)
}

fn add_tlv(bytes: &mut Vec<u8>, tag: u8, data: &[u8]) -> Result<(), &'static str> {
    let len = u8::try_from(data.len()).map_err(|_| INVALID)?;
    bytes.extend([tag, len]);
    bytes.extend_from_slice(data);
    Ok(())
}

fn pointer(
    value: &[u8],
    relays: &[String],
    author: Option<&str>,
    kind: Option<u32>,
) -> Result<Vec<u8>, &'static str> {
    // Match nostr-tools' descending TLV type order, preserving relay order.
    let mut bytes = Vec::new();
    if let Some(kind) = kind {
        add_tlv(&mut bytes, 3, &kind.to_be_bytes())?;
    }
    if let Some(author) = author {
        add_tlv(&mut bytes, 2, &hex_bytes(author)?)?;
    }
    for relay in relays {
        add_tlv(&mut bytes, 1, relay.as_bytes())?;
        if bytes.len() > Nip19Checksum::CODE_LENGTH {
            return Err(INVALID);
        }
    }
    add_tlv(&mut bytes, 0, value)?;
    Ok(bytes)
}

/// Encode an identifier in the same order as the web service.
///
/// ```
/// use kehto_services::{CommonNip19EncodeInput, encode_nip19, decode_nip19};
/// let link = CommonNip19EncodeInput::Nrelay { relay: "wss://relay.example".into() };
/// let text = encode_nip19(&link).unwrap();
/// assert_eq!(decode_nip19(&text), Ok(link));
/// ```
pub fn encode_nip19(input: &CommonNip19EncodeInput) -> Result<String, &'static str> {
    use CommonNip19EncodeInput::*;
    let (name, data) = match input {
        Npub { hex } => ("npub", hex_bytes(hex)?.to_vec()),
        Note { hex } => ("note", hex_bytes(hex)?.to_vec()),
        Nprofile { pubkey, relays } => (
            "nprofile",
            pointer(&hex_bytes(pubkey)?, relays, None, None)?,
        ),
        Nevent {
            event_id,
            relays,
            author,
            kind,
        } => (
            "nevent",
            pointer(&hex_bytes(event_id)?, relays, author.as_deref(), *kind)?,
        ),
        Naddr {
            identifier,
            pubkey,
            kind,
            relays,
        } => (
            "naddr",
            pointer(identifier.as_bytes(), relays, Some(pubkey), Some(*kind))?,
        ),
        Nrelay { relay } => ("nrelay", relay.as_bytes().to_vec()),
    };
    let hrp = Hrp::parse_unchecked(name);
    bech32::encode::<Nip19Checksum>(hrp, &data).map_err(|_| INVALID)
}

fn read_hex(bytes: &[u8]) -> Result<String, &'static str> {
    (bytes.len() == 32)
        .then(|| hex::encode(bytes))
        .ok_or(INVALID)
}

fn text(bytes: &[u8]) -> Result<String, &'static str> {
    std::str::from_utf8(bytes)
        .map(String::from)
        .map_err(|_| INVALID)
}

#[derive(Default)]
struct Pointer<'a> {
    value: Option<&'a [u8]>,
    relays: Vec<String>,
    author: Option<String>,
    kind: Option<u32>,
}

fn read_pointer<'a>(mut data: &'a [u8], profile: bool) -> Result<Pointer<'a>, &'static str> {
    let mut p = Pointer::default();
    while !data.is_empty() {
        let [tag, len, rest @ ..] = data else {
            return Err(INVALID);
        };
        let (bytes, tail) = rest.split_at_checked(*len as usize).ok_or(INVALID)?;
        match tag {
            0 if p.value.is_none() => p.value = Some(bytes),
            1 => p.relays.push(text(bytes)?),
            2 if !profile && p.author.is_none() => p.author = Some(read_hex(bytes)?),
            3 if !profile && p.kind.is_none() => {
                p.kind = Some(u32::from_be_bytes(bytes.try_into().map_err(|_| INVALID)?))
            }
            _ => {}
        }
        data = tail;
    }
    Ok(p)
}

/// Decode a public identifier, verifying its Bech32 checksum and padding.
/// Unknown TLVs are ignored. Relay hints are returned as data only.
pub fn decode_nip19(value: &str) -> Result<CommonNip19EncodeInput, &'static str> {
    use CommonNip19EncodeInput::*;
    if value.len() > Nip19Checksum::CODE_LENGTH {
        return Err(INVALID);
    }
    let parsed = CheckedHrpstring::new::<Nip19Checksum>(value).map_err(|_| INVALID)?;
    parsed.validate_segwit_padding().map_err(|_| INVALID)?;
    let hrp = parsed.hrp();
    let prefix = hrp.as_str();
    if !matches!(
        prefix,
        "npub" | "note" | "nrelay" | "nprofile" | "nevent" | "naddr"
    ) {
        return Err(UNSUPPORTED);
    }
    let data: Vec<u8> = parsed.byte_iter().collect();
    Ok(match prefix {
        "npub" => Npub {
            hex: read_hex(&data)?,
        },
        "note" => Note {
            hex: read_hex(&data)?,
        },
        "nrelay" => Nrelay {
            relay: text(&data)?,
        },
        _ => {
            let p = read_pointer(&data, prefix == "nprofile")?;
            let value = p.value.ok_or(INVALID)?;
            match prefix {
                "nprofile" => Nprofile {
                    pubkey: read_hex(value)?,
                    relays: p.relays,
                },
                "nevent" => Nevent {
                    event_id: read_hex(value)?,
                    relays: p.relays,
                    author: p.author,
                    kind: p.kind,
                },
                _ => Naddr {
                    identifier: text(value)?,
                    pubkey: p.author.ok_or(INVALID)?,
                    kind: p.kind.ok_or(INVALID)?,
                    relays: p.relays,
                },
            }
        }
    })
}
