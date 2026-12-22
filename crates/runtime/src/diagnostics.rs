//! Bounded host diagnostics. Rejected messages never generate a wire diagnostic.

use std::collections::BTreeSet;

/// Stable host warning for unsupported request types.
pub const KEHTO_UNRECOGNIZED_MESSAGE_TYPE: &str = "KEHTO_UNRECOGNIZED_MESSAGE_TYPE";
/// Distinct domain/type pairs to warn about before one final notice.
pub const UNRECOGNIZED_TYPE_WARNING_LIMIT: usize = 16;

/// Reports a sanitized type at most once without retaining payloads or source IDs.
#[derive(Default)]
pub struct UnrecognizedTypeDiagnostic {
    seen: BTreeSet<(String, String)>,
    exhausted: bool,
}

/// Create a per-runtime diagnostic. The caller chooses its logging sink.
///
/// ```
/// use kehto_runtime::create_unrecognized_type_diagnostic;
/// let mut ignored = create_unrecognized_type_diagnostic();
/// assert!(ignored.report("storage", "storage.clear").is_some());
/// assert!(ignored.report("storage", "storage.clear").is_none());
/// ```
pub fn create_unrecognized_type_diagnostic() -> UnrecognizedTypeDiagnostic {
    UnrecognizedTypeDiagnostic::default()
}

impl UnrecognizedTypeDiagnostic {
    /// Return a bounded, payload-free warning for a dropped request. Supply a
    /// fixed trusted domain name and the potentially untrusted message type.
    pub fn report(&mut self, domain: &str, message_type: &str) -> Option<String> {
        if self.exhausted {
            return None;
        }
        let label = if printable(message_type) {
            message_type
        } else {
            "<unprintable>"
        };
        let pair = (domain.to_owned(), label.to_owned());
        if self.seen.contains(&pair) {
            return None;
        }
        if self.seen.len() >= UNRECOGNIZED_TYPE_WARNING_LIMIT {
            self.exhausted = true;
            return Some(format!(
                "[{KEHTO_UNRECOGNIZED_MESSAGE_TYPE}] Reached {UNRECOGNIZED_TYPE_WARNING_LIMIT} distinct unrecognized types. Further types are ignored without a warning."
            ));
        }
        self.seen.insert(pair);
        Some(format!(
            "[{KEHTO_UNRECOGNIZED_MESSAGE_TYPE}] Ignored \"{label}\". Check the {domain} NAP revision or register a supported extension. Warned once per type, at most {UNRECOGNIZED_TYPE_WARNING_LIMIT} types per instance."
        ))
    }
}

fn printable(name: &str) -> bool {
    if name.len() > 64 || !name.as_bytes().first().is_some_and(u8::is_ascii_lowercase) {
        return false;
    }
    let mut count = 0;
    for segment in name.split('.') {
        if !(1..=32).contains(&segment.len()) || !segment.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return false;
        }
        count += 1;
    }
    (2..=5).contains(&count)
}
