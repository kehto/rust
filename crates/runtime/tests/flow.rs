//! FLOW is a shell-owned scheduler scoped to a single live transport.
use kehto_runtime::{
    FLOW_MAX_BYTES, FLOW_MAX_CAPACITY, FLOW_MAX_OPEN, FLOW_MAX_TICK,
    FlowCancellation::{Cancelled, Expired},
    FlowCloseReason as Reason, FlowCommand as Command,
    FlowDecision::{self, *},
    FlowInput,
    FlowPayload::{Bytes, Invalid, Overloaded},
    FlowService, FlowSpec, Runtime, ServiceDescriptor, ServiceHandler, SessionEntry, SessionToken,
    is_extension_domain,
};
use serde_json::{Value, json};
use std::sync::mpsc::{Receiver, channel};

struct Legacy;
impl ServiceHandler for Legacy {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("flow", "1")
    }
    fn handle_message(&mut self, _: &str, _: &Value, _: &mut dyn FnMut(Value)) {
        panic!("no generic dispatch")
    }
}

struct Host {
    runtime: Runtime,
    token: SessionToken,
    retired: Receiver<(SessionToken, String)>,
}

fn spec() -> FlowSpec {
    FlowSpec {
        format: "thumbnail".into(),
        ticks_per_second: 25,
        capacity: 2,
    }
}

fn entry(window: &str) -> SessionEntry {
    SessionEntry::new(window, "processor", "hash").with_domains(["flow"])
}

fn pull(start: u64, length: u64, bytes: usize) -> Command {
    Command::Pull {
        start,
        length,
        payload: Bytes(bytes),
    }
}

impl Host {
    fn new() -> Self {
        let mut runtime = Runtime::default();
        let (send, retired) = channel();
        let service =
            FlowService::new(move |token, id| send.send((token.clone(), id.into())).unwrap());
        runtime.register_service("flow", service);
        let token = runtime.register_session(entry("a"));
        Self {
            runtime,
            token,
            retired,
        }
    }

    fn apply(&mut self, id: &str, command: Command) -> FlowDecision {
        self.runtime.flow_command(&self.token, id, command)
    }

    fn open(&mut self) -> String {
        let Opened(id) = self.apply("", Command::Open(spec())) else {
            panic!("open failed")
        };
        id
    }

    fn pull(&mut self, id: &str) -> String {
        let Pulled(key) = self.apply(id, pull(2, 1, 7)) else {
            panic!("pull failed")
        };
        key
    }
}

#[test]
fn the_grant_service_and_source_are_independent_requirements() {
    let mut runtime = Runtime::default();
    let source = runtime.register_session(entry("source"));
    assert_eq!(
        runtime.flow_command(&source, "", Command::Open(spec())),
        Refused
    );
    assert!(!is_extension_domain("flow"));
    runtime.register_service("flow", Legacy);
    assert!(!runtime.has_service("flow"));
    let mut service = FlowService::new(|_, _| {});
    let fake = json!({"type":"flow.opened","flowId":"f"});
    service.handle_message("source", &fake, &mut |_| panic!("forged opening"));
    runtime.register_service("flow", service);
    assert_eq!(runtime.service_descriptor("flow").unwrap().name, "flow");
    assert!(runtime.handle_bound_message(&source, &fake).is_empty());
    assert!(runtime.send_to_eligible_napplet("source", &fake).is_none());
    for candidate in [
        SessionEntry::new("none", "p", "h"),
        entry("hidden").with_domains(["theme"]),
    ] {
        let token = runtime.register_session(candidate);
        assert_eq!(
            runtime.flow_command(&token, "", Command::Open(spec())),
            Refused
        );
    }
    assert_eq!(
        runtime.flow_command(&source, "", Command::Signal(Bytes(1))),
        Ignored
    );
    assert_eq!(
        runtime.flow_command(&source, "missing", Command::Open(spec())),
        Ignored
    );
    let id = match runtime.flow_command(&source, "", Command::Open(spec())) {
        Opened(id) => id,
        _ => panic!("authorized processor"),
    };
    assert_eq!(
        runtime.flow_command(&source, &id, Command::Open(spec())),
        Refused
    );
    let other = runtime.register_session(entry("b"));
    assert!(matches!(
        runtime.flow_command(&other, "", Command::Open(spec())),
        Opened(_)
    ));
    assert_eq!(
        runtime.flow_command(&other, &id, Command::Receive(FlowInput::Close)),
        Ignored
    );
    assert!(matches!(
        runtime.flow_command(&source, &id, pull(0, 1, 1)),
        Pulled(_)
    ));
}

#[test]
fn safe_intervals_overlap_and_settle_in_either_order() {
    let mut h = Host::new();
    for invalid in [
        FlowSpec {
            format: String::new(),
            ..spec()
        },
        FlowSpec {
            capacity: 0,
            ..spec()
        },
        FlowSpec {
            capacity: FLOW_MAX_CAPACITY + 1,
            ..spec()
        },
        FlowSpec {
            ticks_per_second: 0,
            ..spec()
        },
        FlowSpec {
            ticks_per_second: FLOW_MAX_TICK + 1,
            ..spec()
        },
    ] {
        assert_eq!(h.apply("", Command::Open(invalid)), Refused)
    }
    let flow = h.open();
    for op in [
        pull(0, 0, 1),
        pull(FLOW_MAX_TICK, 1, 1),
        pull(u64::MAX, u64::MAX, 1),
        pull(0, 1, FLOW_MAX_BYTES + 1),
        Command::Pull {
            start: 0,
            length: 1,
            payload: Invalid,
        },
        Command::Signal(Overloaded),
    ] {
        assert_eq!(h.apply(&flow, op), Refused);
    }
    let a = h.pull(&flow);
    let b = h.pull(&flow);
    assert_ne!(a, b);
    assert_eq!(h.apply(&flow, Command::Signal(Bytes(5))), Accepted);
    assert_eq!(
        h.apply(&flow, Command::Receive(FlowInput::Signal(Bytes(1)))),
        Accepted
    );
    assert_eq!(h.apply(&flow, pull(0, 1, 0)), Refused);
    assert_eq!(
        h.apply(
            &flow,
            Command::Receive(FlowInput::Result(b.clone(), Bytes(4)))
        ),
        Accepted
    );
    assert_eq!(
        h.apply(
            &flow,
            Command::Receive(FlowInput::Result(b.clone(), Invalid))
        ),
        Ignored
    );
    assert_eq!(h.apply(&flow, Command::Cancel(b, Cancelled)), Ignored);
    let Pulled(c) = h.apply(&flow, pull(FLOW_MAX_TICK - 1, 1, 0)) else {
        panic!("safe end")
    };
    assert_eq!(h.apply(&flow, Command::Pending(c.clone())), Accepted);
    assert_eq!(
        h.apply(&flow, Command::Cancel(c.clone(), Expired)),
        Accepted
    );
    assert_eq!(h.apply(&flow, Command::Pending(c.clone())), Ignored);
    assert_eq!(
        h.apply(&flow, Command::Receive(FlowInput::Error(c, String::new()))),
        Ignored
    );
    assert_eq!(
        h.apply(
            &flow,
            Command::Receive(FlowInput::Error(a, "unavailable".into()))
        ),
        Accepted
    );
    for _ in 0..512 {
        let id = h.pull(&flow);
        assert_eq!(h.apply(&flow, Command::Cancel(id, Cancelled)), Accepted);
    }
}

#[test]
fn terminal_errors_release_all_bytes_once() {
    let mut h = Host::new();
    for (input, reason) in [
        (FlowInput::Close, Reason::Closed),
        (FlowInput::Invalid, Reason::Invalid),
        (FlowInput::Signal(Overloaded), Reason::Overloaded),
        (FlowInput::Error("1".into(), String::new()), Reason::Invalid),
        (FlowInput::Result(String::new(), Bytes(1)), Reason::Invalid),
        (FlowInput::Result("1".into(), Invalid), Reason::Invalid),
        (
            FlowInput::Result("1".into(), Bytes(FLOW_MAX_BYTES + 1)),
            Reason::Overloaded,
        ),
    ] {
        let id = h.open();
        let next = h.open();
        assert_eq!(h.apply(&id, pull(0, 1, FLOW_MAX_BYTES)), Pulled("1".into()));
        assert_eq!(h.apply(&next, pull(0, 1, 1)), Refused);
        assert_eq!(h.apply(&id, Command::Receive(input)), Closed(reason));
        assert_eq!(h.apply(&id, Command::Receive(FlowInput::Close)), Ignored);
        assert!(matches!(
            h.apply(&next, pull(0, 1, FLOW_MAX_BYTES)),
            Pulled(_)
        ));
        assert_eq!(
            h.apply(&next, Command::Close(Reason::Failed)),
            Closed(Reason::Failed)
        );
    }
    h.runtime.destroy();
    assert!(h.retired.try_recv().is_err());
}

#[test]
fn revoke_reopen_and_replace_never_redirect_existing_work() {
    let mut h = Host::new();
    let first = h.open();
    h.pull(&first);
    let identity = entry("a").identity();
    h.runtime.revoke(&identity, "relay:read");
    assert!(h.retired.try_recv().is_err());
    h.runtime.block(&identity);
    assert_eq!(
        h.retired.try_recv().unwrap(),
        (h.token.clone(), first.clone())
    );
    assert_eq!(h.apply("", Command::Open(spec())), Refused);
    h.runtime.unblock(&identity);
    assert_eq!(h.apply(&first, pull(0, 1, 0)), Ignored);
    let second = h.open();
    let old = h.token;
    h.token = h.runtime.register_session(entry("a"));
    assert_eq!(h.retired.try_recv().unwrap(), (old.clone(), second.clone()));
    assert_eq!(
        h.runtime
            .flow_command(&old, &second, Command::Receive(FlowInput::Close)),
        Ignored
    );
    let third = h.open();
    h.runtime
        .register_service("flow", FlowService::new(|_, _| {}));
    assert_eq!(
        h.retired.try_recv().unwrap(),
        (h.token.clone(), third.clone())
    );
    let final_id = h.open();
    assert_ne!(third, final_id);
    assert_eq!(h.apply(&third, Command::Receive(FlowInput::Close)), Ignored);
    assert_ne!(second, final_id);
    h.runtime.unregister_service("flow");
    assert_eq!(h.apply("", Command::Open(spec())), Refused);
}

#[test]
fn active_state_is_bounded_and_each_withdrawal_survives_a_sibling_panic() {
    let mut h = Host::new();
    for _ in 0..FLOW_MAX_OPEN {
        h.open();
    }
    assert_eq!(h.apply("", Command::Open(spec())), Refused);
    h.runtime.destroy();
    assert_eq!(h.retired.try_iter().count(), FLOW_MAX_OPEN);
    let mut h = Host::new();
    let (tx, rx) = channel();
    h.runtime.register_service(
        "flow",
        FlowService::new(move |_, id| {
            if id == "1" {
                panic!("observer unavailable");
            }
            tx.send(id.to_owned()).unwrap();
        }),
    );
    h.open();
    let last = h.open();
    h.runtime.destroy();
    assert_eq!(rx.try_recv().unwrap(), last);
}

#[test]
fn the_control_budget_is_shared_by_the_registration_but_never_with_pulls() {
    let mut h = Host::new();
    let first = h.open();
    let second = h.open();
    let maximum = Command::Signal(Bytes(FLOW_MAX_BYTES));
    assert_eq!(h.apply(&first, maximum), Accepted);
    assert_eq!(
        h.apply(&first, Command::Close(Reason::Closed)),
        Closed(Reason::Closed)
    );
    assert_eq!(h.apply(&second, Command::Signal(Bytes(1))), Refused);
    assert_eq!(
        h.apply(&second, pull(1, 1, FLOW_MAX_BYTES)),
        Pulled("1".into())
    );
    let inbound = |size| Command::Receive(FlowInput::Signal(Bytes(size)));
    assert_eq!(h.apply(&second, inbound(FLOW_MAX_BYTES)), Accepted);
    let sibling = h.open();
    assert_eq!(h.apply(&sibling, inbound(1)), Closed(Reason::Overloaded));
    assert_eq!(h.apply(&second, Command::Pending("1".into())), Accepted);
    h.token = h.runtime.register_session(entry("a"));
    let new_session = h.open();
    assert_eq!(h.apply(&new_session, inbound(1)), Accepted);
    assert_eq!(h.apply(&new_session, Command::Signal(Bytes(1))), Accepted);
}

#[test]
fn format_and_error_limits_count_utf16_only_for_current_traffic() {
    use kehto_runtime::{FLOW_MAX_ERROR_UNITS, FLOW_MAX_FORMAT_UNITS};
    let mut h = Host::new();
    let mut offer = spec();
    offer.format = "😀".repeat(FLOW_MAX_FORMAT_UNITS / 2);
    let Opened(id) = h.apply("", Command::Open(offer.clone())) else {
        panic!("maximum format")
    };
    offer.format.push('x');
    assert_eq!(h.apply("", Command::Open(offer)), Refused);
    let key = h.pull(&id);
    let mut error = "😀".repeat(FLOW_MAX_ERROR_UNITS / 2);
    let failure = |key, output| Command::Receive(FlowInput::Error(key, output));
    assert_eq!(h.apply(&id, failure(key.clone(), error.clone())), Accepted);
    error.push('x');
    assert_eq!(h.apply(&id, failure(key, error.clone())), Ignored);
    let last = h.pull(&id);
    assert_eq!(
        h.apply(&id, failure(last, error)),
        Closed(Reason::Overloaded)
    );
}
