use super::{tags_named, unique_tag};
use crate::{lowercase_hex, verify_blob_hash};
use serde::{Deserialize, Serialize};

/// Supported screenshot container MIME types.
pub const SCREENSHOT_FORMATS: [&str; 3] = ["image/png", "image/jpeg", "image/webp"];
/// Supported preview container MIME types.
pub const PREVIEW_FORMATS: [&str; 2] = ["video/webm", "video/mp4"];

/// Which declaration supplied the media hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PresentationMediaKind {
    /// Still image.
    Screenshot,
    /// Video preview.
    Preview,
}

/// Container recognized from the start of a fetched blob.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PresentationMediaFormat {
    /// Portable Network Graphics.
    #[serde(rename = "image/png")]
    Png,
    /// JPEG.
    #[serde(rename = "image/jpeg")]
    Jpeg,
    /// WebP.
    #[serde(rename = "image/webp")]
    Webp,
    /// WebM container.
    #[serde(rename = "video/webm")]
    Webm,
    /// MPEG-4 container.
    #[serde(rename = "video/mp4")]
    Mp4,
}

impl PresentationMediaFormat {
    /// Return the lowercase MIME type corresponding to this container.
    pub fn mime_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Webm => "video/webm",
            Self::Mp4 => "video/mp4",
        }
    }
}

/// Declared media size in pixels.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dimensions {
    /// Positive pixel width.
    pub width: u64,
    /// Positive pixel height.
    pub height: u64,
}

/// One unverified screenshot or preview declaration.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresentationMedia {
    /// Lowercase hex SHA-256 of the entire blob.
    pub sha256: String,
    /// Declared MIME type.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// Declared pixel dimensions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dim: Option<Dimensions>,
    /// Declared number of bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// Video duration in seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    /// Alternative text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alt: Option<String>,
}

/// Presentation metadata after applying the NIP-5D ignore rules.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PresentationMediaResult {
    /// Screenshots in manifest order.
    pub screenshots: Vec<PresentationMedia>,
    /// The single usable preview, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<PresentationMedia>,
}

pub(super) fn mime_type(value: &str) -> bool {
    fn token(value: &str) -> bool {
        value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b))
    }
    value
        .split_once('/')
        .is_some_and(|(main, sub)| token(main) && token(sub))
}

fn digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}

fn integer(value: &str) -> Option<u64> {
    if !digits(value) || (value.len() > 1 && value.starts_with('0')) {
        return None;
    }
    value.parse().ok()
}

fn dimensions(value: &str) -> Option<Dimensions> {
    let (width, height) = value.split_once('x')?;
    let width = integer(width)?;
    let height = integer(height)?;
    (width > 0 && height > 0).then_some(Dimensions { width, height })
}

fn duration(value: &str) -> Option<f64> {
    let mut parts = value.split('.');
    integer(parts.next().unwrap_or_default())?;
    if parts.next().is_some_and(|fraction| !digits(fraction)) || parts.next().is_some() {
        return None;
    }
    value.parse().ok()
}

fn parse_tag(tag: &[String], kind: PresentationMediaKind) -> Option<PresentationMedia> {
    let field = |key| {
        let mut values = tag[1..].iter().filter_map(|field| {
            let (name, value) = field.split_once(' ').unwrap_or((field, ""));
            (name == key).then_some(value)
        });
        let value = values.next()?;
        values.next().is_none().then_some(value)
    };
    let hash = field("x").filter(|hash| lowercase_hex(hash, 64))?;
    let mime = field("m").filter(|value| mime_type(value));
    let video = kind == PresentationMediaKind::Preview;
    if let Some(value) = mime {
        let normalized = value.to_ascii_lowercase();
        if (video && !normalized.starts_with("video/"))
            || (!video && !SCREENSHOT_FORMATS.contains(&normalized.as_str()))
        {
            return None;
        }
    }
    Some(PresentationMedia {
        sha256: hash.into(),
        mime_type: mime.map(String::from),
        dim: field("dim").and_then(dimensions),
        size: field("size").and_then(integer),
        duration: if video {
            field("duration").and_then(duration)
        } else {
            None
        },
        alt: field("alt")
            .filter(|text| !text.trim().is_empty())
            .map(String::from),
    })
}

/// Parse NIP-92 fields independently. A repeated hash drops only that entry,
/// a repeated optional field drops only that field, and multiple preview tags
/// drop the preview entirely.
pub fn parse_presentation_media(tags: &[Vec<String>]) -> PresentationMediaResult {
    let screenshots = tags_named(tags, "screenshot")
        .filter_map(|tag| parse_tag(tag, PresentationMediaKind::Screenshot))
        .collect();
    let preview =
        unique_tag(tags, "preview").and_then(|tag| parse_tag(tag, PresentationMediaKind::Preview));
    PresentationMediaResult {
        screenshots,
        preview,
    }
}

/// Identify a supported media container from its header. A host must still
/// decode the image or video successfully before rendering.
pub fn sniff_presentation_media_format(bytes: &[u8]) -> Option<PresentationMediaFormat> {
    use PresentationMediaFormat as Format;
    if bytes.len() < 12 {
        return None;
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(Format::Png)
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some(Format::Jpeg)
    } else if bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some(Format::Webp)
    } else if bytes.starts_with(b"\x1a\x45\xdf\xa3")
        && bytes[..bytes.len().min(64)]
            .windows(4)
            .any(|s| s == b"webm")
    {
        Some(Format::Webm)
    } else if &bytes[4..8] == b"ftyp" {
        Some(Format::Mp4)
    } else {
        None
    }
}

/// Check the blob digest, supported container, intended use and declared MIME type.
/// Feed these same bytes to the matching decoder. Keep generic artwork if it fails.
pub fn verify_presentation_media_bytes(
    bytes: &[u8],
    media: &PresentationMedia,
    kind: PresentationMediaKind,
) -> Option<PresentationMediaFormat> {
    if !verify_blob_hash(bytes, &media.sha256) {
        return None;
    }
    let format = sniff_presentation_media_format(bytes)?;
    let allowed: &[&str] = match kind {
        PresentationMediaKind::Screenshot => &SCREENSHOT_FORMATS,
        PresentationMediaKind::Preview => &PREVIEW_FORMATS,
    };
    let mime = format.mime_type();
    (allowed.contains(&mime)
        && media
            .mime_type
            .as_ref()
            .is_none_or(|m| m.eq_ignore_ascii_case(mime)))
    .then_some(format)
}
