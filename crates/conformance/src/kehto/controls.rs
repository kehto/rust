//! Trusted controls never available to probe code.

use super::KehtoSession;
use crate::ProbeMessage;
use kehto_mocks::resolve_mock_user;
use kehto_shell::NappletRevocationReason;
use serde_json::{Value, json};

impl KehtoSession {
    pub(super) fn manage(&mut self, name: &str, payload: &Value) -> Option<Value> {
        let registry = self.bridge.origin_registry();
        let frame = registry.get_frame_id(payload["endpoint"].as_str()?)?;
        let identity = registry.get_identity(frame)?.identity();
        let accepted = match name {
            "frame.duplicateHello" => {
                !self.bridge.accept_hello(frame) && !self.bridge.is_bound(frame)
            }
            "frame.secondLoad" => self
                .bridge
                .revoke_napplet(frame, NappletRevocationReason::SecondLoad),
            "acl.revoke" => self
                .bridge
                .runtime_mut()
                .revoke(&identity, payload["capability"].as_str()?),
            "acl.grant" => self
                .bridge
                .runtime_mut()
                .grant(&identity, payload["capability"].as_str()?),
            _ => return None,
        };
        Some(json!(accepted))
    }

    pub(super) fn publish(&mut self, name: &str, payload: &Value) -> Option<Vec<ProbeMessage>> {
        let (domain, _) = name.split_once('.')?;
        if domain != "host" && !self.bridge.runtime().has_service(domain) {
            return None;
        }
        match name {
            "host.theme" => {
                let pushes = self.bridge.publish_theme(payload);
                return Some(self.messages(pushes));
            }
            "host.identity" => {
                let pushes = self.bridge.publish_identity_changed(payload.as_str()?);
                return Some(self.messages(pushes));
            }
            "identity.signOut" => self.mocks.get("identity")?.sign_out(),
            "identity.signIn" => self
                .mocks
                .get("identity")?
                .sign_in(&resolve_mock_user(None)),
            "theme.publish" => {
                self.mocks.get("theme")?.set_theme(json!({
                    "colors":{"background":"#000000","text":"#ffffff","primary":"#98c2f0"}
                }))?;
            }
            "keys.press" => {
                self.mocks
                    .get("keys")?
                    .press_key(payload["endpoint"].as_str()?, "Ctrl+Shift+K");
            }
            _ => return None,
        }
        Some(self.drain())
    }
}
