//! Differential traces captured by scripts/transfers.mjs against kehto/web.

use kehto_mocks::{
    MockOptions, MockService, create_mock_nap_environment, create_mock_nzb_service,
    create_mock_pow_service, create_mock_soulseek_service, create_mock_torrent_service,
    create_mock_value_service, decode_base64, find_mock_domain, leading_zero_bits,
};
use kehto_runtime::ServiceHandler;
use serde_json::{Value, json};

fn execute(command: &str, args: &Value, service: &mut MockService) -> Value {
    let string = |i: usize| args[i].as_str().expect("string argument");
    let steps = || args[0].as_u64().expect("step count");
    match command {
        "send" => return json!(service.dispatch(string(0), &args[1])),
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

fn replay(mut service: MockService, steps: &[Value], case: usize) {
    let domain = service.descriptor().name;
    for (index, step) in steps.iter().enumerate() {
        let command = step["command"].as_str().unwrap();
        let args = &step["args"];
        let start = service.mock.sent().len();
        let returned = execute(command, args, &mut service);
        let sent = service.mock.sent();
        let trace = format!("{domain} #{case} step {index} {command} {args}");
        assert_eq!(
            json!(&sent[start.min(sent.len())..]),
            step["sent"],
            "{trace}"
        );
        if command == "send" {
            let local = step["sent"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|row| row["windowId"] == args[0])
                .map(|row| &row["message"])
                .collect::<Vec<_>>();
            assert_eq!(returned, json!(local), "standalone sender {trace}");
        } else {
            assert_eq!(returned, step["returned"], "{trace}");
        }
    }
}

#[test]
fn web_traces_match_at_each_request_tick_and_control() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("web/transfers.json")).unwrap();
    for (i, case) in cases.iter().enumerate() {
        let domain = case["domain"].as_str().unwrap();
        let steps = case["steps"].as_array().unwrap();
        let options = MockOptions::default()
            .with_domains([domain])
            .with_override(domain, case["options"].clone());
        let create = match domain {
            "torrent" => create_mock_torrent_service,
            "nzb" => create_mock_nzb_service,
            "soulseek" => create_mock_soulseek_service,
            "pow" => create_mock_pow_service,
            "value" => create_mock_value_service,
            _ => panic!("unknown fixture domain {domain}"),
        };
        replay(create(options.clone()), steps, i);
        let environment = create_mock_nap_environment(options);
        replay(environment.get(domain).unwrap().clone(), steps, i);
    }
}

#[test]
fn web_traces_exercise_each_advertised_request_and_push() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("web/transfers.json")).unwrap();
    for domain in ["torrent", "nzb", "soulseek", "pow", "value"] {
        let entry = find_mock_domain(domain).unwrap();
        let steps = cases
            .iter()
            .filter(|case| case["domain"] == domain)
            .flat_map(|case| case["steps"].as_array().unwrap())
            .collect::<Vec<_>>();
        for route in &entry.routes {
            assert!(
                steps
                    .iter()
                    .any(|step| step["command"] == "send" && step["args"][1]["type"] == *route),
                "{route}"
            );
        }
        for push in &entry.pushes {
            assert!(
                steps
                    .iter()
                    .flat_map(|s| s["sent"].as_array().unwrap())
                    .any(|e| e["message"]["type"] == *push),
                "{push}"
            );
        }
    }
}

#[test]
fn revoking_pow_clears_queued_replies_for_that_window_only() {
    let mut mock = create_mock_pow_service(
        MockOptions::default().with_override("pow", json!({"latencyMs":10})),
    );
    let queue = json!({"type":"pow.queue","id":"queue"});
    mock.dispatch("a", &queue);
    mock.dispatch("b", &queue);
    mock.on_permission_revoked("a");
    let sent = mock.mock.advance_by(10);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].window_id, "b");
    assert_eq!(sent[0].message["jobs"], json!([]));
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
