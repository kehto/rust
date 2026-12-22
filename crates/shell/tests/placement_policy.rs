//! Web comparisons against kehto/web cce65053. Regenerate with placement-web.mjs.
use kehto_shell::{
    DEFAULT_RUNTIME_WORKER_POLICY, RUNTIME_WORKER_POLICY_CEILINGS, RuntimeWorkerPolicy,
    RuntimeWorkerPolicyOverrides, SERVICE_ROUTES_EVICTED_WARNING_ID,
    SERVICE_WORKER_FAILED_WARNING_ID, ServicePlacement, WorkerError, relay_execution_failure,
    resolve_runtime_worker_policy,
};
use serde_json::{Value, from_str, from_value};

fn web() -> Value {
    from_str(include_str!("placement-vectors.json")).unwrap()
}

#[test]
fn web_policy_and_error_vectors() {
    let vectors = web();
    let policy = |value: &Value| from_value::<RuntimeWorkerPolicy>(value.clone()).unwrap();
    assert_eq!(DEFAULT_RUNTIME_WORKER_POLICY, policy(&vectors["defaults"]));
    assert_eq!(RUNTIME_WORKER_POLICY_CEILINGS, policy(&vectors["ceilings"]));
    assert_eq!(SERVICE_ROUTES_EVICTED_WARNING_ID, vectors["routesEvicted"]);
    assert_eq!(SERVICE_WORKER_FAILED_WARNING_ID, vectors["workerFailed"]);
    for row in vectors["policies"].as_array().unwrap() {
        let options: RuntimeWorkerPolicyOverrides = from_value(row["input"].clone()).unwrap();
        let resolved = resolve_runtime_worker_policy(options);
        assert_eq!(resolved, policy(&row["output"]));
        assert_eq!(resolve_runtime_worker_policy(resolved), resolved);
    }
    for row in vectors["failures"].as_array().unwrap() {
        let outcome = relay_execution_failure(&row["input"], row["reason"].as_str().unwrap());
        assert_eq!(outcome.unwrap_or_default(), row["output"]);
    }
}

#[test]
fn nonfinite_overrides_keep_the_default() {
    let options = RuntimeWorkerPolicyOverrides {
        activity_interval_ms: Some(f64::NAN),
        service_plan_timeout_ms: Some(f64::NEG_INFINITY),
        max_pending_service_requests: Some(f64::INFINITY),
        ..Default::default()
    };
    assert_eq!(
        resolve_runtime_worker_policy(options),
        RuntimeWorkerPolicy::default()
    );
}

#[test]
fn service_placement_rejects_unknown_locations() {
    assert_eq!(
        ServicePlacement::try_from("worker"),
        Ok(ServicePlacement::Worker)
    );
    assert_eq!(
        ServicePlacement::try_from("runtime"),
        Ok(ServicePlacement::Runtime)
    );
    assert_eq!(
        ServicePlacement::try_from("elsewhere"),
        Err(WorkerError::InvalidPlacement("elsewhere".into()))
    );
    assert!(from_str::<ServicePlacement>(r#""elsewhere""#).is_err());
}
