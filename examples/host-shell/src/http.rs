//! The loopback transport accepts commands only from the trusted parent.
//! Static assets carry no credentials. Keep the random secret in the launch
//! URL fragment, outside the path, request logs and iframe's srcdoc.

use crate::desk::{Command, Desk};
use kehto_shell::WEB_PROJECTION_JS;
use std::io::Cursor;
use tiny_http::{Header, Method, Request, Response};

const CSP: &str = concat!(
    "default-src 'none'; frame-src 'none'; frame-ancestors 'none'; ",
    "script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; ",
    "connect-src 'self'; img-src data:; base-uri 'none'; form-action 'none'"
);
const MAX_BODY_BYTES: usize = 64 * 1024;

type Reply = Response<Cursor<Vec<u8>>>;

pub(crate) struct Access {
    host: String,
    origin: String,
    key: String,
}

impl Access {
    pub(crate) fn new(host: String) -> Result<Self, getrandom::Error> {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes)?;
        Ok(Self {
            origin: format!("http://{host}"),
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
        if request.body_length().is_none_or(|len| len > MAX_BODY_BYTES) {
            return Err(413);
        }
        serde_json::from_reader(request.as_reader()).map_err(|_| 400)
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
