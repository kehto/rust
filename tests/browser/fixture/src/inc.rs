//! A private test adapter for the standalone router. The parent retains the
//! structured clone while Rust enqueues control envelopes in delivery order.

use super::Result;
use kehto_nip::VerifiedArtifact;
use kehto_runtime::{IncRuntime, ProjectedIncMessage};
use kehto_shell::{FrameId, PreparedNapplet, ShellBridge, TypedInc};
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Projection {
    slots: HashMap<FrameId, (usize, TypedInc)>,
    router: IncRuntime,
}

impl Projection {
    pub fn prepare(
        &mut self,
        doc: &mut PreparedNapplet,
        artifact: &VerifiedArtifact,
        slot: usize,
        limit: u32,
    ) -> Result<()> {
        let model = TypedInc::new(limit).ok_or("invalid byte ceiling")?;
        // The driver only launches isolated documents. Reuse exactly the
        // domains admitted by the bridge and the original verified bytes.
        let domains = &doc.environment.capabilities.domains;
        doc.srcdoc = model.prepare_srcdoc(artifact, domains, &[], &Default::default())?;
        self.slots.insert(doc.frame_id, (slot, model));
        Ok(())
    }

    pub fn uses(&self, id: FrameId) -> bool {
        self.slots.contains_key(&id)
    }

    pub fn dispatch(
        &mut self,
        bridge: &ShellBridge,
        id: FrameId,
        envelope: &Value,
        payload_bytes: Option<usize>,
    ) -> Result<Value> {
        let origins = bridge.origin_registry();
        let sessions = bridge.runtime().session_registry();
        let token = origins
            .get_window_id(id)
            .filter(|_| bridge.is_bound(id))
            .and_then(|window| sessions.token(window))
            .ok_or("unbound source")?;
        let message = ProjectedIncMessage {
            envelope,
            payload: payload_bytes.as_ref(),
            payload_bytes: payload_bytes.unwrap_or(0),
            max_payload_bytes: self.slots[&id].1.max_payload_bytes() as usize,
        };
        let mut replies = Vec::new();
        self.router.handle_projected_message(
            &token,
            message,
            sessions,
            &|window, cap| {
                sessions
                    .get_entry_by_window_id(window)
                    .is_some_and(|entry| bridge.runtime().check_acl(&entry.identity(), cap))
            },
            &mut |target, message, payload| {
                let receiver = origins
                    .get_frame_id(target.window_id())
                    .filter(|id| bridge.is_bound(*id))
                    .and_then(|id| self.slots.get(&id))
                    .filter(|(_, model)| {
                        payload.is_none_or(|&bytes| bytes <= model.max_payload_bytes() as usize)
                    });
                let Some(&(slot, _)) = receiver else {
                    return false;
                };
                replies
                    .push(json!({"slot":slot, "message":message, "withPayload":payload.is_some()}));
                true
            },
        );
        Ok(Value::Array(replies))
    }

    pub fn retire(&mut self, bridge: &ShellBridge, id: FrameId) -> Vec<Value> {
        let origins = bridge.origin_registry();
        let mut replies = Vec::new();
        if self.slots.remove(&id).is_some()
            && let Some(window) = origins.get_window_id(id)
        {
            for (peer, message) in self.router.retire_endpoint(window) {
                if let Some(target) = origins.get_frame_id(&peer)
                    && bridge.is_bound(target)
                {
                    replies.push(json!({"slot":self.slots[&target].0, "message":message}));
                }
            }
        }
        replies
    }
}
