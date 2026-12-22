//! Deterministic host-side plans. Only the signed fixture runs in a browser.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::{FrameEvidence, ProbeEndpoint, ProbeSpec, RunOptions, TargetSession};

/// A pre-handoff fault to insert before the genuine test bootstrap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BootstrapFault {
    /// Hello with no transferred port.
    HelloWithoutPort,
    /// Hello with two transferred ports.
    HelloWithTwoPorts,
    /// A window-level readiness envelope with one port.
    WindowMessage,
}

/// Which test window posts the diagnostic message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowSource {
    /// The isolated harness parent.
    Parent,
    /// Another opaque frame in that harness.
    Sibling,
}

/// One instruction in the projection-independent part of a web probe plan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, tag = "op", rename_all = "camelCase")]
pub enum ProbeStep {
    /// Deliver a test request through the host.
    Send {
        /// Message to deliver.
        envelope: Value,
    },
    /// Consume the next reply with matching top-level fields.
    Expect {
        /// Record key.
        #[serde(rename = "as")]
        key: String,
        /// Expected fields.
        #[serde(rename = "match")]
        fields: BTreeMap<String, Value>,
    },
    /// Record all remaining replies in arrival order.
    Quiet {
        /// Record key.
        #[serde(rename = "as")]
        key: String,
    },
    /// Pause the driver at a named observation point.
    Mark {
        /// Observation point.
        name: String,
    },
    /// Wait for the host to send a matching signal.
    WaitSignal {
        /// Signal name.
        name: String,
    },
}

/// A replayable data plan with no executable script fields.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbePlan {
    /// Human-readable name for this run.
    pub label: String,
    /// Ordered instructions.
    pub steps: Vec<ProbeStep>,
}

/// Results retained by a completed plan.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProbeReport {
    /// Name from the submitted plan.
    pub label: String,
    /// Labels reached in order.
    pub marks: Vec<String>,
    /// Results of expect and quiet instructions.
    pub values: BTreeMap<String, Value>,
    /// Last DOM observation when running in a browser.
    pub browser: Option<Value>,
}

/// Optional local projection of an individual signed probe.
pub trait ProbeWindow {
    /// Implement a trusted test instruction inside the isolated harness.
    fn command(&mut self, command: &Value) -> Result<Value, String>;
}

/// A signed endpoint held until the driver is dropped. Native plans advance
/// synchronously. A wait for an unsignalled name yields control to the host.
pub struct ProbeRun<'a> {
    session: &'a mut dyn TargetSession,
    endpoint: String,
    options: RunOptions,
    evidence: FrameEvidence,
    window: Option<Box<dyn ProbeWindow>>,
    pending: VecDeque<ProbeStep>,
    queued: VecDeque<Value>,
    signals: BTreeSet<String>,
    report: ProbeReport,
}

impl<'a> ProbeRun<'a> {
    /// Admit the spec and hold its host-assigned slot for this plan.
    pub fn load(
        session: &'a mut dyn TargetSession,
        spec: &ProbeSpec,
        plan: ProbePlan,
        options: RunOptions,
    ) -> Result<Self, String> {
        let (admission, window) = session.open_probe(spec)?;
        let evidence = match admission {
            ProbeEndpoint::Rejected(reason) => return Err(reason),
            ProbeEndpoint::Bound(frame) => frame,
        };
        Ok(Self {
            session,
            endpoint: spec.label.clone(),
            options,
            evidence,
            window,
            pending: plan.steps.into(),
            queued: VecDeque::new(),
            signals: BTreeSet::new(),
            report: ProbeReport {
                label: plan.label,
                ..ProbeReport::default()
            },
        })
    }

    /// Evidence about the admitted document.
    pub fn evidence(&self) -> &FrameEvidence {
        &self.evidence
    }

    /// Resume until the selected mark, completion or a blocked signal.
    pub fn wait_mark(&mut self, name: &str) -> Result<bool, String> {
        if !self.report.marks.iter().any(|mark| mark == name) {
            self.advance(Some(name))?;
        }
        Ok(self.report.marks.iter().any(|mark| mark == name))
    }

    /// Wake the matching wait, even when the host signals before the mark.
    pub fn signal(&mut self, name: impl Into<String>) {
        self.signals.insert(name.into());
    }

    /// Send an unauthenticated window-level message inside the held browser
    /// fixture. Native-only targets return an explicit unsupported error.
    pub fn forge(&mut self, message: &Value, from: WindowSource) -> Result<Value, String> {
        let window = self
            .window
            .as_mut()
            .ok_or("This probe has no browser window")?;
        let evidence = window.command(&json!({"op":"forge","message":message,"from":from}))?;
        self.report.browser = Some(evidence.clone());
        Ok(evidence)
    }

    /// Resume the plan. An unsignalled wait returns `None` without discarding
    /// any replies. Completed reports can be read repeatedly.
    pub fn report(&mut self) -> Result<Option<&ProbeReport>, String> {
        self.advance(None)?;
        Ok(self.pending.is_empty().then_some(&self.report))
    }

    fn advance(&mut self, mark: Option<&str>) -> Result<(), String> {
        while let Some(step) = self.pending.front() {
            if let ProbeStep::WaitSignal { name } = step
                && !self.signals.remove(name)
            {
                break;
            }
            match self.pending.pop_front().expect("current step") {
                ProbeStep::WaitSignal { .. } => {}
                ProbeStep::Mark { name } => {
                    let stop = Some(name.as_str()) == mark;
                    self.report.marks.push(name);
                    if stop {
                        break;
                    }
                }
                ProbeStep::Send { envelope } => {
                    let messages = self.session.send(&self.endpoint, &envelope, &self.options);
                    let replies: Vec<_> = messages
                        .into_iter()
                        .filter(|message| message.endpoint == self.endpoint)
                        .map(|message| message.envelope)
                        .collect();
                    if let Some(window) = &mut self.window {
                        self.report.browser =
                            Some(window.command(&json!({"op":"deliver","messages":replies}))?);
                    }
                    self.queued.extend(replies);
                }
                ProbeStep::Expect { key, fields } => {
                    let index = self
                        .queued
                        .iter()
                        .position(|reply| fields.iter().all(|(k, v)| reply.get(k) == Some(v)));
                    let reply = index
                        .and_then(|i| self.queued.remove(i))
                        .unwrap_or(Value::Null);
                    self.report.values.insert(key, reply);
                }
                ProbeStep::Quiet { key } => {
                    self.report
                        .values
                        .insert(key, Value::Array(self.queued.drain(..).collect()));
                }
            }
        }
        Ok(())
    }
}

impl Drop for ProbeRun<'_> {
    fn drop(&mut self) {
        self.window.take();
        self.session.destroy_endpoint(&self.endpoint);
    }
}
