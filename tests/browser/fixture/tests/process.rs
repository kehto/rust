//! Check the exact process protocol used by the browser suite.

use kehto_shell::{WEB_APPROVAL_JS, WEB_INC_JS, WEB_PROJECTION_JS};
use serde_json::Value;
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn the_driver_recovers_from_a_bad_request_and_serves_the_packaged_modules() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kehto-browser-fixture"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input
        .write_all(
            b"{}\n{\"op\":\"script\"}\n{\"op\":\"approvalScript\"}\n{\"op\":\"incScript\"}\n",
        )
        .unwrap();
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let replies: Vec<Value> = serde_json::Deserializer::from_slice(&output.stdout)
        .into_iter()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(replies.len(), 4);
    assert!(replies[0]["error"].is_string());
    assert_eq!(replies[1]["value"], WEB_PROJECTION_JS);
    assert_eq!(replies[2]["value"], WEB_APPROVAL_JS);
    assert_eq!(replies[3]["value"], WEB_INC_JS);
}
