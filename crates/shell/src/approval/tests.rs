use super::*;
use crate::OriginIdentity;
use kehto_runtime::{
    ApprovalAnswer::{Allow, Cancel, Deny},
    ApprovalFailure::{Cancelled, Denied, Unavailable},
    PermissionAdapter, PermissionCategory,
    PermissionLifetime::{Once, Persistent, Session},
    PermissionPersistence, PermissionRules, PermissionScope, PermissionStorageFailure,
};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use BrowserApprovalCommand::*;
use BrowserApprovalError::*;

#[derive(Default)]
struct Memory {
    offline: Arc<AtomicBool>,
    records: Option<String>,
}

impl PermissionPersistence for Memory {
    fn load(&mut self) -> Result<Option<String>, PermissionStorageFailure> {
        Ok(self.records.clone())
    }

    fn persist(&mut self, data: &str) -> Result<(), PermissionStorageFailure> {
        if self.offline.load(Ordering::SeqCst) {
            return Err(PermissionStorageFailure::SaveFailed);
        }
        self.records = Some(data.to_owned());
        Ok(())
    }
}

fn host(
    rules: Option<BrowserApprovalRules>,
    store: Memory,
) -> (BrowserApprovalUi, RuntimePermissions) {
    let event = serde_json::from_str(include_str!("../../tests/fixtures/theme.json")).unwrap();
    let artifact =
        kehto_nip::verify_artifact(&event, include_bytes!("../../tests/fixtures/artifact.html"))
            .unwrap();
    let source = OriginIdentity::from(&artifact);
    let ui = create_browser_approval_ui(BrowserApprovalUiOptions { rules });
    let mut live = RuntimePermissions::new(PermissionAdapter {
        default_decision: ui.default_decision(),
        persistence: Some(Box::new(store)),
        ..Default::default()
    })
    .unwrap();
    live.register("desk", source.principal(), &source.aggregate_hash)
        .unwrap();
    (ui, live)
}

fn theme() -> PermissionRequirement {
    PermissionRequirement::interface("theme")
}

fn request(
    live: &mut RuntimePermissions,
    items: &[PermissionRequirement],
) -> (ApprovalTicket, ApprovalPrompt, BrowserApprovalReply) {
    let ticket = live.begin_approval("desk", "theme.get", items).unwrap();
    let ApprovalProgress::Prompt(prompt) = live.poll_approval(&ticket).unwrap() else {
        panic!("host expected an uncovered scope");
    };
    let reply = BrowserApprovalReply {
        request_id: prompt.request.request_id.clone(),
        answer: Allow(Session),
        as_rule: false,
    };
    (ticket, prompt, reply)
}

#[test]
fn only_a_current_ticket_can_apply_the_unchanged_native_request() {
    let (mut ui, mut live) = host(None, Memory::default());
    let (ticket, prompt, mut reply) = request(&mut live, &[theme()]);
    let view = json!(BrowserApprovalPrompt::from(&prompt));
    assert_eq!(view["request"]["requestId"], reply.request_id);
    assert_eq!(
        view["allowLifetimes"],
        json!(["once", "session", "persistent"])
    );
    assert_eq!(view["missing"], json!([theme()]));
    assert!(view.get("signal").is_none());
    assert_eq!(reply.answer_for(&prompt), Ok(Allow(Session)));
    let mut injected = json!({"requestId":reply.request_id,"answer":{"effect":"deny","lifetime":"once"},"asRule":false});
    let valid: BrowserApprovalReply = serde_json::from_value(injected.clone()).unwrap();
    assert_eq!(valid.answer_for(&prompt), Ok(Deny(Once)));
    injected["missing"] = json!([]);
    assert!(serde_json::from_value::<BrowserApprovalReply>(injected).is_err());
    reply.request_id = "another-ticket".into();
    assert_eq!(
        ui.answer_approval(&mut live, &ticket, &reply).unwrap_err(),
        Cancelled
    );
    reply.request_id = prompt.request.request_id.clone();
    reply.answer = Deny(Persistent);
    assert_eq!(reply.answer_for(&prompt), Err(Unavailable));
    reply.as_rule = true;
    reply.answer = Allow(Session);
    assert_eq!(reply.answer_for(&prompt), Err(Unavailable));
    assert_eq!(
        ui.answer_approval(&mut live, &ticket, &reply).unwrap_err(),
        Unavailable
    );
    reply.answer = Allow(Persistent);
    assert_eq!(
        ui.answer_approval(&mut live, &ticket, &reply).unwrap_err(),
        Unavailable
    );
    reply.as_rule = false;
    reply.answer = Allow(Once);
    assert!(
        !ui.answer_approval(&mut live, &ticket, &reply)
            .unwrap()
            .aborted()
    );
    assert_eq!(
        ui.answer_approval(&mut live, &ticket, &reply).unwrap_err(),
        Cancelled
    );
    assert!(live.grants().is_empty());
}

#[test]
fn waiting_retired_and_dismissed_prompts_never_grant() {
    let (mut ui, mut live) = host(None, Memory::default());
    let (ticket, _, mut reply) = request(&mut live, &[theme()]);
    let next = live
        .begin_approval("desk", "theme.get", &[theme()])
        .unwrap();
    assert_eq!(
        ui.answer_approval(&mut live, &next, &reply).unwrap_err(),
        Cancelled
    );
    reply.answer = Cancel;
    assert_eq!(
        ui.answer_approval(&mut live, &ticket, &reply).unwrap_err(),
        Cancelled
    );
    let ApprovalProgress::Prompt(prompt) = live.poll_approval(&next).unwrap() else {
        panic!("waiting request lost")
    };
    live.retire("desk");
    assert_eq!(reply.answer_for(&prompt), Err(Cancelled));
    assert_eq!(
        ui.answer_approval(&mut live, &next, &reply).unwrap_err(),
        Cancelled
    );
    assert!(live.grants().is_empty());
}

#[test]
fn stale_group_edits_are_atomic_and_undurable_revocations_stay_effective() {
    let store = Memory::default();
    let fail = store.offline.clone();
    let (mut ui, mut live) = host(None, store);
    let old = ui.manage(&mut live, Refresh);
    let (ticket, _, mut reply) = request(
        &mut live,
        &[theme(), PermissionRequirement::interface("storage")],
    );
    reply.answer = Allow(Persistent);
    let signal = ui.answer_approval(&mut live, &ticket, &reply).unwrap();
    let mut state = ui.manage(
        &mut live,
        Clear {
            revision: old.revision,
        },
    );
    assert_eq!(state.error, Some(Stale));
    assert_eq!(state.grants.len(), 2);
    let id = state.grants[0].id.clone();
    for ids in [
        vec![],
        vec![id.clone(), id.clone()],
        vec![id.clone(), "missing".into()],
    ] {
        state = ui.manage(
            &mut live,
            Revoke {
                revision: state.revision,
                ids,
            },
        );
        assert_eq!(state.error, Some(Stale));
        assert_eq!(state.grants.len(), 2);
        assert!(state.revoked.is_empty());
    }
    fail.store(true, Ordering::SeqCst);
    state = ui.manage(
        &mut live,
        Revoke {
            revision: state.revision,
            ids: vec![id],
        },
    );
    assert!(signal.aborted());
    assert_eq!(state.error, Some(SaveFailed));
    assert!(!state.revoked[0].durable);
    assert_eq!(state.grants.len(), 1);
    state = ui.manage(
        &mut live,
        Clear {
            revision: state.revision,
        },
    );
    assert_eq!(state.error, Some(SaveFailed));
    assert!(state.grants.is_empty() && !state.available);
    state = ui.manage(
        &mut live,
        Retry {
            revision: state.revision,
        },
    );
    assert_eq!(state.error, Some(SaveFailed));
    fail.store(false, Ordering::SeqCst);
    state = ui.manage(
        &mut live,
        Retry {
            revision: state.revision,
        },
    );
    assert!(state.available && state.grants.is_empty());
    assert!(state.error.is_none());
}

#[test]
fn scope_of_remembered_rules_is_derived_from_the_native_prompt() {
    let (mut ui, mut live) = host(Some(Default::default()), Memory::default());
    let (ticket, _, mut reply) = request(
        &mut live,
        &[theme(), PermissionRequirement::interface("storage")],
    );
    reply.as_rule = true;
    assert_eq!(
        ui.answer_approval(&mut live, &ticket, &reply).unwrap_err(),
        Unavailable
    );
    ticket.cancel();
    let (ticket, prompt, mut reply) = request(&mut live, &[theme()]);
    // Neither an empty snapshot nor a cross-domain one has a rule target.
    let mut empty = prompt.clone();
    empty.missing.clear();
    assert!(
        ui.rules
            .as_ref()
            .unwrap()
            .proposal(&empty, PermissionRuleAction::Allow)
            .is_none()
    );
    let principal = &prompt.request.principal;
    let subject = kehto_runtime::permission_rule_subject(principal);
    reply.as_rule = true;
    assert!(
        !ui.answer_approval(&mut live, &ticket, &reply)
            .unwrap()
            .aborted()
    );
    let state = ui.manage(&mut live, Refresh);
    assert!(state.rules_changed);
    assert_eq!(
        json!(state.rules)["napplets"][&subject]["domains"]["theme"],
        "allow"
    );
    let state = ui.manage(
        &mut live,
        Clear {
            revision: state.revision,
        },
    );
    assert!(state.grants.is_empty());
    live.authorize("desk", "theme.get", &[theme()]).unwrap();
    assert!(live.grants().is_empty());
    // The operator rule is offered only after the interface is covered.
    // Otherwise the prompt includes both scopes and offers a domain rule.
    let (ticket, _, reply) = request(&mut live, &[PermissionRequirement::interface("keys")]);
    ui.answer_approval(&mut live, &ticket, &reply).unwrap();
    let resource = PermissionRequirement {
        category: PermissionCategory::Resource,
        domain: "keys".into(),
        operation: "keys.registerAction".into(),
        scope: PermissionScope::exact("keys:chord:Escape"),
    };
    let (ticket, _, mut reply) = request(&mut live, std::slice::from_ref(&resource));
    reply.answer = Deny(Once);
    reply.as_rule = true;
    assert_eq!(
        ui.answer_approval(&mut live, &ticket, &reply).unwrap_err(),
        Denied
    );
    let state = ui.manage(&mut live, Refresh);
    assert!(state.rules_changed && state.grants.len() == 1);
    assert_eq!(
        state.grants[0].permission,
        PermissionRequirement::interface("keys")
    );
    assert_eq!(
        json!(state.rules)["napplets"][&subject]["operations"]["keys.registerAction"],
        "deny"
    );
    assert_eq!(
        live.authorize("desk", "keys.registerAction", &[resource])
            .unwrap_err(),
        Denied
    );
    assert_eq!(live.take_invalidations(), ["desk"]);
}

fn edit(
    ui: &mut BrowserApprovalUi,
    live: &mut RuntimePermissions,
    rules: Value,
) -> BrowserApprovalState {
    let revision = ui.manage(live, Refresh).revision;
    let command =
        serde_json::from_value(json!({"action":"setRules", "revision":revision, "rules":rules}))
            .unwrap();
    ui.manage(live, command)
}

#[test]
fn malformed_disabled_or_unsaved_rules_cannot_change_policy() {
    let (mut ui, mut live) = host(None, Memory::default());
    let allow = json!({"version":1,"default":"allow"});
    assert_eq!(
        edit(&mut ui, &mut live, allow.clone()).error,
        Some(RuleFailed)
    );
    let blocked = BrowserApprovalRules {
        persist: Some(Box::new(|_| false)),
        ..Default::default()
    };
    let (mut ui, mut live) = host(Some(blocked), Memory::default());
    for input in [json!({"version":1,"default":"grant"}), allow] {
        let state = edit(&mut ui, &mut live, input);
        assert_eq!(state.error, Some(RuleFailed));
        assert!(!state.rules_changed);
        assert_eq!(state.rules, Some(PermissionRules::default()));
    }
    let (_, prompt, _) = request(&mut live, &[theme()]);
    assert_eq!(prompt.missing, [theme()]);
}

#[test]
fn tightening_rules_interrupts_pending_work_while_loosening_preserves_it() {
    let (mut ui, mut live) = host(Some(Default::default()), Memory::default());
    let (ticket, _, _) = request(&mut live, &[theme()]);
    for action in ["allow", "ask", "deny", "ask", "allow"] {
        let rules = json!({"version":1,"default":"ask","domains":{"storage":action}});
        let state = edit(&mut ui, &mut live, rules);
        assert!(state.rules_changed);
        let invalidated = live.take_invalidations();
        if action == "allow" {
            assert!(invalidated.is_empty());
        }
    }
    assert!(ticket.aborted());
    let state = edit(&mut ui, &mut live, json!(PermissionRules::default()));
    assert!(state.rules_changed);
    assert_eq!(live.take_invalidations(), ["desk"]);
}

#[test]
fn edits_retire_only_the_imported_rule_records_that_lost_coverage() {
    // Use real, validated grant records. The prefix marks an imported Web
    // decision. The current coordinator creates no records for default allows.
    let (mut ui, mut live) = host(None, Memory::default());
    let (ticket, _, mut reply) = request(
        &mut live,
        &[theme(), PermissionRequirement::interface("storage")],
    );
    reply.answer = Allow(Persistent);
    ui.answer_approval(&mut live, &ticket, &reply).unwrap();
    let mut records = live.grants().to_vec();
    for grant in &mut records {
        grant.id = format!("rule:{}", grant.id);
    }
    let store = Memory {
        records: Some(json!({"version":1,"grants":records}).to_string()),
        ..Default::default()
    };
    let (mut ui, mut live) = host(Some(Default::default()), store);
    assert_eq!(live.grants().len(), 2);
    let state = edit(
        &mut ui,
        &mut live,
        json!({"version":1,"default":"ask","domains":{"theme":"allow"}}),
    );
    assert_eq!(state.grants.len(), 1);
    assert_eq!(state.grants[0].permission, theme());
    assert_eq!(state.revoked.len(), 1);
    assert_eq!(state.revoked[0].grant.permission.domain, "storage");
    assert!(state.revoked[0].durable);
}
