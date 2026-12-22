use super::ProjectionError;
use html5ever::tokenizer::{
    BufferQueue, StartTag, TagToken, Token, TokenSink, TokenSinkResult, Tokenizer, states::RawKind,
};
use std::cell::Cell;

#[derive(Default)]
pub(super) struct Scan {
    frame: Cell<bool>,
    hint: Cell<bool>,
}

impl Scan {
    pub(super) fn reject_frame(&self) -> Result<(), ProjectionError> {
        if self.frame.get() {
            return Err(ProjectionError::NestedContext);
        }
        Ok(())
    }

    pub(super) fn reject_hint(&self) -> Result<(), ProjectionError> {
        if self.hint.get() {
            return Err(ProjectionError::ResourceHint);
        }
        Ok(())
    }
}

fn has_hint(rel: &str) -> bool {
    rel.split_ascii_whitespace().any(|token| {
        ["preconnect", "dns-prefetch", "prerender"]
            .iter()
            .any(|hint| token.eq_ignore_ascii_case(hint))
    })
}

// Decode character references with an HTML tokenizer. No DOM, subresource
// requests, script execution or reserialization of the signed document.
impl TokenSink for Scan {
    type Handle = ();

    fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
        if let TagToken(tag) = token
            && tag.kind == StartTag
        {
            match tag.name.as_ref() {
                "iframe" | "frame" | "frameset" | "object" | "embed" | "portal" | "fencedframe" => {
                    self.frame.set(true);
                }
                "link"
                    if tag
                        .attrs
                        .iter()
                        .any(|attr| &*attr.name.local == "rel" && has_hint(&attr.value)) =>
                {
                    self.hint.set(true);
                }
                "script" => return TokenSinkResult::RawData(RawKind::ScriptData),
                "style" | "xmp" => return TokenSinkResult::RawData(RawKind::Rawtext),
                "textarea" | "title" => return TokenSinkResult::RawData(RawKind::Rcdata),
                _ => {}
            }
        }
        TokenSinkResult::Continue
    }
}

pub(super) fn inspect(html: &str) -> Scan {
    let queue = BufferQueue::default();
    queue.push_back(html.into());
    let tokenizer = Tokenizer::new(Scan::default(), Default::default());
    let _ = tokenizer.feed(&queue);
    tokenizer.end();
    tokenizer.sink
}

/// Detect nested browsing contexts before any signed bytes become a document.
pub fn napplet_markup_has_frame(html: &str) -> bool {
    inspect(html).frame.get()
}

/// Detect link relations that can initiate requests outside the frame CSP.
pub fn napplet_markup_has_resource_hint(html: &str) -> bool {
    inspect(html).hint.get()
}

fn trim(text: &str) -> &str {
    text.trim_start_matches([' ', '\t', '\n', '\x0c', '\r'])
}

fn strip_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    text.get(..prefix.len())?
        .eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

// Only cross ordinary whitespace, a bare HTML doctype and bare containers.
// A fake head in a comment, script, attribute or template cannot delay CSP.
pub(super) fn insert_head(html: &str, content: &str) -> String {
    let mut rest = trim(html);
    if let Some(after) = strip_ci(rest, "<!doctype")
        && trim(after).len() < after.len()
        && let Some(after) = strip_ci(trim(after), "html")
        && let Some(after) = trim(after).strip_prefix('>')
    {
        rest = trim(after);
    }
    if let Some(after) = strip_ci(rest, "<html>") {
        rest = trim(after);
    }
    if let Some(after) = strip_ci(rest, "<head>") {
        let start = &html[..html.len() - after.len()];
        format!("{start}{content}{after}")
    } else {
        let start = &html[..html.len() - rest.len()];
        format!("{start}<head>{content}</head>{rest}")
    }
}
