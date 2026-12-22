//! Differential traces captured by scripts/transfers.mjs against kehto/web.

use kehto_mocks::{
    MockOptions, MockService, create_mock_nap_environment, create_mock_pow_service,
    create_mock_value_service, decode_base64, leading_zero_bits,
};
use kehto_runtime::ServiceHandler;
use serde_json::{Value, json};

fn execute(command: &str, args: &Value, service: &mut MockService) -> Value {
    let string = |i: usize| args[i].as_str().expect("string argument");
    let steps = || args[0].as_u64().expect("step count");
    match command {
        "send" => {
            service.dispatch(string(0), &args[1]);
        }
        "advanceBy" => {
            service.mock.advance_by(steps());
        }
        "advance" => {
            let completed = service.advance(steps() as u32);
            if service.descriptor().name == "pow" {
                return json!(completed);
            }
        }
        "approveNext" => service.approve_next(args[0] == true),
        "setAccountState" => assert!(service.set_account_state(string(0))),
        "setReadAuthorization" => service.set_read_authorization(args[0] == true),
        "settle" => return json!(service.settle(args[0].as_str())),
        "failTransfer" => return json!(service.fail_transfer(string(0), args[1].as_str())),
        "onWindowDestroyed" => service.on_window_destroyed(string(0)),
        "onCapabilityRevoked" => service.on_capability_revoked(string(0), args[1].as_str()),
        "reset" => service.mock.reset(),
        "snapshot" => {
            let state = service.mock.state();
            let mut selected = json!({});
            for key in args.as_array().unwrap().iter().filter_map(Value::as_str) {
                selected[key] = state[key].clone();
            }
            return selected;
        }
        _ => panic!("unknown fixture command {command}"),
    }
    Value::Null
}

#[test]
fn web_traces_match_at_each_request_tick_and_control() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("web/transfers.json")).unwrap();
    for (i, case) in cases.into_iter().enumerate() {
        let domain = case["domain"].as_str().unwrap();
        let options = MockOptions::default()
            .with_domains([domain])
            .with_override(domain, case["options"].clone());
        let environment = create_mock_nap_environment(options);
        let mut service = environment.get(domain).unwrap().clone();
        for (index, step) in case["steps"].as_array().unwrap().iter().enumerate() {
            let command = step["command"].as_str().unwrap();
            let args = &step["args"];
            let start = service.mock.sent().len();
            let returned = execute(command, args, &mut service);
            let sent = service.mock.sent();
            let trace = format!("{domain} #{i} step {index} {command} {args}");
            assert_eq!(
                json!(&sent[start.min(sent.len())..]),
                step["sent"],
                "{trace}"
            );
            assert_eq!(returned, step["returned"], "{trace}");
        }
    }
}

#[test]
fn control_methods_leave_other_domains_untouched() {
    let pow = create_mock_pow_service(MockOptions::default());
    let before = pow.mock.state();
    pow.approve_next(true);
    pow.set_read_authorization(true);
    assert!(!pow.set_account_state("online"));
    assert!(!pow.fail_transfer("value-1", None));
    assert!(pow.settle(None).is_empty());
    assert_eq!(pow.mock.state(), before);
    let value = create_mock_value_service(MockOptions::default());
    assert!(value.advance(1).is_empty());
}

#[test]
fn public_transfer_helpers_handle_short_invalid_and_zero_inputs() {
    assert_eq!(leading_zero_bits("000007ab"), 21);
    assert_eq!(leading_zero_bits("0000"), 16);
    assert_eq!(leading_zero_bits("0x"), 4);
    assert_eq!(decode_base64("aGVsbG8=").unwrap(), b"hello");
    assert_eq!(decode_base64("bad$"), None);
}
