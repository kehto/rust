//! Optional approval controls for a trusted parent document.
//!
//! Load [`WEB_APPROVAL_JS`] in the parent only. Keep the manager, approval
//! tickets and all management commands outside the applet transport.

/// A self-contained ES module exporting `createBrowserApprovalUi` for Web-style
/// adapters and `connectBrowserApprovalUi` for asynchronous Rust hosts.
pub const WEB_APPROVAL_JS: &str = concat!(
    include_str!("vendor/rules.js"),
    "\n",
    include_str!("vendor/browser-approval.js"),
    "\n",
    include_str!("adapter.js"),
);

/// Optional parent stylesheet. Serve separately to respect the host's CSP.
pub const BROWSER_APPROVAL_UI_STYLES: &str = include_str!("vendor/browser-approval.css");

/// Maximum number of exact origins expanded by default in a permission dialog.
pub const DEFAULT_PROMPT_OPEN_ORIGINS: usize = 5;

mod management;
mod rules;

pub use management::*;
pub use rules::{BrowserApprovalRules, BrowserRuleWriter};

use kehto_runtime::{
    ApprovalAnswer, ApprovalFailure, ApprovalOutcome, ApprovalProgress, ApprovalPrompt,
    ApprovalSignal, ApprovalTicket, DefaultDecision, PermissionLifetime, PermissionRequest,
    PermissionRequirement, PermissionRuleAction, RuntimePermissions,
};
use rules::RuleBook;
use serde::{Deserialize, Serialize};

/// Host policy for the optional Rust adapter. DOM choices stay on the parent.
#[derive(Default)]
pub struct BrowserApprovalUiOptions {
    /// Omit this to disable both the rule editor and standing prompt decisions.
    pub rules: Option<BrowserApprovalRules>,
}

/// Host side of the optional browser UI. Keep one instance per live permission
/// manager and trusted parent. Never expose this as an applet service.
pub struct BrowserApprovalUi {
    rules: Option<RuleBook>,
    shown: Option<management::Snapshot>,
    changes: management::Changes,
}

/// Connect a trusted parent UI to a Rust permission manager.
///
/// ```
/// use kehto_runtime::{PermissionAdapter, RuntimePermissions};
/// use kehto_shell::{BrowserApprovalCommand, BrowserApprovalUiOptions, create_browser_approval_ui};
/// let mut ui = create_browser_approval_ui(BrowserApprovalUiOptions {
///     rules: Some(Default::default()),
/// });
/// let mut live = RuntimePermissions::new(PermissionAdapter {
///     default_decision: ui.default_decision(),
///     ..Default::default()
/// })?;
/// let state = ui.manage(&mut live, BrowserApprovalCommand::Refresh);
/// assert!(state.available && state.grants.is_empty());
/// # Ok::<(), kehto_runtime::PermissionConfigError>(())
/// ```
pub fn create_browser_approval_ui(options: BrowserApprovalUiOptions) -> BrowserApprovalUi {
    BrowserApprovalUi {
        rules: options.rules.map(Into::into),
        shown: None,
        changes: management::Changes::default(),
    }
}

/// Serializable portion of a native prompt. Pair it with a parent-owned
/// `AbortSignal` and abort that signal when the native ticket expires.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserApprovalPrompt<'a> {
    /// Native identity and operation. Never reconstruct these from a reply.
    pub request: &'a PermissionRequest,
    /// Only the missing scopes in the live prompt.
    pub missing: &'a [PermissionRequirement],
    /// Grant durations the manager is willing to issue.
    pub allow_lifetimes: &'a [PermissionLifetime],
}

impl<'a> From<&'a ApprovalPrompt> for BrowserApprovalPrompt<'a> {
    fn from(prompt: &'a ApprovalPrompt) -> Self {
        Self {
            request: &prompt.request,
            missing: &prompt.missing,
            allow_lifetimes: &prompt.allow_lifetimes,
        }
    }
}

/// A parent decision. The request ID correlates the response. Only the local
/// ticket, retained by Rust, can conclude an operation.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserApprovalReply {
    /// Request ID copied from the displayed native prompt.
    pub request_id: String,
    /// The user's answer. Deny is once-only in the browser UI.
    pub answer: ApprovalAnswer,
    /// Whether to also remember a per-napplet standing rule.
    pub as_rule: bool,
}

impl BrowserApprovalReply {
    /// Check the exact prompt, cancellation and advertised lifetime before
    /// passing an answer to a synchronous prompt handler or admission ticket.
    pub fn answer_for(&self, prompt: &ApprovalPrompt) -> ApprovalOutcome<ApprovalAnswer> {
        if self.as_rule {
            return Err(ApprovalFailure::Unavailable);
        }
        self.checked(prompt)
    }

    fn checked(&self, prompt: &ApprovalPrompt) -> ApprovalOutcome<ApprovalAnswer> {
        prompt.signal.check()?;
        if self.request_id != prompt.request.request_id {
            return Err(ApprovalFailure::Cancelled);
        }
        match self.answer {
            ApprovalAnswer::Allow(lifetime) if prompt.allow_lifetimes.contains(&lifetime) => {}
            ApprovalAnswer::Deny(PermissionLifetime::Once) | ApprovalAnswer::Cancel => {}
            _ => return Err(ApprovalFailure::Unavailable),
        }
        Ok(self.answer)
    }
}

impl BrowserApprovalUi {
    /// Install this hook in `PermissionAdapter.default_decision` when creating
    /// the manager. Live rules cover only gaps in the manager's stored grants.
    #[must_use]
    pub fn default_decision(&self) -> Option<DefaultDecision> {
        self.rules.as_ref().map(RuleBook::decision)
    }

    /// Apply a trusted parent's response to its original Rust operation ticket.
    /// Use the returned signal to guard deferred effects. Refresh the browser
    /// after every outcome, including denials that may have set a standing rule.
    pub fn answer_approval(
        &mut self,
        live: &mut RuntimePermissions,
        ticket: &ApprovalTicket,
        reply: &BrowserApprovalReply,
    ) -> ApprovalOutcome<ApprovalSignal> {
        let ApprovalProgress::Prompt(prompt) = live.poll_approval(ticket)? else {
            return Err(ApprovalFailure::Cancelled);
        };
        let answer = reply.checked(&prompt)?;
        let proposal = if reply.as_rule {
            let action = match answer {
                ApprovalAnswer::Allow(PermissionLifetime::Session) => PermissionRuleAction::Allow,
                ApprovalAnswer::Deny(PermissionLifetime::Once) => PermissionRuleAction::Deny,
                _ => return Err(ApprovalFailure::Unavailable),
            };
            let rules = self.rules.as_ref().ok_or(ApprovalFailure::Unavailable)?;
            Some(
                rules
                    .proposal(&prompt, action)
                    .ok_or(ApprovalFailure::Unavailable)?,
            )
        } else {
            None
        };
        let outcome = live.answer_approval(ticket, answer);
        let accepted = matches!(
            (answer, &outcome),
            (ApprovalAnswer::Allow(_), Ok(_))
                | (ApprovalAnswer::Deny(_), Err(ApprovalFailure::Denied))
        );
        if accepted && let Some(next) = proposal {
            self.apply_rules(live, next);
        }
        outcome
    }
}

#[cfg(test)]
mod tests;
