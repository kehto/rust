use std::collections::BTreeMap;

struct MediaType {
    essence: String,
    params: BTreeMap<String, String>,
}

fn token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+.^_`|~-".contains(&b))
}

fn quoted(s: &str) -> Option<(String, &str)> {
    let mut value = String::new();
    let mut chars = s.char_indices();
    while let Some((index, c)) = chars.next() {
        let c = match c {
            '"' => return Some((value, s[index + 1..].trim_start())),
            '\\' => chars.next()?.1,
            other => other,
        };
        if c.is_control() && c != '\t' {
            return None;
        }
        value.push(c);
    }
    None
}

fn parse(s: &str) -> Option<MediaType> {
    let (essence, mut rest) = s.split_at(s.find(';').unwrap_or(s.len()));
    let (kind, subtype) = essence.trim().split_once('/')?;
    if !token(kind) || !token(subtype) {
        return None;
    }
    let mut params = BTreeMap::new();
    while !rest.is_empty() {
        let (key, tail) = rest.strip_prefix(';')?.split_once('=')?;
        let key = key.trim().to_ascii_lowercase();
        if !token(&key) || params.contains_key(&key) {
            return None;
        }
        let tail = tail.trim_start();
        let mut value;
        if let Some(fragment) = tail.strip_prefix('"') {
            (value, rest) = quoted(fragment)?;
        } else {
            let (raw, next) = tail.split_at(tail.find(';').unwrap_or(tail.len()));
            value = raw.trim_end().to_owned();
            if key != "codecs" && !token(&value) {
                return None;
            }
            rest = next;
        }
        if key == "codecs" {
            let codecs = value.split(',').map(str::trim).collect::<Vec<_>>();
            if !codecs.iter().all(|c| token(c)) {
                return None;
            }
            value = codecs.join(",");
        }
        params.insert(key, value);
    }
    Some(MediaType {
        essence: essence.trim().to_ascii_lowercase(),
        params,
    })
}

/// Pick the first advertised MIME type that satisfies a requested format.
/// An empty request accepts any valid candidate. Malformed requests fail
/// before simulated consent, even if another requested type would work.
///
/// ```
/// use kehto_mocks::select_capture_mime_type;
/// let formats = ["audio/webm;codecs=opus", "audio/mp4"];
/// assert_eq!(select_capture_mime_type(&formats,&["AUDIO/WEBM"]),Ok(Some(formats[0])));
/// assert_eq!(select_capture_mime_type(&formats,&["audio/wav"]),Ok(None));
/// ```
pub fn select_capture_mime_type<'a>(
    advertised: &[&'a str],
    requested: &[&str],
) -> Result<Option<&'a str>, &'static str> {
    let requested = requested
        .iter()
        .map(|s| parse(s))
        .collect::<Option<Vec<_>>>()
        .ok_or("malformed MIME type")?;
    for &candidate in advertised {
        let Some(actual) = parse(candidate) else {
            continue;
        };
        if requested.is_empty()
            || requested.iter().any(|wanted| {
                actual.essence == wanted.essence
                    && wanted
                        .params
                        .iter()
                        .all(|(k, v)| actual.params.get(k) == Some(v))
            })
        {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}
