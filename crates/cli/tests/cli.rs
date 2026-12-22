//! Exercise the installed entry point, including status codes and the UI.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    process::{Command, Stdio},
    sync::atomic::Ordering,
    time::Duration,
};

use kehto_cli::{ConformanceCliIo, HELP_TEXT, KehtoRunner, run_kehto_cli};
use serde_json::Value;

const EXE: &str = env!("CARGO_BIN_EXE_kehto");

#[test]
fn command_dispatch_help_and_exit_status() {
    for args in [vec![], vec!["-h"], vec!["--help"], vec![""]] {
        let result = Command::new(EXE).args(args).output().unwrap();
        assert!(result.status.success());
        assert_eq!(String::from_utf8(result.stdout).unwrap().trim(), HELP_TEXT);
        assert!(result.stderr.is_empty());
    }
    for (args, exit, reason) in [
        (vec!["unknown"], 1, "unknown command"),
        (vec!["conformance", "--invalid"], 2, "Unknown option"),
        (
            vec!["conformance", "--browser"],
            2,
            "Cannot launch the browser harness",
        ),
        (
            vec!["conformance", "--ui", "--no-open"],
            2,
            "Cannot start the UI server",
        ),
    ] {
        let output = Command::new(EXE)
            .env("PATH", "")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(exit));
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8(output.stderr).unwrap().contains(reason));
    }
}

#[test]
fn native_run_works_without_a_browser_or_node() {
    let output = Command::new(EXE)
        .env("PATH", "")
        .args(["conformance", "--profile", "minimal", "--reporter", "json"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let warnings = String::from_utf8(output.stderr).unwrap();
    assert_eq!(warnings.lines().count(), 2, "{warnings}");
    for warning in warnings.lines() {
        assert!(warning.contains("FW-RUNTIME-LEGACY-GATE-001"));
        assert!(warning.contains("RuntimeAdapter.permissions"));
        assert!(warning.contains("once per runtime"));
    }
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["schema"], 1);
    assert_eq!(report["profile"], "minimal");
    assert_eq!(report["ok"], true);
    assert_eq!(report["summary"]["fail"], 0);
    assert_eq!(report["variants"].as_array().unwrap().len(), 2);
    assert_eq!(report["checks"].as_array().unwrap().len(), 214);
    assert!(
        report["checks"][0]["detail"]
            .as_str()
            .unwrap()
            .contains("--browser")
    );
}

#[test]
fn embedding_hosts_can_stop_the_ui_and_observe_write_failures() {
    let mut runner = KehtoRunner::new(EXE);
    let mut errors = Vec::new();
    let mut output = Vec::new();
    let mut io = ConformanceCliIo {
        stdout: &mut output,
        stderr: &mut errors,
    };
    runner.shutdown_flag().store(true, Ordering::Release);
    let args = ["conformance", "--ui", "--no-open"];
    assert_eq!(run_kehto_cli(&args, &mut io, &mut runner), 0);
    assert!(
        String::from_utf8(output)
            .unwrap()
            .contains("Kehto conformance UI")
    );
    let mut sink = [].as_mut_slice();
    let mut io = ConformanceCliIo {
        stdout: &mut sink,
        stderr: &mut errors,
    };
    assert_eq!(run_kehto_cli(&[], &mut io, &mut runner), 2);
    assert_eq!(run_kehto_cli(&args, &mut io, &mut runner), 2);
    assert!(String::from_utf8(errors).unwrap().contains("harness error"));
}

fn request(host: &str, method: &str, path: &str, headers: &str) -> String {
    let mut stream = TcpStream::connect(host).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    write!(stream,"{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nContent-Length: 0\r\n{headers}\r\n").unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

#[test]
#[cfg(unix)]
fn loopback_ui_serves_filtered_reports_and_stops_on_interrupt() {
    let mut child = Command::new(EXE)
        .args([
            "conformance",
            "--ui",
            "--no-open",
            "--profile",
            "minimal",
            "--domain",
            "storage",
        ])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let line = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .next()
        .unwrap()
        .unwrap();
    let url = line.strip_prefix("Kehto conformance UI: http://").unwrap();
    let (host, query) = url.split_once('/').unwrap();
    assert_eq!(query, "?profile=minimal&domain=storage");
    let page = request(host, "GET", "/", "");
    assert!(page.starts_with("HTTP/1.1 200"));
    assert!(page.contains("frame-ancestors 'none'") && page.contains("Rust native"));
    let token = page
        .split_once("nonce=\"")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    assert_eq!(token.len(), 48);
    let authenticated = format!("X-Kehto-Token: {token}\r\n");
    assert!(request(host, "POST", "/run", "").starts_with("HTTP/1.1 404"));
    assert!(
        request(host, "GET", "/", "Origin: https://unrelated.invalid\r\n")
            .starts_with("HTTP/1.1 403")
    );
    assert!(request(host, "POST", "/run?domain=--bad", &authenticated).starts_with("HTTP/1.1 400"));
    let response = request(host, "POST", &format!("/run{query}"), &authenticated);
    assert!(response.starts_with("HTTP/1.1 200"));
    assert!(response.contains("\"profile\": \"minimal\""));
    assert!(response.contains("\"ok\": true"));
    assert!(
        Command::new("kill")
            .args(["-INT", &child.id().to_string()])
            .status()
            .unwrap()
            .success()
    );
    assert!(child.wait().unwrap().success());
    assert!(TcpStream::connect(host).is_err());
}
