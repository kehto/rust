use super::{NappletResolutionError as Error, ResolutionResult};

pub(super) type TextDecode<'a> = Box<dyn FnOnce(&[u8]) -> ResolutionResult<String> + Send + 'a>;

/// How to decode entry bytes after the signature and every hash pass.
/// Neither policy changes the bytes retained by the artifact or cache.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EntryDecoding {
    /// Require valid UTF-8. This is the default for all existing entry points.
    #[default]
    Strict,
    /// Match the Web `TextDecoder` default. Replace malformed sequences with
    /// U+FFFD and strip one leading BOM. Use without a custom decoder.
    Utf8Replacement,
}

#[derive(Default)]
pub(super) struct Decoder<'a> {
    pub policy: EntryDecoding,
    pub custom: Option<TextDecode<'a>>,
}

impl Decoder<'_> {
    pub fn decode(self, bytes: &[u8]) -> ResolutionResult<String> {
        if self.policy == EntryDecoding::Utf8Replacement {
            if self.custom.is_some() {
                return Err(Error::invalid(
                    "UTF-8 replacement cannot be combined with a custom decoder",
                ));
            }
            let entry = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
            return Ok(String::from_utf8_lossy(entry).into_owned());
        }

        // The shell executes index_html(). A custom decoder may reject the
        // entry but must never substitute another document for the signed one.
        let original = std::str::from_utf8(bytes)
            .map_err(|_| Error::invalid("index.html is not valid UTF-8"))?;
        let canonical = original.strip_prefix('\u{feff}').unwrap_or(original);
        if let Some(decode) = self.custom {
            let decoded = decode(bytes)?;
            if decoded == canonical {
                return Ok(decoded);
            }
            if decoded != original {
                return Err(Error::invalid(
                    "text decoder changed the signed entry document",
                ));
            }
        }
        Ok(canonical.to_owned())
    }
}
