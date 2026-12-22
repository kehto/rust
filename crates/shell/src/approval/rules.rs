//! Host-owned standing rules. The editor sends proposals, never a resolution.

use kehto_runtime::{
    ApprovalPrompt, DefaultDecision, PermissionCategory, PermissionRuleAction as Action,
    PermissionRuleScope, PermissionRuleTarget, PermissionRules, permission_rule_subject,
    resolve_permission_rule, set_permission_rule,
};
use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError};

/// Save the whole proposed rule document atomically. Returning false preserves
/// the previous live policy. Never perform a reentrant runtime call here.
pub type BrowserRuleWriter = Box<dyn FnMut(&PermissionRules) -> bool + Send>;

/// Editable host policy. Supply this only when the parent may change rules.
#[derive(Default)]
pub struct BrowserApprovalRules {
    /// Initial validated rules. Defaults to asking on every uncovered scope.
    pub current: PermissionRules,
    /// Optional reset target for the Restore defaults button.
    pub defaults: Option<PermissionRules>,
    /// Optional durable writer. Omitting it keeps edits in memory.
    pub persist: Option<BrowserRuleWriter>,
}

pub(super) struct RuleBook {
    current: Arc<Mutex<PermissionRules>>,
    pub(super) defaults: Option<PermissionRules>,
    persist: Option<BrowserRuleWriter>,
}

impl From<BrowserApprovalRules> for RuleBook {
    fn from(options: BrowserApprovalRules) -> Self {
        Self {
            current: Arc::new(Mutex::new(options.current)),
            defaults: options.defaults,
            persist: options.persist,
        }
    }
}

impl RuleBook {
    pub(super) fn snapshot(&self) -> PermissionRules {
        self.current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(super) fn decision(&self) -> DefaultDecision {
        let rules = Arc::clone(&self.current);
        Box::new(move |request, missing| {
            let rules = rules.lock().unwrap_or_else(PoisonError::into_inner);
            let mut answer = Action::Allow;
            for scope in missing {
                match resolve_permission_rule(&rules, &request.principal, scope) {
                    Action::Deny => return Action::Deny,
                    Action::Ask => answer = Action::Ask,
                    Action::Allow => {}
                }
            }
            answer
        })
    }

    // The target comes from the displayed native prompt, never from JS.
    pub(super) fn proposal(
        &self,
        prompt: &ApprovalPrompt,
        action: Action,
    ) -> Option<PermissionRules> {
        let first = prompt.missing.first()?;
        if prompt
            .missing
            .iter()
            .any(|item| item.domain != first.domain)
        {
            return None;
        }
        let operation = prompt.missing.iter().all(|item| {
            item.category != PermissionCategory::Interface && item.operation == first.operation
        });
        let target = PermissionRuleTarget {
            napplet: Some(permission_rule_subject(&prompt.request.principal)),
            domain: (!operation).then(|| first.domain.clone()),
            operation: operation.then(|| first.operation.clone()),
        };
        set_permission_rule(&self.snapshot(), &target, Some(action)).ok()
    }

    /// Return whether the edit might remove authority. No callback runs under
    /// the policy lock, and no new authority is visible before a successful save.
    pub(super) fn replace(&mut self, next: PermissionRules) -> Option<bool> {
        if let Some(writer) = &mut self.persist
            && !catch_unwind(AssertUnwindSafe(|| writer(&next))).unwrap_or(false)
        {
            return None;
        }
        let mut current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        let tightened = !only_loosened(&current, &next);
        *current = next;
        Some(tightened)
    }
}

// Compare structured keys. A subject containing ':' must never collide with
// a different subject's operation or default rule.
type Entries<'a> = BTreeMap<(Option<&'a str>, &'static str, &'a str), Action>;

fn collect<'a>(out: &mut Entries<'a>, subject: Option<&'a str>, scope: &'a PermissionRuleScope) {
    if let Some(action) = scope.default {
        out.insert((subject, "default", ""), action);
    }
    for (name, action) in &scope.domains {
        out.insert((subject, "domain", name), *action);
    }
    for (name, action) in &scope.operations {
        out.insert((subject, "operation", name), *action);
    }
}

fn entries(rules: &PermissionRules) -> Entries<'_> {
    let mut out = BTreeMap::new();
    collect(&mut out, None, rules.global());
    for (subject, scope) in rules.napplets() {
        collect(&mut out, Some(subject), scope);
    }
    out
}

fn only_loosened(before: &PermissionRules, after: &PermissionRules) -> bool {
    let before = entries(before);
    let after = entries(after);
    before.keys().all(|key| after.contains_key(key))
        && after.iter().all(|(key, action)| match before.get(key) {
            None | Some(Action::Allow) => *action == Action::Allow,
            Some(Action::Ask) => *action != Action::Deny,
            Some(Action::Deny) => true,
        })
}
