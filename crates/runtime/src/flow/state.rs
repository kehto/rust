use super::{
    FLOW_MAX_BYTES, FLOW_MAX_ERROR_UNITS, FLOW_MAX_TICK, FlowCloseReason as Reason, FlowCommand,
    FlowDecision as Decision, FlowInput, FlowPayload, FlowSpec, budget::Budget,
};
use std::collections::BTreeMap;

pub(super) struct Flow {
    spec: FlowSpec,
    next: u64,
    pending: BTreeMap<String, usize>,
}

impl FlowPayload {
    fn charge(self) -> Result<usize, Reason> {
        match self {
            Self::Invalid => Err(Reason::Invalid),
            Self::Overloaded => Err(Reason::Overloaded),
            Self::Bytes(bytes) if bytes <= FLOW_MAX_BYTES => Ok(bytes),
            _ => Err(Reason::Overloaded),
        }
    }
}

impl Flow {
    pub(super) fn new(spec: FlowSpec) -> Self {
        Self {
            spec,
            pending: BTreeMap::new(),
            next: 0,
        }
    }

    pub(super) fn release(&self, total: &mut usize) {
        *total -= self.pending.values().sum::<usize>();
    }

    pub(super) fn apply(&mut self, command: FlowCommand, budget: &mut Budget) -> Decision {
        let total = &mut budget.pending;
        match command {
            FlowCommand::Pull {
                start,
                length,
                payload,
            } => self.pull(start, length, payload, total),
            FlowCommand::Pending(id) => {
                if self.pending.contains_key(&id) {
                    Decision::Accepted
                } else {
                    Decision::Ignored
                }
            }
            FlowCommand::Cancel(id, _) => self.settle(&id, total),
            FlowCommand::Signal(payload) => {
                if payload
                    .charge()
                    .is_ok_and(|bytes| budget.outgoing.take(crate::session::unix_ms(), bytes))
                {
                    Decision::Accepted
                } else {
                    Decision::Refused
                }
            }
            FlowCommand::Close(reason) => Decision::Closed(reason),
            FlowCommand::Receive(input) => self.receive(input, budget),
            FlowCommand::Open(_) => Decision::Refused,
        }
    }

    fn pull(
        &mut self,
        start: u64,
        length: u64,
        payload: FlowPayload,
        total: &mut usize,
    ) -> Decision {
        if length == 0
            || start.saturating_add(length) > FLOW_MAX_TICK
            || self.pending.len() >= self.spec.capacity as usize
        {
            return Decision::Refused;
        }
        let Ok(bytes) = payload.charge() else {
            return Decision::Refused;
        };
        if bytes > FLOW_MAX_BYTES - *total || self.next == u64::MAX {
            return Decision::Refused;
        }
        self.next += 1;
        let id = self.next.to_string();
        self.pending.insert(id.clone(), bytes);
        *total += bytes;
        Decision::Pulled(id)
    }

    fn settle(&mut self, id: &str, total: &mut usize) -> Decision {
        if let Some(bytes) = self.pending.remove(id) {
            *total -= bytes;
            Decision::Accepted
        } else {
            Decision::Ignored
        }
    }

    fn receive(&mut self, input: FlowInput, budget: &mut Budget) -> Decision {
        match input {
            FlowInput::Close => Decision::Closed(Reason::Closed),
            FlowInput::Invalid => Decision::Closed(Reason::Invalid),
            FlowInput::Signal(payload) => match payload.charge() {
                Ok(bytes) if budget.incoming.take(crate::session::unix_ms(), bytes) => {
                    Decision::Accepted
                }
                Ok(_) => Decision::Closed(Reason::Overloaded),
                Err(reason) => Decision::Closed(reason),
            },
            FlowInput::Result(id, payload) => self.result(&id, budget, || payload),
            FlowInput::Error(id, error) => self.result(&id, budget, || {
                if error.is_empty() {
                    FlowPayload::Invalid
                } else if error.encode_utf16().nth(FLOW_MAX_ERROR_UNITS).is_some() {
                    FlowPayload::Overloaded
                } else {
                    FlowPayload::Bytes(error.len())
                }
            }),
        }
    }

    fn result(
        &mut self,
        id: &str,
        budget: &mut Budget,
        payload: impl FnOnce() -> FlowPayload,
    ) -> Decision {
        if id.is_empty() {
            return Decision::Closed(Reason::Invalid);
        }
        if self.settle(id, &mut budget.pending) == Decision::Ignored {
            return Decision::Ignored;
        }
        match payload().charge() {
            Ok(_) => Decision::Accepted,
            Err(reason) => Decision::Closed(reason),
        }
    }
}
