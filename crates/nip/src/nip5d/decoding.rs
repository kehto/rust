use super::{NappletResolutionError as Error, ResolutionResult};

pub(super) type TextDecode<'a> = Box<dyn FnOnce(&[u8]) -> ResolutionResult<String> + Send + 'a>;

/// Text compatibility for signed publications. No mode changes the event,
/// the bytes retained by the artifact or cache, or the verification order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PublicationText {
    /// Use Rust manifest checks and require valid UTF-8. This is the default.
    #[default]
    Strict,
    /// Match the Web `TextDecoder` default. Replace malformed sequences with
    /// U+FFFD and strip one leading BOM. Use without a custom decoder.
    Utf8Replacement,
    /// Use the same entry replacement and match Web's ECMAScript checks
    /// for current descriptions and named lineage. Legacy parsing is unchanged.
    Web,
}

impl PublicationText {
    pub(super) fn blank_description(self, content: &str) -> bool {
        if self == Self::Web {
            // ECMAScript WhiteSpace + LineTerminator includes the BOM and
            // excludes NEXT LINE. Only test presence, preserving signed text.
            return content
                .chars()
                .all(|c| c == '\u{feff}' || (c != '\u{85}' && c.is_whitespace()));
        }
        content.trim().is_empty()
    }

    pub(super) fn valid_lineage_id(self, id: &str) -> bool {
        !id.is_empty()
            && !id.contains(['\n', '\r'])
            && (self != Self::Web || !id.contains(['\u{2028}', '\u{2029}']))
    }
}

#[derive(Default)]
pub(super) struct Decoder<'a> {
    pub policy: PublicationText,
    pub custom: Option<TextDecode<'a>>,
}

impl Decoder<'_> {
    pub fn decode(self, bytes: &[u8]) -> ResolutionResult<String> {
        if self.policy != PublicationText::Strict {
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
