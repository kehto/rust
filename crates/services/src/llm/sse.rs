use super::LlmAbortSignal;
use std::io::{self, BufReader, Read};

#[derive(Default)]
struct EventData {
    lines: Vec<String>,
    started: bool,
}

impl EventData {
    fn line(&mut self, bytes: &[u8]) -> Option<String> {
        let mut line = String::from_utf8_lossy(bytes);
        if !self.started {
            self.started = true;
            if let Some(first) = line.strip_prefix('\u{feff}') {
                line = first.to_owned().into();
            }
        }
        if line.is_empty() {
            return self.take();
        }
        let (field, value) = line.split_once(':').unwrap_or((&line, ""));
        if field == "data" {
            self.lines
                .push(value.strip_prefix(' ').unwrap_or(value).to_owned());
        }
        None
    }
    fn take(&mut self) -> Option<String> {
        if self.lines.is_empty() {
            return None;
        }
        let data = self.lines.join("\n");
        self.lines.clear();
        Some(data)
    }
}

/// Read the data fields of an SSE stream, preserving multiline events and
/// UTF-8 characters split across reads. Handles CR, LF and CRLF delimiters.
/// Drop the iterator to release the response early. An aborted signal stops
/// iteration at the next read. The HTTP adapter must interrupt blocked I/O.
///
/// ```
/// use kehto_services::llm::read_llm_sse_data;
/// let bytes = b": comment\r\ndata: first\r\ndata: second\r\n\r\n";
/// let events = read_llm_sse_data(&bytes[..], None).collect::<std::io::Result<Vec<_>>>().unwrap();
/// assert_eq!(events, ["first\nsecond"]);
/// ```
pub fn read_llm_sse_data<R: Read>(
    body: R,
    signal: Option<&LlmAbortSignal>,
) -> impl Iterator<Item = io::Result<String>> {
    let mut reader = BufReader::new(body).bytes();
    let mut event = EventData::default();
    let mut line = Vec::new();
    let mut skip_lf = false;
    let mut done = false;
    std::iter::from_fn(move || {
        while !done && !signal.is_some_and(LlmAbortSignal::aborted) {
            let next = reader.next();
            if skip_lf && matches!(next, Some(Ok(b'\n'))) {
                skip_lf = false;
                continue;
            }
            skip_lf = matches!(next, Some(Ok(b'\r')));
            match next {
                Some(Ok(b'\r' | b'\n')) => {
                    let data = event.line(&line);
                    line.clear();
                    if let Some(data) = data {
                        return Some(Ok(data));
                    }
                }
                Some(Ok(byte)) => line.push(byte),
                Some(Err(error)) => {
                    done = true;
                    return Some(Err(error));
                }
                None => {
                    done = true;
                    return event.line(&line).or_else(|| event.take()).map(Ok);
                }
            }
        }
        None
    })
}
