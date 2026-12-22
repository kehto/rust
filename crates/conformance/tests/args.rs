//! Compare parsing and timing defaults with the web command.

use kehto_conformance::{ConformanceProfile, RunOptions, cli::parse_conformance_args};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
struct Vector<'a> {
    #[serde(borrow)]
    args: Vec<&'a str>,
    parsed: Option<Value>,
    error: Option<String>,
}

#[test]
fn web_argument_vectors_match() {
    let vectors: Vec<Vector> = serde_json::from_str(include_str!("web/args.json")).unwrap();
    for Vector {
        args,
        parsed,
        error,
    } in vectors
    {
        match parse_conformance_args(&args) {
            Ok(options) => {
                assert!(error.is_none(), "expected {error:?} for {args:?}");
                let result = match options {
                    Some(options) => json!({"help": false, "options": options}),
                    None => json!({"help": true}),
                };
                assert_eq!(Some(result), parsed, "{args:?}");
            }
            Err(actual) => assert_eq!(Some(actual.to_string()), error, "{args:?}"),
        }
    }
}

#[test]
fn optional_browser_does_not_change_native_selection_or_timing() {
    let baseline = parse_conformance_args(&["--profile", "full"])
        .unwrap()
        .unwrap();
    assert_eq!(baseline.run_options(), RunOptions::default());
    let options = parse_conformance_args(&[
        "--profile",
        "minimal",
        "--domain",
        "storage",
        "--browser",
        "--ready-timeout",
        "4000",
        "--settle",
        "60",
        "--out",
        "",
    ])
    .unwrap()
    .unwrap();
    assert!(options.browser);
    assert_eq!(options.out, None);
    assert_eq!(
        options.run_options(),
        RunOptions {
            profile: ConformanceProfile::Minimal,
            domains: vec!["storage".into()],
            ready_timeout_ms: 4000,
            settle_ms: 60,
        }
    );
}
