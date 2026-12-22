//! Replay traces from `node crates/runtime/tests/permissions-web.mjs <built-kehto-web>`.

use kehto_rate_limit::{create_rate_limiter, default_prompt_rate_limit_config};
use kehto_runtime::{
    AdmissionProgress, ApprovalAnswer, PermissionAdapter, PermissionAdmissionRequest,
    PermissionPersistence, PermissionPrincipal, PermissionRuleAction, PermissionStorageFailure,
    RuntimePermissions,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Vector {
    name: String,
    principal: PermissionPrincipal,
    request: Value,
    answers: Vec<ApprovalAnswer>,
    durable: bool,
    max_grants: Option<usize>,
    block_prompt: bool,
    auto_theme: bool,
    expected: Value,
}

#[derive(Default)]
struct Memory(Option<String>);

impl PermissionPersistence for Memory {
    fn load(&mut self) -> Result<Option<String>, PermissionStorageFailure> {
        Ok(self.0.clone())
    }

    fn persist(&mut self, serialized: &str) -> Result<(), PermissionStorageFailure> {
        self.0 = Some(serialized.to_owned());
        Ok(())
    }
}

fn admission_request(request: &Value) -> PermissionAdmissionRequest {
    PermissionAdmissionRequest {
        available: serde_json::from_value(request["available"].clone()).unwrap(),
        required: serde_json::from_value(request["required"].clone()).unwrap(),
        optional: serde_json::from_value(request["optional"].clone()).unwrap(),
        launch_requirements: serde_json::from_value(request["launchRequirements"].clone()).unwrap(),
    }
}

#[test]
fn web_admission_results_prompts_and_grants_match() {
    let cases: Vec<Vector> = serde_json::from_str(include_str!("permissions-web.json")).unwrap();
    assert_eq!(cases.len(), 16);
    for case in cases {
        // An explicitly absent user interface has no deferred counterpart.
        check_admission(&case, false);
        if !case.answers.is_empty() {
            check_admission(&case, true);
        }
    }
}

fn check_admission(case: &Vector, deferred: bool) {
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let mut adapter = PermissionAdapter::default();
    adapter.policy.max_grants = case.max_grants;
    if case.durable {
        adapter.persistence = Some(Box::new(Memory::default()));
    }
    if case.block_prompt {
        let mut budget = default_prompt_rate_limit_config();
        budget.capacity = 0.0;
        adapter.prompt_rate_limiter = Some(Box::new(create_rate_limiter(budget).unwrap()));
    }
    if case.auto_theme {
        adapter.default_decision = Some(Box::new(|_, scopes| {
            if scopes.iter().all(|scope| scope.domain == "theme") {
                PermissionRuleAction::Allow
            } else {
                PermissionRuleAction::Ask
            }
        }));
    }
    if !deferred && !case.answers.is_empty() {
        let traces = prompts.clone();
        let mut answers = case.answers.clone().into_iter();
        adapter.prompt = Some(Box::new(move |prompt| {
            traces.lock().unwrap().push(json!({
                "missing":prompt.missing, "allowLifetimes":prompt.allow_lifetimes,
            }));
            answers.next().unwrap()
        }));
    }
    let mut permissions = RuntimePermissions::new(adapter).unwrap();
    permissions
        .register("window", case.principal.clone(), &"a".repeat(64))
        .unwrap();
    let request = admission_request(&case.request);
    let admission = if deferred {
        let mut answers = case.answers.iter().copied();
        let mut progress = permissions.begin_admission("window", &request);
        loop {
            match progress {
                AdmissionProgress::Prompt { ticket, prompt } => {
                    prompts.lock().unwrap().push(json!({
                        "missing":prompt.missing, "allowLifetimes":prompt.allow_lifetimes,
                    }));
                    progress = permissions.answer_admission(ticket, answers.next().unwrap());
                }
                AdmissionProgress::Waiting(_) => panic!("a single launch has no rival"),
                AdmissionProgress::Complete(result) => break result,
            }
        }
    } else {
        permissions.admit("window", &request)
    };
    let current = permissions.is_admission_current("window", &admission);
    let grants = permissions
        .grants()
        .iter()
        .map(|grant| {
            json!({
                "permission":grant.permission, "effect":grant.effect, "lifetime":grant.lifetime,
            })
        })
        .collect::<Vec<_>>();
    if let Some(first) = permissions.grants().first() {
        assert!(permissions.revoke(&first.id.clone()));
    }
    let actual = json!({
        "admission":admission, "current":current, "grants":grants,
        "prompts":*prompts.lock().unwrap(),
        "afterRevoke":permissions.is_admission_current("window", &admission),
    });
    assert_eq!(
        actual, case.expected,
        "{} (deferred = {deferred})",
        case.name
    );
}
