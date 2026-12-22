//! Field desk uses a browser as its view. The Rust host owns all authority.
//! Replace this example's loopback transport with an application-specific
//! connection to the trusted parent to embed the same shell in a webview.

mod desk;
mod http;

use desk::Desk;
use http::Access;
use std::net::Ipv4Addr;
use tiny_http::Server;

/// Failures during startup, including signed fixture verification.
pub type Error = Box<dyn std::error::Error + Send + Sync>;

const MANIFEST: &str = include_str!("../applet/manifest.json");
const APPLET: &[u8] = include_bytes!("../applet/index.html");

const USAGE: &str = "Usage: kehto-host-shell [--port PORT]\nOpen the printed URL in one browser tab. Port 0 chooses a free loopback port.";

/// Start the example on IPv4 loopback. Keep the printed URL private. Use
/// `--port 0` for an ephemeral port or `--help` to print the usage text.
///
/// The server runs until the trusted parent issues the Stop command.
pub fn run(args: impl Iterator<Item = String>) -> Result<(), Error> {
    let args: Vec<_> = args.collect();
    let port = match args.as_slice() {
        [] => 0,
        [flag] if flag == "--help" => {
            println!("{USAGE}");
            return Ok(());
        }
        [flag, port] if flag == "--port" => port.parse()?,
        _ => return Err(USAGE.into()),
    };
    let mut desk = Desk::new(MANIFEST, APPLET)?;
    let server = Server::http((Ipv4Addr::LOCALHOST, port))?;
    let address = server.server_addr().to_ip().expect("TCP listener");
    let access = Access::new(address)?;
    println!("{}", access.url());
    for mut request in server.incoming_requests() {
        let response = access.route(&mut desk, &mut request);
        // A tab may have gone away after sending its final close.
        let _ = request.respond(response);
        if desk.stopped {
            break;
        }
    }
    Ok(())
}
