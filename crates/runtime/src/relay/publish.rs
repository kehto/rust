use serde_json::{Value, json};

use super::buffer::{Key, key};
use super::failure::service_call;
use super::handler::{PendingRelayPlan, RelayHandler, RelayService, failure, text};
use super::plan::{CANCELLED, NO_PUBLISH_PLAN, SERVICE_WARNING};
use super::read::TIMEOUT_SECONDS;
use super::{RELAY_SERVICE_UNAVAILABLE, RelayEncryption};
use crate::{ApprovalSignal, RelayOperationPlan};

const RESULT_WARNING: &str = "[KEHTO_COMPAT_RELAY_PUBLISH_RESULT] Return relay.publish.result with ok and error from the relay service. The accepted, message and relay.publish.error forms are deprecated. Warned once per relay handler.";

pub(super) struct PendingPublish {
    pub signal: ApprovalSignal,
    pub deadline: u64,
    encrypted: bool,
    signed: Value,
}

// Settlement, timeout and teardown all retire the service's execution lease.
impl Drop for PendingPublish {
    fn drop(&mut self) {
        self.signal.cancel();
    }
}

impl PendingPublish {
    pub(super) fn result_type(&self) -> &'static str {
        if self.encrypted {
            "relay.publishEncrypted.result"
        } else {
            "relay.publish.result"
        }
    }
}

fn encryption(message: &Value) -> Result<RelayEncryption, String> {
    match message.get("encryption") {
        None => Ok(RelayEncryption::Nip44),
        Some(value) if value == "nip44" => Ok(RelayEncryption::Nip44),
        Some(value) if value == "nip04" => Ok(RelayEncryption::Nip04),
        Some(value) => Err(format!(
            "unsupported encryption scheme: {}",
            value.as_str().unwrap_or("invalid")
        )),
    }
}

impl RelayHandler {
    pub(super) fn prepare_publish(
        &self,
        window: &str,
        message: &mut Value,
    ) -> Result<Option<RelayEncryption>, String> {
        let scheme = if message["type"] == "relay.publishEncrypted" {
            let recipient = text(message, "recipient");
            if recipient.is_empty() {
                return Err("missing recipient".into());
            }
            if recipient.len() != 64 || !recipient.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err("invalid recipient".into());
            }
            let scheme = encryption(message)?;
            let signer = self.options.signer.as_ref().ok_or("no signer configured")?;
            if !signer.can_encrypt(window, scheme) {
                return Err(format!("encryption unavailable: {}", scheme.as_str()));
            }
            message["encryption"] = json!(scheme.as_str());
            Some(scheme)
        } else {
            None
        };
        if !message["event"].is_object() {
            return Err("invalid event template".into());
        }
        // The service acknowledges both operations as relay.publish.result.
        // Never allow concurrent plans to compete for the same response.
        let id = text(message, "id");
        if self.publishes.contains_key(&key(window, id))
            || ["publish", "publishEncrypted"].iter().any(|operation| {
                self.pending
                    .get(&(window.into(), operation, id.into()))
                    .is_some_and(|token| token.strong_count() > 0)
            })
        {
            return Err("publish already pending".into());
        }
        Ok(scheme)
    }

    fn sign_for_publish(
        &mut self,
        request: &PendingRelayPlan,
        signal: &ApprovalSignal,
    ) -> Result<Value, &'static str> {
        let signer = self.options.signer.as_mut().ok_or("no signer configured")?;
        let mut template = request.message["event"].clone();
        let encrypted = request.encryption.is_some();
        if let Some(scheme) = request.encryption {
            // NAP-RELAY #2 at 9f30b35 names NIP-04 as an explicit alternative.
            // Omitting the scheme never permits a silent downgrade from NIP-44.
            let recipient = text(&request.message, "recipient");
            let plaintext = text(&template, "content");
            let ciphertext = signer
                .encrypt(&request.window_id, recipient, scheme, plaintext)
                .map_err(|_| "encryption failed")?;
            if ciphertext.is_empty() || ciphertext == plaintext {
                return Err("encryption failed");
            }
            template["content"] = json!(ciphertext);
        }
        if signal.aborted() {
            return Err(CANCELLED);
        }
        let signed = signer
            .sign_event(&request.window_id, &template)
            .map_err(|_| "event signing failed")?;
        if text(&signed, "id").is_empty() {
            return Err(if encrypted {
                "signEvent returned null"
            } else {
                "signEvent returned no event"
            });
        }
        if encrypted && signed["content"] != template["content"] {
            return Err("encryption failed");
        }
        if !encrypted {
            if let Some(read) = &mut self.get_config_overrides {
                let seconds = read()
                    .replay_window_seconds
                    .unwrap_or(self.options.replay_window_seconds);
                self.replay.set_window_seconds(seconds);
            }
            self.replay.reserve(&signed, (self.options.now)())?;
        }
        Ok(signed)
    }

    pub(super) fn publish(
        &mut self,
        request: PendingRelayPlan,
        plan: RelayOperationPlan,
        signal: ApprovalSignal,
        service: RelayService<'_>,
        send: &mut dyn FnMut(Value),
    ) {
        let signed = match self.sign_for_publish(&request, &signal) {
            Ok(event) => event,
            Err(error) => {
                if !signal.aborted() {
                    send(failure(&request.message, error));
                }
                return;
            }
        };
        let id = text(&request.message, "id");
        let target = key(&request.window_id, id);
        let pending = PendingPublish {
            signal,
            deadline: (self.options.now)().saturating_add(TIMEOUT_SECONDS),
            encrypted: request.encryption.is_some(),
            signed,
        };
        if pending.signal.aborted() {
            if !pending.encrypted {
                self.replay.release(text(&pending.signed, "id"));
            }
            return;
        }
        self.publishes.insert(target.clone(), pending);
        if let Some(handler) = service {
            // Preserve a service's own storage, publisher echo and scoped fan-out.
            let message =
                json!({"type":"relay.publish","id":id,"event":self.publishes[&target].signed});
            let signal = self.publishes[&target].signal.clone();
            let executed = service_call(|| {
                handler.execute_relay_operation(
                    &target.0,
                    &message,
                    &plan,
                    &signal,
                    &mut |response| {
                        if text(&response, "id") == id {
                            self.publish_response(&target, &response, send);
                        }
                    },
                )
            });
            if let Err(reason) = executed {
                self.settle_publish(&target, Err(reason), false, send);
            }
        } else {
            let result = match &mut self.options.relay_pool {
                Some(pool) if pool.is_available() => pool
                    .publish_to_relays(&plan.relay_urls, &self.publishes[&target].signed)
                    .map_err(|_| "publish failed"),
                _ => Err("no relay pool available"),
            };
            self.settle_publish(&target, result, true, send);
        }
    }

    pub(super) fn publish_response(
        &mut self,
        target: &Key,
        response: &Value,
        send: &mut dyn FnMut(Value),
    ) {
        let kind = text(response, "type");
        if !matches!(kind, "relay.publish.result" | "relay.publish.error") {
            return;
        }
        let legacy = kind == "relay.publish.error"
            || response.get("accepted").is_some()
            || response.get("message").is_some();
        if legacy && self.publishes.contains_key(target) {
            self.warn_once(RESULT_WARNING);
        }
        let ok = kind == "relay.publish.result"
            && response
                .get("ok")
                .or_else(|| response.get("accepted"))
                .and_then(Value::as_bool)
                == Some(true);
        let result = if ok {
            Ok(())
        } else {
            Err(response["error"]
                .as_str()
                .or_else(|| response["message"].as_str())
                .unwrap_or("publish failed"))
        };
        if result == Err(NO_PUBLISH_PLAN) && self.publishes.contains_key(target) {
            self.warn_once(SERVICE_WARNING);
        }
        self.settle_publish(target, result, false, send);
    }

    pub(super) fn expire_publish(&mut self, target: &Key, send: &mut dyn FnMut(Value)) {
        self.settle_publish(target, Err(RELAY_SERVICE_UNAVAILABLE), false, send);
    }

    fn settle_publish(
        &mut self,
        target: &Key,
        result: Result<(), &str>,
        local: bool,
        send: &mut dyn FnMut(Value),
    ) {
        let Some(pending) = self.publishes.remove(target) else {
            return;
        };
        let event_id = text(&pending.signed, "id");
        let aborted = pending.signal.aborted();
        if !pending.encrypted {
            if result.is_ok() && !aborted {
                self.replay.commit(event_id, (self.options.now)());
            } else {
                self.replay.release(event_id);
            }
        }
        if aborted {
            return;
        }
        let kind = pending.result_type();
        if let Err(error) = result {
            send(json!({"type":kind,"id":target.1,"ok":false,"error":error}));
            return;
        }
        if local {
            self.local_echo(&target.0, &pending.signed);
        }
        send(
            json!({"type":kind,"id":target.1,"ok":true,"eventId":event_id,"event":pending.signed}),
        );
    }

    fn local_echo(&mut self, sender: &str, signed: &Value) {
        self.refresh_buffer_size();
        let deliveries =
            self.buffer
                .buffer_and_deliver(signed.clone(), Some(sender), |sub, target| {
                    target.is_none_or(|key| {
                        self.pubkeys.get(&sub.window_id).is_some_and(|pk| pk == key)
                    })
                });
        for (window, mut envelope) in deliveries {
            let target = key(&window, text(&envelope, "subId"));
            if let Some(reader) = self
                .reads
                .get(&target)
                .filter(|r| !r.scoped && !r.signal.aborted())
            {
                let signal = reader.signal.clone();
                let mut reply = None;
                self.read_event(&target, envelope["result"].take(), &mut |event| {
                    reply = Some(event)
                });
                if let Some(event) = reply {
                    self.outbox.push((window, signal, event));
                }
            }
        }
    }
}
