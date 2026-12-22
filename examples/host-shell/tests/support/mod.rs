//! Exercise the real binary as a trusted parent, including process shutdown.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

pub struct Host {
    child: Child,
    pub addr: String,
    pub key: String,
}

impl Host {
    pub fn start(args: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_kehto-host-shell"))
            .args(args)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut url = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut url)
            .unwrap();
        let (origin, key) = url.trim().split_once("/#").expect("launch URL");
        let addr = origin.strip_prefix("http://").unwrap();
        assert!(addr.starts_with("127.0.0.1:"));
        assert_eq!(key.len(), 64);
        Self {
            child,
            addr: addr.to_owned(),
            key: key.to_owned(),
        }
    }

    pub fn stop(mut self) {
        self.call(json!({"op":"stop"}));
        assert!(self.child.wait().unwrap().success());
    }

    pub fn request(&self, path: &str, headers: &str, body: &str, status: u16) -> (String, String) {
        let mut socket = TcpStream::connect(&self.addr).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(8)))
            .unwrap();
        // HTTP/1.0 makes the end of the stream the response boundary.
        write!(
            socket,
            "{path} HTTP/1.0\r\n{headers}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).unwrap();
        let (headers, body) = response.split_once("\r\n\r\n").unwrap();
        let actual: u16 = headers.split_whitespace().nth(1).unwrap().parse().unwrap();
        assert_eq!(actual, status, "unexpected response for {path}");
        (headers.to_ascii_lowercase(), body.into())
    }

    pub fn headers(&self) -> String {
        format!(
            "Host: {}\r\nOrigin: http://{}\r\nContent-Type: application/json\r\nX-Kehto-Session: {}",
            self.addr, self.addr, self.key
        )
    }

    pub fn call_status(&self, command: Value, status: u16) -> Value {
        let (_, body) = self.request("POST /call", &self.headers(), &command.to_string(), status);
        serde_json::from_str(&body).unwrap()
    }

    pub fn call(&self, command: Value) -> Value {
        self.call_status(command, 200)
    }

    pub fn open(&self, storage: bool) -> Value {
        self.call(json!({"op":"open","storage":storage,"palette":"pine"}))
    }

    pub fn hello(&self, id: &Value) {
        self.call(json!({"op":"hello","window":id}));
    }

    pub fn message(&self, id: &Value, message: Value) -> Value {
        self.call(json!({"op":"message","window":id,"message":message}))
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // Reap the binary if an assertion fails before a normal Stop.
        if self.child.try_wait().unwrap().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
