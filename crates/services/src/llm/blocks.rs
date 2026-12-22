use std::collections::BTreeMap;

use super::{
    LlmPart, LlmResult,
    response::{BAD_CALL, arguments, generated_id, string},
};
use serde::Serialize;
use serde_json::Value;

/// Content type of a streamed fragment.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LlmDeltaBlock {
    /// Visible model output.
    Text,
    /// Display-only reasoning summary.
    Thinking,
    /// A tool argument fragment. Never execute it before the turn completes.
    ToolCall,
}

/// Lifecycle of an individual streamed block.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LlmDeltaEvent {
    /// Allocate a new block.
    Start,
    /// Append the supplied text.
    Delta,
    /// No more fragments belong to this block.
    End,
}

/// One change to display while the authoritative result is pending.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmBlockEvent {
    /// Start, change or close.
    pub event: LlmDeltaEvent,
    /// Kind of output.
    pub block: LlmDeltaBlock,
    /// Zero-based index in start order, shared across all kinds.
    pub block_index: usize,
    /// Present only on tool-call starts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// Tool name, only on starts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Delta payload. A tool delta is a fragment of a JSON object.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

struct Block {
    start: LlmBlockEvent,
    text: String,
    open: bool,
}

impl Block {
    fn event(&self, event: LlmDeltaEvent, text: Option<String>) -> LlmBlockEvent {
        LlmBlockEvent {
            event,
            block: self.start.block,
            block_index: self.start.block_index,
            tool_call_id: None,
            name: None,
            text,
        }
    }
    fn content(&self) -> LlmResult<LlmPart> {
        let text = self.text.clone();
        Ok(match self.start.block {
            LlmDeltaBlock::Text => LlmPart::Text { text },
            LlmDeltaBlock::Thinking => LlmPart::Thinking { text },
            LlmDeltaBlock::ToolCall => LlmPart::ToolCall {
                tool_call_id: self.start.tool_call_id.clone().ok_or(BAD_CALL)?,
                name: self.start.name.clone().ok_or(BAD_CALL)?,
                arguments: arguments(Some(&Value::String(text)))?,
            },
        })
    }
}

#[derive(Default)]
struct PendingCall {
    id: Option<String>,
    fragments: Vec<String>,
}

/// A provider slot does not get a block index until its start event is usable.
/// In particular, some providers send JSON fragments before the tool name.
#[derive(Default)]
pub(super) struct Blocks {
    slots: BTreeMap<String, usize>,
    blocks: Vec<Block>,
    pending: BTreeMap<String, PendingCall>,
    events: Vec<LlmBlockEvent>,
}

impl Blocks {
    fn start(
        &mut self,
        key: &str,
        block: LlmDeltaBlock,
        tool_call_id: Option<String>,
        name: Option<String>,
    ) -> usize {
        let block_index = self.blocks.len();
        let event = LlmBlockEvent {
            event: LlmDeltaEvent::Start,
            block,
            block_index,
            tool_call_id,
            name,
            text: None,
        };
        self.events.push(event.clone());
        self.slots.insert(key.into(), block_index);
        self.blocks.push(Block {
            start: event,
            text: String::new(),
            open: true,
        });
        block_index
    }

    fn delta(&mut self, index: usize, fragment: &str) {
        let block = &mut self.blocks[index];
        if block.open && !fragment.is_empty() {
            block.text.push_str(fragment);
            self.events
                .push(block.event(LlmDeltaEvent::Delta, Some(fragment.into())));
        }
    }

    pub fn append(&mut self, key: &str, kind: LlmDeltaBlock, text: &str) {
        if text.is_empty() {
            return;
        }
        let index = self
            .slots
            .get(key)
            .copied()
            .unwrap_or_else(|| self.start(key, kind, None, None));
        self.delta(index, text);
    }

    pub fn tool_delta(&mut self, key: &str, id: &Value, name: &Value, fragment: &str) {
        if let Some(&index) = self.slots.get(key) {
            self.delta(index, fragment);
            return;
        }
        let mut call = self.pending.remove(key).unwrap_or_default();
        if call.id.is_none() && !string(id).is_empty() {
            call.id = Some(string(id).into());
        }
        let name = string(name);
        if name.is_empty() {
            if !fragment.is_empty() {
                call.fragments.push(fragment.into());
            }
            self.pending.insert(key.into(), call);
            return;
        }
        let id = call.id.unwrap_or_else(generated_id);
        let index = self.start(key, LlmDeltaBlock::ToolCall, Some(id), Some(name.into()));
        for part in call.fragments {
            self.delta(index, &part);
        }
        self.delta(index, fragment);
    }

    pub fn tool_whole(&mut self, key: &str, call: &Value) -> LlmResult<()> {
        if string(&call["name"]).is_empty() {
            return Err(BAD_CALL);
        }
        let body = Value::Object(arguments(call.get("args"))?).to_string();
        self.tool_delta(key, &call["id"], &call["name"], &body);
        self.end(key);
        Ok(())
    }

    fn close(&mut self, index: usize) {
        let block = &self.blocks[index];
        if !block.open {
            return;
        }
        if block.start.block == LlmDeltaBlock::ToolCall && block.text.is_empty() {
            self.delta(index, "{}");
        }
        let block = &mut self.blocks[index];
        block.open = false;
        self.events.push(block.event(LlmDeltaEvent::End, None));
    }

    pub fn end(&mut self, key: &str) {
        if let Some(&index) = self.slots.get(key) {
            self.close(index);
        }
    }
    pub fn close_all(&mut self) {
        for index in 0..self.blocks.len() {
            self.close(index);
        }
    }
    pub fn take_events(&mut self) -> Vec<LlmBlockEvent> {
        std::mem::take(&mut self.events)
    }
    pub fn content(&self, complete: bool) -> LlmResult<Vec<LlmPart>> {
        if complete && !self.pending.is_empty() {
            return Err(BAD_CALL);
        }
        self.blocks
            .iter()
            .filter(|block| complete || block.start.block != LlmDeltaBlock::ToolCall)
            .map(Block::content)
            .collect()
    }
}
