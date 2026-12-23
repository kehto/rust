//! FLOW grants are checked at the processor boundary. Payloads stay local.
use kehto_runtime::{
    ApprovalAnswer, FlowCommand, FlowDecision, FlowInput, FlowPayload, FlowService, FlowSpec,
    PermissionAdapter, PermissionAdmissionRequest, PermissionLifetime, RelayHandler, RelayOptions,
    RelaySigner, Runtime, RuntimeAdapter, RuntimePermissions, ServiceDescriptor, ServiceHandler,
    SessionEntry,
};
use serde_json::{Value, json};
use std::sync::mpsc::{Sender, channel};

struct Probe(Sender<&'static str>);

impl RelaySigner for Probe {
    fn sign_event(&mut self, _: &str, _: &Value) -> Result<Value, String> {
        self.0.send("sign").unwrap();
        Err("unavailable".into())
    }
}

impl ServiceHandler for Probe {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("probe", "1")
    }

    fn handle_message(&mut self, _: &str, _: &Value, _: &mut dyn FnMut(Value)) {
        self.0.send("network").unwrap();
    }
}

fn offer() -> FlowCommand {
    FlowCommand::Open(FlowSpec {
        format: "https://unavailable.invalid/format".into(),
        ticks_per_second: 60,
        capacity: 1,
    })
}

#[test]
fn nested_requests_remain_data_even_with_separate_relay_and_resource_grants() {
    let (record, events) = channel();
    let signer = Probe(record.clone());
    let mut runtime = Runtime::new(RuntimeAdapter {
        relay: RelayHandler::new(RelayOptions {
            signer: Some(Box::new(signer)),
            ..Default::default()
        }),
        ..Default::default()
    });
    runtime.register_service("flow", FlowService::new(|_, _| {}));
    for name in ["relay", "resource", "identity"] {
        runtime.register_service(name, Probe(record.clone()));
    }
    let source = SessionEntry::new("view", "thumbnail", "hash")
        .with_domains(["flow", "relay", "resource", "identity"]);
    let token = runtime.register_session(source);
    let FlowDecision::Opened(id) = runtime.flow_command(&token, "", offer()) else {
        panic!("bound opening")
    };
    let payload = json!({
        "type":"relay.publish", "event":{"type":"signer.signEvent","kind":1},
        "fetch":{"type":"resource.bytes","url":"https://unavailable.invalid"}
    });
    let inspected = FlowPayload::Bytes(serde_json::to_vec(&payload).unwrap().len());
    let input = FlowCommand::Pull {
        start: 0,
        length: 1,
        payload: inspected,
    };
    let FlowDecision::Pulled(key) = runtime.flow_command(&token, &id, input) else {
        panic!("accepted interval")
    };
    let signal = json!({"type":"flow.signal","flowId":id,"payload":payload});
    let result = json!({"type":"flow.pull.result","flowId":id,"id":key,"payload":payload});
    for envelope in [signal, result] {
        assert!(runtime.handle_bound_message(&token, &envelope).is_empty());
    }
    for message in [
        FlowInput::Signal(inspected),
        FlowInput::Result(key, inspected),
    ] {
        assert_eq!(
            runtime.flow_command(&token, &id, FlowCommand::Receive(message)),
            FlowDecision::Accepted
        );
    }
    assert!(runtime.drain_deliveries().is_empty());
    assert!(events.try_recv().is_err());
}

#[test]
fn an_interface_withdrawal_cancels_pending_work_before_reentry() {
    let (notice, withdrawn) = channel();
    let (asks, prompts) = channel();
    let permissions = RuntimePermissions::new(PermissionAdapter {
        prompt: Some(Box::new(move |_| {
            asks.send(()).unwrap();
            ApprovalAnswer::Allow(PermissionLifetime::Session)
        })),
        ..Default::default()
    })
    .unwrap();
    let mut runtime = Runtime::new(RuntimeAdapter {
        permissions: Some(permissions),
        ..Default::default()
    });
    runtime.register_service(
        "flow",
        FlowService::new(move |token, id| {
            notice.send((token.clone(), id.to_owned())).unwrap();
        }),
    );
    let source = SessionEntry::new("processor", "thumbnail", "b".repeat(64))
        .with_domains(["flow"])
        .with_manifest_key(format!("nip5d:35129:{}:thumbnail", "c".repeat(64)));
    let proof = runtime
        .prepare_admission_for(
            &source.window_id,
            &source.identity(),
            source.permission_principal.clone().unwrap(),
            &PermissionAdmissionRequest {
                available: vec!["flow".into()],
                required: vec!["flow".into()],
                ..Default::default()
            },
        )
        .unwrap();
    let token = runtime.register_admitted_session(source, &proof).unwrap();
    let FlowDecision::Opened(id) = runtime.flow_command(&token, "", offer()) else {
        panic!("allowed registration")
    };
    let interval = FlowCommand::Pull {
        start: 0,
        length: 1,
        payload: FlowPayload::Bytes(0),
    };
    assert!(matches!(
        runtime.flow_command(&token, &id, interval),
        FlowDecision::Pulled(_)
    ));
    assert_eq!(prompts.try_iter().count(), 1);
    let changed = runtime.with_permissions(|permissions| {
        let grant = permissions.grants()[0].id.clone();
        permissions.revoke(&grant)
    });
    assert_eq!(changed, Some(true));
    assert_eq!(withdrawn.try_recv().unwrap(), (token.clone(), id.clone()));
    assert_eq!(
        runtime.flow_command(&token, &id, FlowCommand::Signal(FlowPayload::Bytes(1))),
        FlowDecision::Refused
    );
    assert_eq!(
        runtime.flow_command(&token, "", offer()),
        FlowDecision::Refused
    );
    assert!(prompts.try_recv().is_err());
    runtime.destroy();
    assert!(withdrawn.try_recv().is_err());
}

#[test]
fn the_reserved_name_warns_once_and_never_replaces_the_scheduler() {
    let (sink, warnings) = channel();
    let (probe, _) = channel();
    let mut runtime = Runtime::new(RuntimeAdapter {
        on_warning: Some(Box::new(move |line| sink.send(line.to_owned()).unwrap())),
        ..Default::default()
    });
    runtime.register_service("flow", FlowService::new(|_, _| {}));
    for _ in 0..2 {
        runtime.register_service("flow", Probe(probe.clone()));
    }
    assert_eq!(runtime.service_descriptor("flow").unwrap().name, "flow");
    assert_eq!(
        warnings
            .try_iter()
            .filter(|line| line.contains("KEHTO_FLOW_RESERVED"))
            .count(),
        1
    );
}

#[test]
fn unavailable_policy_refuses_work_without_preventing_exact_cleanup() {
    use kehto_runtime::{FlowCloseReason, PermissionRuleAction};
    let permissions = RuntimePermissions::new(PermissionAdapter {
        default_decision: Some(Box::new(|_, _| PermissionRuleAction::Allow)),
        ..Default::default()
    })
    .unwrap();
    let mut runtime = Runtime::new(RuntimeAdapter {
        permissions: Some(permissions),
        ..Default::default()
    });
    let (notice, withdrawn) = channel();
    runtime.register_service(
        "flow",
        FlowService::new(move |_, _| notice.send(()).unwrap()),
    );
    let entry = SessionEntry::new("tab", "processor", "b".repeat(64))
        .with_domains(["flow"])
        .with_manifest_key(format!("nip5d:35129:{}:processor", "c".repeat(64)));
    let token = runtime.register_session(entry);
    let FlowDecision::Opened(id) = runtime.flow_command(&token, "", offer()) else {
        panic!("admitted")
    };
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        runtime.with_permissions(|_| panic!("policy update failed"));
    }));
    assert!(failed.is_err());
    assert_eq!(
        runtime.flow_command(&token, "", offer()),
        FlowDecision::Refused
    );
    let reason = FlowCloseReason::Failed;
    assert_eq!(
        runtime.flow_command(&token, &id, FlowCommand::Close(reason)),
        FlowDecision::Closed(reason)
    );
    runtime.destroy();
    assert!(withdrawn.try_recv().is_err());
}
