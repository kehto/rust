//! Trusted controls never available to probe code.

use super::KehtoSession;
use super::fixtures;
use crate::ProbeMessage;
use kehto_mocks::{MockService, resolve_mock_user, standard_gamepad};
use kehto_runtime::ServiceHandler;
use kehto_shell::NappletRevocationReason;
use serde_json::{Value, json};

impl KehtoSession {
    pub(super) fn manage(&mut self, name: &str, payload: &Value) -> Option<Value> {
        if name == "backend.calls" {
            let domain = payload.as_str()?;
            return Some(json!(
                self.mocks
                    .get(domain)
                    .map_or(0, |service| service.mock.calls())
            ));
        }
        let registry = self.bridge.origin_registry();
        let frame = registry.get_frame_id(payload["endpoint"].as_str()?)?;
        let origin = registry.get_identity(frame)?;
        let identity = origin.identity();
        let endpoint = registry.get_window_id(frame)?;
        match name {
            "frame.identity" => {
                let entry = self
                    .bridge
                    .runtime()
                    .session_registry()
                    .get_entry_by_window_id(endpoint)?;
                return Some(json!({"dTag":entry.d_tag, "artifactHash":entry.aggregate_hash}));
            }
            "acl.capability" => {
                return Some(json!(
                    kehto_runtime::resolve_capabilities_nap(payload["type"].as_str()?).sender_cap
                ));
            }
            "firewall.block" => {
                let endpoint = endpoint.to_owned();
                let adapter = self.bridge.runtime_mut().legacy_firewall()?;
                adapter.set_policy(&endpoint, kehto_rate_limit::legacy::NappletPolicy::Deny);
                adapter.persist();
                return Some(json!(true));
            }
            "firewall.rejections" if self.scope.is_none() => {
                return Some(json!(self.policy.firewall_rejections(endpoint)));
            }
            "policy.snapshot" => {
                let sent = self
                    .mocks
                    .get(payload["domain"].as_str()?)
                    .map_or(0, |service| service.mock.sent().len());
                return Some(self.policy.snapshot(sent));
            }
            _ => {}
        }
        let accepted = match name {
            "frame.duplicateHello" => {
                !self.bridge.accept_hello(frame) && !self.bridge.is_bound(frame)
            }
            "frame.windowMessage" => self
                .bridge
                .revoke_napplet(frame, NappletRevocationReason::WindowMessage),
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
            _ => {
                let mut service = self.mocks.get(domain)?.clone();
                apply(&mut service, name, payload)?;
            }
        }
        Some(self.drain())
    }
}

fn apply(service: &mut MockService, name: &str, data: &Value) -> Option<()> {
    let endpoint = data["endpoint"].as_str()?;
    let request = &data["payload"];
    let result = &data["subscription"];
    let replies = &data["replies"];
    match name {
        "identity.signOut" => service.sign_out(),
        "identity.signIn" => service.sign_in(&resolve_mock_user(None)),
        "theme.publish" => {
            service.set_theme(json!({
                "colors":{"background":"#000000","text":"#ffffff","primary":"#98c2f0"}
            }))?;
        }
        "keys.press" => {
            service.press_key(endpoint, "Ctrl+Shift+K");
        }
        "media.retire" => {
            service.retire(request["sessionId"].as_str()?, request["reason"].as_str())
        }
        "media.command" => service.command(request["sessionId"].as_str()?, request),
        "notify.action" | "notify.click" | "notify.dismissByUser" => {
            let interaction = match name {
                "notify.action" => json!("conformance-ok"),
                "notify.click" => json!("clicked"),
                _ => json!({"type":"dismissed","reason":"user"}),
            };
            service.interact(result["notificationId"].as_str()?, interaction);
        }
        "relay.inject" | "outbox.inject" => {
            let tag = if name == "relay.inject" {
                "conformance-relay-push"
            } else {
                "conformance-outbox-push"
            };
            service.inject(
                &json!({"kind":1,"content":"subscription event","tags":[["t",tag]]}),
                &resolve_mock_user(None),
            );
        }
        "config.commit" => {
            service.commit(endpoint, request);
        }
        "resource.release" => {
            service.mock.advance_by(1);
        }
        "cvm.notify" => {
            service.emit_notification(
                endpoint,
                fixtures::echo_key(),
                "notifications/tools/list_changed",
                None,
            );
        }
        "cvm.serverRequest" => {
            service.emit_server_request(endpoint, fixtures::echo_key(), "roots/list", None);
        }
        "intent.setDefault" => {
            service.set_default("note", Some("catalog-note-viewer"));
        }
        "serial.receive" => {
            let bytes = serde_json::from_value::<Vec<u8>>(request["data"].clone()).ok()?;
            service.serial_receive(result["session"]["id"].as_str()?, &bytes);
        }
        "ble.notify" => {
            let bytes = serde_json::from_value::<Vec<u8>>(request["data"].clone()).ok()?;
            let target = &crate::CASES
                .iter()
                .find(|item| item.id == "ble/subscribe")?
                .envelope["target"];
            service.ble_notify(
                replies["ble/open"]["session"]["id"].as_str()?,
                target.clone(),
                &bytes,
            );
        }
        "webrtc.peerMessage" => {
            service.webrtc_peer_message(
                replies["webrtc/open-direct"]["session"]["id"].as_str()?,
                request["payload"].clone(),
                None,
            );
        }
        "webrtc.revoke" => service.on_capability_revoked(endpoint, None),
        "dm.receive" => {
            service.receive_dm("bob", request["content"].as_str()?, Some("conv-bob"));
        }
        "fs.externalWrite" => {
            let path = fixtures::sample_path(&request["path"]);
            service.write_file(path.as_str()?, request["text"].as_str()?.as_bytes());
        }
        "gamepad.focusProbe" => service.gamepad_set_focus(Some(endpoint)),
        "gamepad.press" => service.gamepad_press(endpoint, 0, 1, Some(1.0)),
        "gamepad.blur" => service.gamepad_set_focus(None),
        "gamepad.disconnect" => service.gamepad_disconnect(1),
        "gamepad.connect" => service.gamepad_connect(standard_gamepad(1, "reconnected")),
        _ => return None,
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mismatched_host_control_cannot_mutate_another_domain() {
        let mut service = kehto_mocks::create_mock_identity_service(Default::default());
        let initial = service.mock.state();
        let payload = json!({"endpoint":"test"});
        assert_eq!(apply(&mut service, "theme.publish", &payload), None);
        assert_eq!(apply(&mut service, "identity.future", &payload), None);
        assert_eq!(service.mock.state(), initial);
    }
}
