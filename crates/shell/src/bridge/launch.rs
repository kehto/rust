//! Nonblocking admission for hosts that present prompts on an event loop.

use super::{BrowserAdmissionRequest, PreparedNapplet, ShellBridge, ShellError, admission::Launch};
use crate::AdmissionRuntime;
use kehto_runtime::{AdmissionProgress, ApprovalAnswer, ApprovalPrompt, DocumentAdmissionTicket};

/// Host-owned continuation for a verified launch.
///
/// Keep the ticket in native application state. It contains the original
/// verified bytes and grant ceilings. Return it to the same bridge once.
/// The UI may display prompt fields, but it never edits the ticket.
pub struct BrowserAdmissionTicket {
    launch: Box<Launch>,
    ticket: DocumentAdmissionTicket,
}

impl BrowserAdmissionTicket {
    /// Stable host window slot reserved for this attempt.
    pub fn window_id(&self) -> &str {
        self.ticket.window_id()
    }

    /// Withdraw this attempt. Poll the ticket to release its provisional
    /// registration immediately. Dropping a ticket instead abandons the
    /// registration at the runtime's next expiry sweep.
    pub fn cancel(&self) {
        self.ticket.cancel();
    }
}

/// One step in a nonblocking launch. Only the prepared variant may be mounted.
pub enum BrowserAdmissionProgress {
    /// Present exactly the missing scopes in the host's UI.
    Prompt {
        /// Use this ticket for an answer or cancellation.
        ticket: BrowserAdmissionTicket,
        /// Display data and allowed lifetimes. Never show this in the applet.
        prompt: Box<ApprovalPrompt>,
    },
    /// An earlier equivalent approval is pending. Poll when it settles.
    Waiting(BrowserAdmissionTicket),
    /// Launch checks passed. The host can mount this document now.
    Prepared(PreparedNapplet),
}

/// A nonblocking launch step, or a terminal failure with no loadable document.
pub type BrowserAdmissionStep = Result<BrowserAdmissionProgress, ShellError>;

impl<R: AdmissionRuntime> ShellBridge<R> {
    /// Begin scoped admission without invoking a synchronous prompt hook.
    ///
    /// The caller can release a lock, draw the prompt with its native UI and
    /// return the decision using [`Self::answer_browser_admission`]. No iframe
    /// exists until [`BrowserAdmissionProgress::Prepared`] is returned.
    pub fn begin_browser_admission(
        &mut self,
        request: BrowserAdmissionRequest,
    ) -> BrowserAdmissionStep {
        let launch = self.plan(request)?;
        let requirements = launch.requirements()?;
        let progress = self.runtime.begin_document_admission(
            &launch.request.window_id,
            &launch.identity.identity(),
            launch.identity.principal(),
            &requirements,
        );
        self.advance(launch, progress)
    }

    /// Recheck a waiting prompt or collect a cancellation. A stale, foreign or
    /// previously replaced ticket fails without installing a decision.
    pub fn poll_browser_admission(
        &mut self,
        ticket: BrowserAdmissionTicket,
    ) -> BrowserAdmissionStep {
        self.resume(ticket, None)
    }

    /// Submit a decision from the trusted host UI and process the next step.
    /// Optional domains may prompt separately after required access is granted.
    pub fn answer_browser_admission(
        &mut self,
        ticket: BrowserAdmissionTicket,
        answer: ApprovalAnswer,
    ) -> BrowserAdmissionStep {
        self.resume(ticket, Some(answer))
    }

    fn resume(
        &mut self,
        pending: BrowserAdmissionTicket,
        answer: Option<ApprovalAnswer>,
    ) -> BrowserAdmissionStep {
        let BrowserAdmissionTicket { launch, ticket } = pending;
        // Recheck the slot, available services and host policy before applying
        // a decision. A queued answer can't silently apply to changed terms.
        let current = self.plan(launch.request.clone()).and_then(|current| {
            if launch.matches_snapshot(&current) {
                Ok(current)
            } else {
                Err(ShellError::AdmissionUnavailable)
            }
        });
        let launch = match current {
            Ok(launch) => launch,
            Err(error) => {
                ticket.cancel();
                self.runtime.poll_document_admission(ticket);
                return Err(error);
            }
        };
        let progress = match answer {
            Some(answer) => self.runtime.answer_document_admission(ticket, answer),
            None => self.runtime.poll_document_admission(ticket),
        };
        self.advance(launch, progress)
    }

    fn advance(
        &mut self,
        launch: Launch,
        progress: Option<AdmissionProgress<DocumentAdmissionTicket>>,
    ) -> BrowserAdmissionStep {
        let keep = |launch, ticket| BrowserAdmissionTicket {
            launch: Box::new(launch),
            ticket,
        };
        match progress.ok_or(ShellError::AdmissionUnavailable)? {
            AdmissionProgress::Prompt { ticket, prompt } => Ok(BrowserAdmissionProgress::Prompt {
                ticket: keep(launch, ticket),
                prompt: Box::new(prompt),
            }),
            AdmissionProgress::Waiting(ticket) => {
                Ok(BrowserAdmissionProgress::Waiting(keep(launch, ticket)))
            }
            AdmissionProgress::Complete(proof) => self
                .finish_launch(launch, Some(proof))
                .map(BrowserAdmissionProgress::Prepared),
        }
    }
}
