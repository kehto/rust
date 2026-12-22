//! Grant management remains a host operation. There is deliberately no command
//! for creating a grant or authorizing a request.

use super::BrowserApprovalUi;
use kehto_runtime::{
    DEFAULT_RULE_GRANT_PREFIX, PermissionGrant, PermissionPrincipal, PermissionRuleAction,
    PermissionRules, RuntimePermissions, deserialize_permission_rules, resolve_permission_rule,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use uuid::Uuid;

/// Management actions from a trusted parent. A revision rejects stale edits.
/// It does not authenticate the caller. Restrict the transport to the host.
#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum BrowserApprovalCommand {
    /// Read live state without editing anything.
    Refresh,
    /// Revoke a grant, one interface group or a whole napplet.
    Revoke {
        /// Revision most recently rendered by this UI.
        revision: String,
        /// Every selected ID must still exist.
        ids: Vec<String>,
    },
    /// Forget all decisions and stop affected work.
    Clear {
        /// Revision most recently rendered by this UI.
        revision: String,
    },
    /// Retry an interrupted write using only current native grants.
    Retry {
        /// Revision most recently rendered by this UI.
        revision: String,
    },
    /// Replace the rule document after firewall validation and optional saving.
    SetRules {
        /// Revision most recently rendered by this UI.
        revision: String,
        /// The proposed versioned rule document.
        rules: Value,
    },
}

/// A committed local revocation. A failed durable write never restores authority.
#[derive(Debug, Serialize)]
pub struct BrowserGrantRevocation {
    /// Previous decision.
    pub grant: PermissionGrant,
    /// True when no retry is needed for this write.
    pub durable: bool,
}

/// Why the editor should report a failed operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum BrowserApprovalError {
    /// The rendered state changed before submission.
    Stale,
    /// Revocation succeeded locally but storage needs attention.
    SaveFailed,
    /// The proposed policy was invalid, editing was disabled or persistence failed.
    RuleFailed,
}

/// Fresh state after a management command or prompt decision.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserApprovalState {
    /// Opaque version to include with the next edit.
    pub revision: String,
    /// Whether the grant store can accept new records.
    pub available: bool,
    /// All current grants, including denials.
    pub grants: Vec<PermissionGrant>,
    /// Live napplets, including those without a grant.
    pub principals: Vec<PermissionPrincipal>,
    /// Editable rules, only when enabled.
    pub rules: Option<PermissionRules>,
    /// Reset target for the rule editor.
    pub defaults: Option<PermissionRules>,
    /// Revoked grants in request order. Observers run only after the whole group.
    pub revoked: Vec<BrowserGrantRevocation>,
    /// Whether native rules changed since the last refresh.
    pub rules_changed: bool,
    /// Failure, if any. The rest of the response still reflects live authority.
    pub error: Option<BrowserApprovalError>,
}

#[derive(Default)]
pub(super) struct Changes {
    revoked: Vec<BrowserGrantRevocation>,
    rules_changed: bool,
    error: Option<BrowserApprovalError>,
}

pub(super) struct Snapshot {
    revision: String,
    grants: Vec<PermissionGrant>,
    available: bool,
}

impl BrowserApprovalUi {
    /// Execute a trusted command and return an authoritative replacement view.
    /// For an attached runtime, call through `Runtime::with_permissions` so
    /// revocations also tear down live operations and sessions.
    pub fn manage(
        &mut self,
        live: &mut RuntimePermissions,
        command: BrowserApprovalCommand,
    ) -> BrowserApprovalState {
        if let Some(error) = self.edit(live, command) {
            self.changes.error = Some(error);
        }
        let revision = Uuid::new_v4().to_string();
        self.shown = Some(Snapshot {
            revision: revision.clone(),
            grants: live.grants().to_vec(),
            available: live.available(),
        });
        let changes = std::mem::take(&mut self.changes);
        BrowserApprovalState {
            revision,
            available: live.available(),
            grants: live.grants().to_vec(),
            principals: live.principals().into_iter().cloned().collect(),
            rules: self.rules.as_ref().map(|rules| rules.snapshot()),
            defaults: self.rules.as_ref().and_then(|rules| rules.defaults.clone()),
            revoked: changes.revoked,
            rules_changed: changes.rules_changed,
            error: changes.error,
        }
    }

    fn edit(
        &mut self,
        live: &mut RuntimePermissions,
        command: BrowserApprovalCommand,
    ) -> Option<BrowserApprovalError> {
        use BrowserApprovalCommand::*;
        use BrowserApprovalError::*;
        let revision = match &command {
            Refresh => return None,
            Revoke { revision, .. }
            | Clear { revision }
            | Retry { revision }
            | SetRules { revision, .. } => revision,
        };
        if !self.shown.as_ref().is_some_and(|shown| {
            &shown.revision == revision
                && shown.grants == live.grants()
                && shown.available == live.available()
        }) {
            return Some(Stale);
        }
        match command {
            Revoke { ids, .. } => {
                let unique: HashSet<_> = ids.iter().collect();
                if ids.is_empty() || unique.len() != ids.len() {
                    return Some(Stale);
                }
                let targets: Option<Vec<_>> = ids
                    .iter()
                    .map(|id| live.grants().iter().find(|grant| &grant.id == id).cloned())
                    .collect();
                let Some(grants) = targets else {
                    return Some(Stale);
                };
                self.revoke(live, grants);
            }
            Clear { .. } => {
                let old = live.grants().to_vec();
                let durable = live.clear();
                self.changes.revoked.extend(
                    old.into_iter()
                        .map(|grant| BrowserGrantRevocation { grant, durable }),
                );
                if !durable {
                    return Some(SaveFailed);
                }
            }
            Retry { .. } if !live.retry_persistence() => return Some(SaveFailed),
            SetRules { rules, .. } => {
                let Ok(next) = deserialize_permission_rules(&rules.to_string()) else {
                    return Some(RuleFailed);
                };
                self.apply_rules(live, next);
            }
            _ => {}
        }
        None
    }

    fn revoke(&mut self, live: &mut RuntimePermissions, grants: Vec<PermissionGrant>) {
        for grant in grants {
            let durable = live.revoke(&grant.id);
            if !durable {
                self.changes.error = Some(BrowserApprovalError::SaveFailed);
            }
            self.changes
                .revoked
                .push(BrowserGrantRevocation { grant, durable });
        }
    }

    pub(super) fn apply_rules(&mut self, live: &mut RuntimePermissions, next: PermissionRules) {
        let Some(tightened) = self
            .rules
            .as_mut()
            .and_then(|rules| rules.replace(next.clone()))
        else {
            self.changes.error = Some(BrowserApprovalError::RuleFailed);
            return;
        };
        self.shown = None;
        self.changes.rules_changed = true;
        if tightened {
            live.rules_changed();
        }
        // DEFAULT_RULE_GRANTS: older Web imports can include rule-generated
        // records. The current native policy evaluates rules live.
        let stale = live
            .grants()
            .iter()
            .filter(|grant| {
                grant.id.starts_with(DEFAULT_RULE_GRANT_PREFIX)
                    && resolve_permission_rule(&next, &grant.principal, &grant.permission)
                        != PermissionRuleAction::Allow
            })
            .cloned()
            .collect();
        self.revoke(live, stale);
    }
}
