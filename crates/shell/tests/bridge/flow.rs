use super::support::artifact;
use kehto_shell::{
    FlowCommand, FlowDecision, FlowInput, FlowPayload, FlowRuntime, FlowService, FlowSpec, Runtime,
    create_shell_bridge, start_runtime_worker,
};
use serde_json::json;

fn open() -> FlowCommand {
    FlowCommand::Open(FlowSpec {
        format: "thumbnail".into(),
        ticks_per_second: 25,
        capacity: 1,
    })
}

fn exercise(runtime: impl FlowRuntime) {
    let mut shell = create_shell_bridge(runtime);
    let doc = artifact("empty");
    let frame = shell.prepare_napplet("a", &doc, ["flow", "shell"]).unwrap();
    assert_eq!(frame.environment.services, ["flow"]);
    let id = frame.frame_id;
    assert_eq!(shell.flow_command(id, "", open()), FlowDecision::Refused);
    assert!(shell.accept_hello(id));
    let FlowDecision::Opened(flow) = shell.flow_command(id, "", open()) else {
        panic!("bound opening")
    };
    let other = shell
        .prepare_napplet("b", &doc, ["shell"])
        .unwrap()
        .frame_id;
    assert!(shell.accept_hello(other));
    assert_eq!(shell.flow_command(other, "", open()), FlowDecision::Refused);
    let pull = FlowCommand::Pull {
        start: 0,
        length: 1,
        payload: FlowPayload::Bytes(4),
    };
    let FlowDecision::Pulled(key) = shell.flow_command(id, &flow, pull.clone()) else {
        panic!("bound pull")
    };
    let spoof = json!({"type":"flow.pull.result", "flowId":flow,"id":key,"payload":null});
    assert!(shell.handle_message(id, &spoof).is_empty());
    assert_eq!(shell.flow_command(id, &flow, pull), FlowDecision::Refused);
    let answer = FlowCommand::Receive(FlowInput::Result(key, FlowPayload::Bytes(4)));
    assert_eq!(
        shell.flow_command(other, &flow, answer.clone()),
        FlowDecision::Refused
    );
    assert_eq!(
        shell.flow_command(id, &flow, answer.clone()),
        FlowDecision::Accepted
    );
    assert!(shell.close_frame(id));
    let next = shell.prepare_napplet("a", &doc, ["flow"]).unwrap().frame_id;
    assert!(shell.accept_hello(next));
    assert_eq!(
        shell.flow_command(id, &flow, answer.clone()),
        FlowDecision::Ignored
    );
    assert_eq!(
        shell.flow_command(next, &flow, answer),
        FlowDecision::Ignored
    );
}

fn runtime() -> Runtime {
    let mut runtime = Runtime::default();
    runtime.register_service("flow", FlowService::new(|_, _| {}));
    runtime
}

#[test]
fn the_same_registration_checks_apply_to_local_and_worker_schedulers() {
    exercise(runtime());
    exercise(start_runtime_worker(runtime(), Default::default()).unwrap());
}

#[test]
fn removing_the_provider_retires_the_frame_before_any_more_work() {
    let mut shell = create_shell_bridge(runtime());
    let doc = artifact("empty");
    let id = shell.prepare_napplet("a", &doc, ["flow"]).unwrap().frame_id;
    assert!(shell.accept_hello(id));
    assert!(matches!(
        shell.flow_command(id, "", open()),
        FlowDecision::Opened(_)
    ));
    shell.runtime_mut().unregister_service("flow");
    assert_eq!(shell.flow_command(id, "", open()), FlowDecision::Refused);
    assert!(!shell.is_bound(id));
    let frame = shell.prepare_napplet("a", &doc, ["flow"]).unwrap();
    assert!(!frame.environment.capabilities.supports("flow"));
}

#[test]
fn dynamic_availability_overrides_the_prepared_document_on_each_interval() {
    use kehto_shell::{CapabilityHooks, ShellBridge, ShellBridgeOptions};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let active = Arc::new(AtomicBool::new(true));
    let live = active.clone();
    let hooks = CapabilityHooks {
        is_available: Some(Box::new(move |name| {
            name != "flow" || live.load(Ordering::Acquire)
        })),
        ..Default::default()
    };
    let mut shell = ShellBridge::with_options(
        runtime(),
        ShellBridgeOptions {
            capabilities: hooks,
            ..Default::default()
        },
    );
    let frame = shell
        .prepare_napplet("a", &artifact("empty"), ["flow"])
        .unwrap()
        .frame_id;
    assert!(shell.accept_hello(frame));
    let FlowDecision::Opened(id) = shell.flow_command(frame, "", open()) else {
        panic!("bound opening")
    };
    active.store(false, Ordering::Release);
    let pull = FlowCommand::Pull {
        start: 0,
        length: 1,
        payload: FlowPayload::Bytes(4),
    };
    assert_eq!(shell.flow_command(frame, &id, pull), FlowDecision::Refused);
    assert!(!shell.is_live(frame));
}
