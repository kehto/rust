//! The loopback transport accepts commands only from the trusted parent.
//! Static assets carry no credentials. Keep the random secret in the launch
//! URL fragment, outside the path, request logs and iframe's srcdoc.

use crate::desk::{Command, Desk};
use kehto_shell::WEB_PROJECTION_JS;
use std::io::{Cursor, Read};
use std::net::SocketAddr;
use tiny_http::{Header, Method, Request, Response};

const CSP: &str = concat!(
    "default-src 'none'; frame-src 'none'; frame-ancestors 'none'; ",
    "script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; ",
    "connect-src 'self'; img-src data:; base-uri 'none'; form-action 'none'"
);
const MAX_BODY_BYTES: usize = 64 * 1024;
const HTTP_SCHEME: &str = "http";
const HTTP_DEFAULT_PORT: u16 = 80;

type Reply = Response<Cursor<Vec<u8>>>;

pub(crate) struct Access {
    host: String,
    origin: String,
    key: String,
}

impl Access {
    pub(crate) fn new(address: SocketAddr) -> Result<Self, getrandom::Error> {
        // Match browser serialization of Host and Origin. The URL parser
        // drops HTTP's default port, including when it was explicitly given.
        let host = match address {
            SocketAddr::V4(addr) if addr.port() == HTTP_DEFAULT_PORT => addr.ip().to_string(),
            SocketAddr::V6(addr) if addr.port() == HTTP_DEFAULT_PORT => format!("[{}]", addr.ip()),
            other => other.to_string(),
        };
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes)?;
        Ok(Self {
            origin: format!("{HTTP_SCHEME}://{host}"),
            host,
            key: hex::encode(bytes),
        })
    }

    pub(crate) fn url(&self) -> String {
        format!("{}/#{}", self.origin, self.key)
    }

    fn command(&self, request: &mut Request) -> Result<Command, u16> {
        if !exact_header(request, "Origin", &self.origin)
            || !exact_header(request, "X-Kehto-Session", &self.key)
        {
            return Err(403);
        }
        if !exact_header(request, "Content-Type", "application/json") {
            return Err(415);
        }
        let length = request.body_length();
        read_command(request.as_reader(), length)
    }

    pub(crate) fn route(&self, desk: &mut Desk, request: &mut Request) -> Reply {
        if !exact_header(request, "Host", &self.host) {
            return error(403);
        }
        match (request.method(), request.url()) {
            (&Method::Get, "/") => reply("text/html", include_str!("../web/index.html")),
            (&Method::Get, "/desk.css") => reply("text/css", include_str!("../web/desk.css")),
            (&Method::Get, "/desk.js") => reply("text/javascript", include_str!("../web/desk.js")),
            (&Method::Get, "/projection.js") => reply("text/javascript", WEB_PROJECTION_JS),
            (&Method::Post, "/call") => {
                match self.command(request).and_then(|cmd| desk.handle(cmd)) {
                    Ok(value) => reply("application/json", &value.to_string()),
                    Err(status) => error(status),
                }
            }
            _ => error(404),
        }
    }
}

// Bound the reader even if the transport exposes a whole connection. A
// truncated body cannot issue a command, even when its prefix is valid JSON.
fn read_command(reader: &mut dyn Read, length: Option<usize>) -> Result<Command, u16> {
    let length = length.filter(|&len| len <= MAX_BODY_BYTES).ok_or(413u16)?;
    let mut body = vec![0; length];
    reader.read_exact(&mut body).map_err(|_| 400u16)?;
    serde_json::from_slice(&body).map_err(|_| 400)
}

fn exact_header(request: &Request, name: &'static str, expected: &str) -> bool {
    let mut values = request
        .headers()
        .iter()
        .filter(|header| header.field.equiv(name));
    values
        .next()
        .is_some_and(|header| header.value.as_str() == expected)
        && values.next().is_none()
}

fn error(status: u16) -> Reply {
    reply("application/json", "null").with_status_code(status)
}

fn reply(mime: &str, body: &str) -> Reply {
    let mut response = Response::from_data(body.as_bytes());
    let content_type = format!("{mime}; charset=utf-8");
    for (name, value) in [
        ("Content-Type", content_type.as_str()),
        ("Content-Security-Policy", CSP),
        ("X-Frame-Options", "DENY"),
        ("X-Content-Type-Options", "nosniff"),
        ("Cross-Origin-Resource-Policy", "same-origin"),
        ("Referrer-Policy", "no-referrer"),
        ("Cache-Control", "no-store"),
    ] {
        response.add_header(Header::from_bytes(name, value).expect("static response header"));
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_and_request_authorities_match_the_browser() {
        for (address, authority) in [
            ("127.0.0.1:80", "127.0.0.1"),
            ("127.0.0.1:8080", "127.0.0.1:8080"),
            ("[::1]:80", "[::1]"),
            ("[::1]:4175", "[::1]:4175"),
        ] {
            let access = Access::new(address.parse().expect("IP socket")).expect("random key");
            assert_eq!(access.host, authority);
            assert_eq!(access.origin.split_once("://"), Some(("http", authority)));
            assert_eq!(
                access.url().split_once("/#"),
                Some((access.origin.as_str(), access.key.as_str()))
            );
        }
    }

    #[test]
    fn commands_require_exactly_the_advertised_bytes() {
        let stop = br#"{"op":"stop"}"#.as_slice();
        let mut truncated = stop;
        assert!(matches!(read_command(&mut truncated, None), Err(413)));
        assert_eq!(truncated, stop);
        assert!(matches!(
            read_command(&mut truncated, Some(stop.len() + 1)),
            Err(400)
        ));
        let stream = [stop, stop].concat();
        let mut reader = stream.as_slice();
        assert!(matches!(
            read_command(&mut reader, Some(stop.len())),
            Ok(Command::Stop)
        ));
        assert_eq!(reader, stop);
    }
}
