//! Test-only host for native approval controls. This channel is private to the
//! Node driver. The HTTP handler cannot forward an approval request.

use crate::Result;
use kehto_nip::{NostrEvent, VerifiedArtifact, verify_artifact};
use kehto_runtime::{
    ApprovalProgress, ApprovalPrompt, ApprovalTicket, PermissionAdapter, PermissionPersistence,
    PermissionRequirement, PermissionStorageFailure, Runtime, RuntimeAdapter, RuntimePermissions,
};
use kehto_shell::{
    BrowserAdmissionProgress, BrowserAdmissionRequest, BrowserAdmissionTicket,
    BrowserApprovalCommand, BrowserApprovalPrompt, BrowserApprovalReply, BrowserApprovalRules,
    BrowserApprovalUi, BrowserApprovalUiOptions, OriginIdentity, ShellBridge,
    create_browser_approval_ui, create_shell_bridge,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum Request {
    Manage { command: BrowserApprovalCommand },
    Start { event: NostrEvent, html: String },
    Ask,
    Launch { event: NostrEvent, html: String },
    Bound,
    Answer { reply: BrowserApprovalReply },
    Retire,
    Fail { storage: bool, rules: bool },
}

#[derive(Default)]
struct Memory {
    offline: Arc<AtomicBool>,
    records: Option<String>,
}

impl PermissionPersistence for Memory {
    fn load(&mut self) -> std::result::Result<Option<String>, PermissionStorageFailure> {
        Ok(self.records.clone())
    }

    fn persist(&mut self, data: &str) -> std::result::Result<(), PermissionStorageFailure> {
        if self.offline.load(Ordering::SeqCst) {
            return Err(PermissionStorageFailure::SaveFailed);
        }
        self.records = Some(data.to_owned());
        Ok(())
    }
}

enum Pending {
    Launch(BrowserAdmissionTicket, Box<ApprovalPrompt>),
    Operation(ApprovalTicket),
}

struct Host {
    ui: BrowserApprovalUi,
    bridge: ShellBridge,
    pending: Option<Pending>,
    storage_offline: Arc<AtomicBool>,
    rules_offline: Arc<AtomicBool>,
}

impl Host {
    fn new() -> Result<Self> {
        let memory = Memory::default();
        let storage_offline = memory.offline.clone();
        let rules_offline = Arc::new(AtomicBool::new(false));
        let flag = rules_offline.clone();
        let ui = create_browser_approval_ui(BrowserApprovalUiOptions {
            rules: Some(BrowserApprovalRules {
                defaults: Some(Default::default()),
                persist: Some(Box::new(move |_| !flag.load(Ordering::SeqCst))),
                ..Default::default()
            }),
        });
        let permissions = RuntimePermissions::new(PermissionAdapter {
            default_decision: ui.default_decision(),
            persistence: Some(Box::new(memory)),
            ..Default::default()
        })?;
        let bridge = create_shell_bridge(Runtime::new(RuntimeAdapter {
            permissions: Some(permissions),
            ..Default::default()
        }));
        Ok(Self {
            ui,
            bridge,
            pending: None,
            storage_offline,
            rules_offline,
        })
    }

    fn operation(&mut self, source: Option<VerifiedArtifact>) -> Result<Value> {
        self.bridge
            .runtime_mut()
            .with_permissions(|live| -> Result<Value> {
                if let Some(artifact) = source {
                    let manifest = artifact.manifest();
                    if !manifest
                        .requires
                        .iter()
                        .chain(&manifest.optional)
                        .any(|name| name == "storage")
                    {
                        return Err("test document must declare storage".into());
                    }
                    let identity = OriginIdentity::from(&artifact);
                    live.register("operation", identity.principal(), &identity.aggregate_hash)?;
                }
                let ticket = live.begin_approval(
                    "operation",
                    "storage.keys",
                    &[PermissionRequirement::interface("storage")],
                )?;
                match live.poll_approval(&ticket) {
                    Ok(ApprovalProgress::Prompt(prompt)) => {
                        self.pending = Some(Pending::Operation(ticket));
                        Ok(json!({ "prompt": BrowserApprovalPrompt::from(&prompt) }))
                    }
                    Ok(ApprovalProgress::Authorized(signal)) => {
                        Ok(json!({ "authorized": !signal.aborted() }))
                    }
                    Ok(ApprovalProgress::Waiting) => Err("unexpected concurrent operation".into()),
                    Err(failure) => Ok(json!({ "failure": failure })),
                }
            })
            .ok_or("permission adapter unavailable")?
    }

    fn admission(&mut self, step: BrowserAdmissionProgress) -> Result<Value> {
        match step {
            BrowserAdmissionProgress::Prompt { ticket, prompt } => {
                let result = json!({ "prompt": BrowserApprovalPrompt::from(prompt.as_ref()) });
                self.pending = Some(Pending::Launch(ticket, prompt));
                Ok(result)
            }
            BrowserAdmissionProgress::Prepared(doc) => Ok(json!({
                "domains": doc.environment.capabilities.domains,
                "bound": self.bridge.accept_hello(doc.frame_id),
            })),
            BrowserAdmissionProgress::Waiting(_) => Err("unexpected concurrent launch".into()),
        }
    }

    fn answer(&mut self, reply: BrowserApprovalReply) -> Result<Value> {
        match self.pending.take().ok_or("no outstanding prompt")? {
            Pending::Launch(ticket, prompt) => {
                let answer = reply.answer_for(&prompt)?;
                let progress = self.bridge.answer_browser_admission(ticket, answer)?;
                self.admission(progress)
            }
            Pending::Operation(ticket) => {
                let result = self
                    .bridge
                    .runtime_mut()
                    .with_permissions(|live| self.ui.answer_approval(live, &ticket, &reply))
                    .ok_or("permission adapter unavailable")?;
                Ok(match result {
                    Ok(signal) => json!({ "authorized": !signal.aborted() }),
                    Err(failure) => json!({ "failure": failure }),
                })
            }
        }
    }

    fn run(&mut self, request: Request) -> Result<Value> {
        match request {
            Request::Manage { command } => {
                let state = self
                    .bridge
                    .runtime_mut()
                    .with_permissions(|live| self.ui.manage(live, command))
                    .ok_or("permission adapter unavailable")?;
                if !self.bridge.sync_host_state() {
                    return Err("bridge unavailable".into());
                }
                Ok(json!(state))
            }
            Request::Bound => Ok(json!(
                self.bridge
                    .origin_registry()
                    .get_frame_id("startup")
                    .is_some_and(|id| self.bridge.is_bound(id))
            )),
            Request::Start { event, html } => {
                self.operation(Some(verify_artifact(&event, html.as_bytes())?))
            }
            Request::Ask => self.operation(None),
            Request::Launch { event, html } => {
                let artifact = verify_artifact(&event, html.as_bytes())?;
                let step = self
                    .bridge
                    .begin_browser_admission(BrowserAdmissionRequest::new(
                        "startup",
                        &artifact,
                        ["storage", "theme", "shell"],
                    ))?;
                self.admission(step)
            }
            Request::Answer { reply } => self.answer(reply),
            Request::Retire => {
                self.bridge
                    .runtime_mut()
                    .with_permissions(|live| live.retire("operation"));
                Ok(json!(true))
            }
            Request::Fail { storage, rules } => {
                self.storage_offline.store(storage, Ordering::SeqCst);
                self.rules_offline.store(rules, Ordering::SeqCst);
                Ok(json!(true))
            }
        }
    }
}

#[derive(Default)]
pub struct Approvals(Option<Host>);

impl Approvals {
    pub fn command(&mut self, request: Value) -> Result<Value> {
        if self.0.is_none() {
            self.0 = Some(Host::new()?);
        }
        self.0
            .as_mut()
            .ok_or("approval host unavailable")?
            .run(serde_json::from_value(request)?)
    }
}
