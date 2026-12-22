//! The application's policy. Field desk shows one verified packing list at a
//! time. Its color palette and storage switch belong to the trusted parent.

use kehto_nip::{NostrEvent, VerifiedArtifact, verify_artifact};
use kehto_runtime::{DefaultPolicy, Identity, RuntimeAdapter, create_runtime};
use kehto_services::{Theme, ThemeService, create_theme_service};
use kehto_shell::{FrameDelivery, FrameId, ShellBridge, create_shell_bridge};
use kehto_wm::{WindowOptions, WmOptions, WmService, create_wm_service};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Palette {
    Pine,
    Clay,
    Ink,
}

impl Palette {
    fn theme(self) -> Theme {
        let (title, background, text, primary) = match self {
            Self::Pine => ("Pine", "#fffef9", "#152f29", "#206349"),
            Self::Clay => ("Clay", "#fffaf4", "#472d25", "#a94e32"),
            Self::Ink => ("Ink", "#202a3c", "#f5f6ef", "#8ab2ee"),
        };
        let mut theme = Theme::new(background, text, primary);
        theme.title = Some(title.to_owned());
        theme
    }
}

// These commands belong to our trusted browser host. An applet's only input
// is the nested message in Message, delivered via its bound MessagePort.
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub(crate) enum Command {
    Open { storage: bool, palette: Palette },
    Hello { window: String },
    Message { window: String, message: Value },
    Theme { window: String, palette: Palette },
    Close { window: String },
    Stop,
}

struct ActiveWindow {
    id: String,
    frame: FrameId,
}

pub(crate) struct Desk {
    artifact: VerifiedArtifact,
    identity: Identity,
    shell: ShellBridge,
    theme: ThemeService,
    wm: WmService,
    active: Option<ActiveWindow>,
    pub(crate) stopped: bool,
}

impl Desk {
    pub(crate) fn new(manifest: &str, bytes: &[u8]) -> Result<Self, crate::Error> {
        let event: NostrEvent = serde_json::from_str(manifest)?;
        let artifact = verify_artifact(&event, bytes)?;
        let identity = Identity::new(artifact.d_tag(), artifact.artifact_hash());
        let mut runtime = create_runtime(RuntimeAdapter {
            acl_default_policy: DefaultPolicy::Restrictive,
            ..Default::default()
        });
        let theme = create_theme_service(Palette::Pine.theme());
        runtime.register_service("theme", theme.clone());
        Ok(Self {
            artifact,
            identity,
            shell: create_shell_bridge(runtime),
            theme,
            wm: create_wm_service(WmOptions::new(())),
            active: None,
            stopped: false,
        })
    }

    fn open(&mut self, storage: bool, palette: Palette) -> Result<Value, u16> {
        self.close();
        self.theme.publish_theme(palette.theme());
        let window = self
            .wm
            .window()
            .create(WindowOptions::new("Trail kit", "checklist"))
            .ok_or(503u16)?;
        let mut domains = vec!["shell", "theme"];
        let runtime = self.shell.runtime_mut();
        runtime.grant(&self.identity, "theme:read");
        if storage {
            runtime.grant(&self.identity, "state:read");
            runtime.grant(&self.identity, "state:write");
            domains.push("storage");
        }
        let doc = self
            .shell
            .prepare_napplet(&window, &self.artifact, domains)
            .map_err(|_| {
                self.release_window(&window);
                403u16
            })?;
        self.wm.window().focus(&window);
        self.active = Some(ActiveWindow {
            id: window.clone(),
            frame: doc.frame_id,
        });
        Ok(json!({
            "window": window,
            "srcdoc": doc.srcdoc,
            "manifest": self.artifact.event(),
            "hash": self.artifact.artifact_hash()
        }))
    }

    fn release_window(&mut self, window: &str) {
        for capability in ["state:read", "state:write", "theme:read"] {
            self.shell.runtime_mut().revoke(&self.identity, capability);
        }
        self.wm.window().close(window);
    }

    fn close(&mut self) {
        if let Some(active) = self.active.take() {
            self.shell.close_frame(active.frame);
            self.release_window(&active.id);
        }
    }

    // Window ids are monotonically increasing. A queued command from a
    // replaced host window must never reach the current frame.
    fn frame(&self, window: &str) -> Result<FrameId, u16> {
        self.active
            .as_ref()
            .filter(|a| a.id == window)
            .map(|a| a.frame)
            .ok_or(409)
    }

    fn bound_frame(&mut self, window: &str) -> Result<FrameId, u16> {
        let frame = self.frame(window)?;
        if !self.shell.is_bound(frame) {
            self.close();
            return Err(409);
        }
        Ok(frame)
    }

    // The loopback server completes this response before handling another
    // command. Keep each delivery intact until this last check, including
    // service pushes drained after a change in host policy.
    fn messages_for(&self, frame: FrameId, deliveries: Vec<FrameDelivery>) -> Value {
        Value::Array(
            deliveries
                .into_iter()
                .filter(|reply| reply.frame_id == frame && self.shell.can_deliver(reply))
                .map(|reply| reply.message)
                .collect(),
        )
    }

    pub(crate) fn handle(&mut self, command: Command) -> Result<Value, u16> {
        match command {
            Command::Open { storage, palette } => self.open(storage, palette),
            Command::Hello { window } => {
                if !self.shell.accept_hello(self.frame(&window)?) {
                    self.close();
                    return Err(409);
                }
                Ok(Value::Null)
            }
            Command::Message { window, message } => {
                let frame = self.bound_frame(&window)?;
                let deliveries = self.shell.handle_message(frame, &message);
                Ok(self.messages_for(frame, deliveries))
            }
            Command::Theme { window, palette } => {
                let frame = self.bound_frame(&window)?;
                self.theme.publish_theme(palette.theme());
                let deliveries = self.shell.drain_deliveries();
                Ok(self.messages_for(frame, deliveries))
            }
            Command::Close { window } => {
                self.frame(&window)?;
                self.close();
                Ok(Value::Null)
            }
            Command::Stop => {
                self.close();
                self.stopped = true;
                Ok(Value::Null)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{APPLET, MANIFEST};

    #[test]
    fn regrant_does_not_restore_held_replies_or_theme_pushes() {
        let mut desk = Desk::new(MANIFEST, APPLET).unwrap();
        desk.open(true, Palette::Pine).unwrap();
        let frame = desk.active.as_ref().unwrap().frame;
        assert!(desk.shell.accept_hello(frame));
        let mut held = desk
            .shell
            .handle_message(frame, &json!({"type":"theme.get","id":"old"}));
        desk.theme.publish_theme(Palette::Clay.theme());
        held.extend(desk.shell.drain_deliveries());
        assert_eq!(held[0].message["type"], "theme.get.result");
        assert_eq!(held[1].message["type"], "theme.changed");
        held.extend(desk.shell.handle_message(
            frame,
            &json!({"type":"storage.get","id":"read","key":"kit"}),
        ));

        desk.shell
            .runtime_mut()
            .revoke(&desk.identity, "theme:read");
        desk.shell.runtime_mut().grant(&desk.identity, "theme:read");
        assert!(desk.shell.is_bound(frame));
        assert!(held[0].is_revoked());
        assert!(held[1].is_revoked());
        held.extend(
            desk.shell
                .handle_message(frame, &json!({"type":"theme.get","id":"fresh"})),
        );
        let encoded = desk.messages_for(frame, held);
        assert_eq!(encoded.as_array().unwrap().len(), 2);
        assert_eq!(encoded[0]["id"], "read");
        assert_eq!(encoded[1]["id"], "fresh");
    }

    #[test]
    fn a_held_shell_init_dies_with_its_frame() {
        let mut desk = Desk::new(MANIFEST, APPLET).unwrap();
        desk.open(false, Palette::Pine).unwrap();
        let frame = desk.active.as_ref().unwrap().frame;
        assert!(desk.shell.accept_hello(frame));
        let held = desk
            .shell
            .handle_message(frame, &json!({"type":"shell.ready"}));
        assert_eq!(held[0].message["type"], "shell.init");
        desk.close();
        // shell.init has no per-capability lease. Its registration must also match.
        assert!(!held[0].is_revoked());
        assert_eq!(desk.messages_for(frame, held), json!([]));
    }

    #[test]
    fn failed_preparation_releases_the_workspace_and_grants() {
        let mut desk = Desk::new(MANIFEST, APPLET).unwrap();
        desk.shell.runtime_mut().block(&desk.identity);
        assert_eq!(desk.open(true, Palette::Pine), Err(403));
        assert!(desk.active.is_none());
        assert_eq!(desk.wm.workspace().list()[0].window_count, 0);
        desk.shell.runtime_mut().unblock(&desk.identity);
        assert!(
            !desk
                .shell
                .runtime()
                .acl_state()
                .check(&desk.identity, "state:read")
        );
        assert!(
            !desk
                .shell
                .runtime()
                .acl_state()
                .check(&desk.identity, "theme:read")
        );
        let document = desk.open(false, Palette::Clay).unwrap();
        assert_eq!(desk.wm.workspace().list()[0].window_count, 1);
        assert_eq!(document["window"], "2");
        let acl = desk.shell.runtime().acl_state();
        assert!(acl.check(&desk.identity, "theme:read"));
        assert!(!acl.check(&desk.identity, "state:write"));
        desk.close();
        assert_eq!(desk.wm.workspace().list()[0].window_count, 0);
    }

    #[test]
    fn damaged_bytes_do_not_reach_the_shell() {
        assert!(Desk::new("{}", APPLET).is_err());
        let mut bytes = APPLET.to_vec();
        bytes.push(b' ');
        assert!(Desk::new(MANIFEST, &bytes).is_err());

        let mut modified: NostrEvent = serde_json::from_str(MANIFEST).unwrap();
        modified.content.push('!');
        assert!(Desk::new(&serde_json::to_string(&modified).unwrap(), APPLET).is_err());
    }
}
