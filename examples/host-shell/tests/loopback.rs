//! Representative commands through the example's actual HTTP boundary.

mod support;

use serde_json::{Value, json};
use std::net::{Ipv4Addr, TcpListener};
use std::process::Command;
use support::Host;

#[test]
fn cli_help_and_argument_errors() {
    let binary = env!("CARGO_BIN_EXE_kehto-host-shell");
    let help = Command::new(binary).arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8(help.stdout).unwrap().contains("--port"));
    for args in [
        vec!["--port", "65536"],
        vec!["--host", "0.0.0.0"],
        vec!["--port"],
    ] {
        assert!(
            !Command::new(binary)
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
}

#[test]
fn occupied_port_does_not_advertise_a_session() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let result = Command::new(env!("CARGO_BIN_EXE_kehto-host-shell"))
        .arg("--port")
        .arg(port.to_string())
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
}

#[test]
fn assets_are_public_but_control_requires_an_authenticated_parent() {
    let host = Host::start(&[]);
    let authority = format!("Host: {}", host.addr);
    for (path, mime) in [
        ("/", "text/html"),
        ("/desk.css", "text/css"),
        ("/desk.js", "text/javascript"),
        ("/projection.js", "text/javascript"),
    ] {
        let (headers, body) = host.request(&format!("GET {path}"), &authority, "", 200);
        assert!(headers.contains(&format!("content-type: {mime}")));
        assert!(headers.contains("frame-src 'none'"));
        assert!(headers.contains("frame-ancestors 'none'"));
        assert!(headers.contains("referrer-policy: no-referrer"));
        assert!(!body.contains(&host.key));
        assert!(!body.is_empty());
    }
    host.request("GET /", "Host: wrong.test", "", 403);
    host.request("GET /call", &authority, "", 404);
    host.request("GET /../applet/index.html", &authority, "", 404);
    let headers = host.headers();
    let command = r#"{"op":"stop"}"#;
    for denied in [
        authority,
        headers.replace(&host.key, "wrong"),
        headers.replace(&format!("http://{}", host.addr), "null"),
        format!("{headers}\r\nOrigin: http://{}", host.addr),
    ] {
        host.request("POST /call", &denied, command, 403);
    }
    host.request(
        "POST /call",
        &headers.replace("application/json", "text/plain"),
        command,
        415,
    );
    host.request("POST /call", &headers, &" ".repeat(65_537), 413);
    host.request("POST /call", &headers, "{", 400);
    host.call_status(
        json!({"op":"open","storage":true,"palette":"pine","domains":["relay"]}),
        400,
    );
    host.stop();
}

#[test]
fn verified_document_receives_only_its_current_routes() {
    let host = Host::start(&["--port", "0"]);
    let doc = host.open(true);
    let id = &doc["window"];
    assert_eq!(doc["manifest"]["kind"], 35129);
    assert_eq!(doc["manifest"]["tags"][2], json!(["x", doc["hash"]]));
    let html = doc["srcdoc"].as_str().unwrap();
    assert!(!html.contains(&host.key));
    assert!(
        html.find("data-kehto-nip5d-injection").unwrap()
            < html.find("const { theme, storage }").unwrap()
    );
    host.hello(id);

    // Probe a granted domain before asking the optional shell for its snapshot.
    let initial = host.message(id, json!({"type":"theme.get", "id":"a"}));
    assert_eq!(initial[0]["type"], "theme.get.result");
    assert_eq!(initial[0]["id"], "a");
    assert_eq!(initial[0]["theme"]["title"], "Pine");
    let ready = json!({"type":"shell.ready"});
    let env = host.message(id, ready.clone());
    assert_eq!(env[0]["type"], "shell.init");
    assert!(
        env[0]["capabilities"]["domains"]
            .as_array()
            .unwrap()
            .contains(&json!("storage"))
    );
    assert_eq!(host.message(id, ready), json!([]));
    let changed = host.call(json!({"op":"theme","window":id,"palette":"clay"}));
    assert_eq!(changed[0]["type"], "theme.changed");
    assert_eq!(changed[0]["theme"]["title"], "Clay");
    let night = host.call(json!({"op":"theme","window":id,"palette":"ink"}));
    assert_eq!(night[0]["theme"]["title"], "Ink");

    let write = json!({"type":"storage.set","id":"write","key":"kit","value":"bottle"});
    let result = host.message(id, write);
    assert_eq!(result[0]["type"], "storage.set.result");
    assert_eq!(result[0]["id"], "write");
    assert!(result[0].get("error").is_none());
    let second = host.open(false);
    let next = &second["window"];
    assert_ne!(id, next);
    host.hello(next);
    let query = json!({"type":"storage.get","id":"read","key":"kit"});
    host.call_status(json!({"op":"message","window":id,"message":query}), 409);
    host.call_status(json!({"op":"close","window":id}), 409);
    let env = host.message(next, json!({"type":"shell.ready"}));
    assert!(
        !env[0]["capabilities"]["domains"]
            .as_array()
            .unwrap()
            .contains(&json!("storage"))
    );
    assert!(
        !host
            .message(next, query.clone())
            .to_string()
            .contains("bottle")
    );
    host.call(json!({"op":"close","window":next}));
    let restored = host.open(true);
    host.hello(&restored["window"]);
    assert_eq!(
        host.message(&restored["window"], query),
        json!([{"type":"storage.get.result","id":"read","value":"bottle"}])
    );
    host.stop();
}

#[test]
fn forged_lifecycle_cannot_acquire_a_window() {
    let host = Host::start(&["--port", "0"]);
    let id = &host.open(false)["window"];
    let command = json!({"op":"message","window":id,"message":{"type":"shell.ready"}});
    assert_eq!(host.call_status(command, 409), Value::Null);
    host.call_status(json!({"op":"hello","window":id}), 409);
    let live = &host.open(true)["window"];
    host.hello(live);
    host.call_status(json!({"op":"hello","window":live}), 409);
    host.call_status(json!({"op":"theme","window":live,"palette":"clay"}), 409);
    host.stop();
}
