use kehto_acl::{self as acl, DefaultPolicy, Identity};
use kehto_runtime::create_replay_detector;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{event, trace, verified};

#[derive(Deserialize)]
struct Trace {
    policy: DefaultPolicy,
    identities: [Identity; 2],
    masks: Vec<u32>,
    steps: Vec<Step>,
    persisted: Value,
}

#[derive(Deserialize)]
struct Step {
    operation: String,
    index: usize,
    argument: Option<u64>,
    checks: [Value; 2],
}

#[test]
fn pure_policy_transitions_and_persisted_snapshots() {
    let traces: [Trace; 2] = trace("policies");
    for case in traces {
        let mut state = acl::create_state(case.policy);
        for (index, name) in ["named", "root"].into_iter().enumerate() {
            let item = verified(name);
            let principal = Identity::new(item.d_tag(), item.artifact_hash());
            assert_eq!(case.identities[index], principal);
        }
        assert!(!case.steps.is_empty());
        for step in case.steps {
            let id = &case.identities[step.index];
            let mask = || u32::try_from(step.argument.unwrap()).unwrap();
            state = match step.operation.as_str() {
                "initial" => state,
                "grant" => acl::grant(&state, id, mask()),
                "revoke" => acl::revoke(&state, id, mask()),
                "block" => acl::block(&state, id),
                "unblock" => acl::unblock(&state, id),
                "setQuota" => acl::set_quota(&state, id, step.argument.unwrap()),
                "reload" => acl::deserialize(&acl::serialize(&state)),
                other => panic!("unexpected policy operation {other}"),
            };
            for (id, expected) in case.identities.iter().zip(step.checks) {
                let allowed = case.masks.iter().map(|&mask| acl::check(&state, id, mask));
                assert_eq!(
                    json!({
                        "allowed": allowed.collect::<Vec<_>>(),
                        "quota": acl::get_quota(&state, id),
                    }),
                    expected,
                    "{:?} policy after {} for {id:?}",
                    case.policy,
                    step.operation
                );
            }
        }
        let persisted: Value = serde_json::from_str(&acl::serialize(&state)).unwrap();
        assert_eq!(persisted, case.persisted);
        assert_eq!(acl::deserialize(&case.persisted.to_string()), state);
    }
}

#[derive(Deserialize)]
struct Reservation {
    operation: String,
    now: u64,
    result: Option<String>,
}

#[test]
fn pending_reservations_release_commit_and_expire() {
    let mut detector = create_replay_detector();
    let signed = event("named");
    let id = &signed.id;
    let event = json!(signed);
    let steps: Vec<Reservation> = trace("replay");
    assert!(!steps.is_empty());
    for step in steps {
        let now = step.now;
        let result = match step.operation.as_str() {
            "reserve" => detector.reserve(&event, now),
            "check" => detector.check(&event, now),
            "release" => {
                detector.release(id);
                Ok(())
            }
            "commit" => {
                detector.commit(id, now);
                Ok(())
            }
            "clear" => {
                detector.clear();
                Ok(())
            }
            other => panic!("unexpected replay operation {other}"),
        };
        assert_eq!(
            result.err(),
            step.result.as_deref(),
            "{} at {now}",
            step.operation
        );
    }
}
