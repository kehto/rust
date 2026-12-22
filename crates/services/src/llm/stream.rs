use super::{
    LlmBlockEvent,
    LlmDeltaBlock::{self, Text, Thinking},
    LlmFinish::{self, *},
    LlmGeneration,
    LlmProviderProtocol::{self as Protocol, *},
    LlmResult,
    LlmServiceError::{self, ProviderError},
    LlmUsage,
    blocks::Blocks,
    parse_llm_provider_response,
    response::{self, FAILED, NO_COMPLETION, completed, list, marker, reasoning, string},
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

const STREAM_ERROR: LlmServiceError =
    ProviderError("The provider reported an error while streaming.");

/// Incremental decoder for the JSON payloads in one model response stream.
/// Keep a separate accumulator per turn.
pub struct LlmStreamAccumulator {
    protocol: Protocol,
    blocks: Blocks,
    finish: Option<LlmFinish>,
    usage: Option<LlmUsage>,
    refused: bool,
    anthropic_usage: Value,
    gemini_calls: usize,
    terminal: Option<Value>,
    streamed: BTreeSet<String>,
}

/// Start a new stream. Feed each decoded JSON event to
/// [`LlmStreamAccumulator::push`], then call [`LlmStreamAccumulator::finish`].
///
/// ```
/// use kehto_services::llm::*;
/// let mut stream = create_llm_stream_accumulator(LlmProviderProtocol::OpenaiChat);
/// let event = serde_json::json!({"choices":[{"delta":{"content":"hi"},"finish_reason":"stop"}]});
/// let changes = stream.push(&event).unwrap();
/// assert_eq!(changes.len(), 3);
/// assert_eq!(stream.finish().unwrap().finish, LlmFinish::Stop);
/// ```
pub fn create_llm_stream_accumulator(protocol: Protocol) -> LlmStreamAccumulator {
    LlmStreamAccumulator {
        protocol,
        blocks: Blocks::default(),
        finish: None,
        usage: None,
        refused: false,
        anthropic_usage: json!({}),
        gemini_calls: 0,
        terminal: None,
        streamed: BTreeSet::new(),
    }
}

fn index(value: &Value) -> String {
    match value {
        Value::String(value) => value.clone(),
        _ => value.to_string(),
    }
}

impl LlmStreamAccumulator {
    /// Produce the new display events in order. Discard this accumulator on error.
    pub fn push(&mut self, event: &Value) -> LlmResult<Vec<LlmBlockEvent>> {
        match self.protocol {
            OpenaiChat | Gemini if event.get("error").is_some() => return Err(STREAM_ERROR),
            AnthropicMessages | OpenaiResponses if event["type"] == "error" => {
                return Err(STREAM_ERROR);
            }
            OpenaiChat => self.chat(event),
            AnthropicMessages => self.anthropic(event),
            Gemini => self.gemini(event)?,
            OpenaiResponses => self.responses(event)?,
        }
        Ok(self.blocks.take_events())
    }

    /// Return the authoritative generation. Missing completion markers fail
    /// closed. Only fully assembled and parsed tool calls survive.
    pub fn finish(&self) -> LlmResult<LlmGeneration> {
        if self.refused && (self.protocol != OpenaiResponses || self.terminal.is_some()) {
            return Ok(completed(vec![], Refusal, self.usage.clone()));
        }
        if let Some(terminal) = &self.terminal
            && !list(&terminal["output"]).is_empty()
        {
            return parse_llm_provider_response(OpenaiResponses, terminal);
        }
        let finish = self.finish.ok_or(NO_COMPLETION)?;
        let content = self.blocks.content(matches!(finish, Stop | ToolUse))?;
        Ok(completed(content, finish, self.usage.clone()))
    }
    fn tokens(&mut self, usage: &Value) {
        if let Some(usage) = response::usage(self.protocol, usage) {
            self.usage = Some(usage);
        }
    }
    fn mark(&mut self, reason: &Value) {
        self.finish = marker(self.protocol, reason).or(self.finish);
        if self.finish.is_some() {
            self.blocks.close_all();
        }
    }
    fn chat(&mut self, event: &Value) {
        self.tokens(&event["usage"]);
        let choice = &event["choices"][0];
        let delta = &choice["delta"];
        self.refused |= !string(&delta["refusal"]).is_empty();
        self.blocks.append("thinking", Thinking, reasoning(delta));
        self.blocks.append("text", Text, string(&delta["content"]));
        for (position, call) in list(&delta["tool_calls"]).iter().enumerate() {
            let slot = call
                .get("index")
                .filter(|v| !v.is_null())
                .map(index)
                .unwrap_or_else(|| position.to_string());
            let function = &call["function"];
            self.blocks.tool_delta(
                &format!("call:{slot}"),
                &call["id"],
                &function["name"],
                string(&function["arguments"]),
            );
        }
        self.mark(&choice["finish_reason"]);
    }

    fn gemini(&mut self, event: &Value) -> LlmResult<()> {
        self.tokens(&event["usageMetadata"]);
        self.refused |= event["promptFeedback"]["blockReason"].is_string();
        let candidate = &event["candidates"][0];
        for part in list(&candidate["content"]["parts"]) {
            let call = &part["functionCall"];
            if call.is_object() {
                self.gemini_calls += 1;
                self.blocks
                    .tool_whole(&format!("call:{}", self.gemini_calls), call)?;
            } else if part["thought"] == true {
                self.blocks
                    .append("thinking", Thinking, string(&part["text"]));
            } else {
                self.blocks.append("text", Text, string(&part["text"]));
            }
        }
        self.mark(&candidate["finishReason"]);
        Ok(())
    }

    fn anthropic(&mut self, event: &Value) {
        let key = index(&event["index"]);
        let delta = &event["delta"];
        match string(&event["type"]) {
            "message_start" | "message_delta" => {
                let usage = if event["type"] == "message_start" {
                    &event["message"]["usage"]
                } else {
                    self.finish = marker(AnthropicMessages, &delta["stop_reason"]).or(self.finish);
                    &event["usage"]
                };
                if let Some(fields) = usage.as_object() {
                    for (field, value) in fields {
                        self.anthropic_usage[field] = value.clone();
                    }
                    self.usage = response::usage(AnthropicMessages, &self.anthropic_usage);
                }
            }
            "content_block_start" => {
                let part = &event["content_block"];
                if part["type"] == "tool_use" {
                    self.blocks.tool_delta(&key, &part["id"], &part["name"], "");
                }
            }
            "content_block_delta" => match string(&delta["type"]) {
                "text_delta" => self.blocks.append(&key, Text, string(&delta["text"])),
                "thinking_delta" => self
                    .blocks
                    .append(&key, Thinking, string(&delta["thinking"])),
                "input_json_delta" => self.blocks.tool_delta(
                    &key,
                    &Value::Null,
                    &Value::Null,
                    string(&delta["partial_json"]),
                ),
                _ => {}
            },
            "content_block_stop" => self.blocks.end(&key),
            "message_stop" => self.blocks.close_all(),
            _ => {}
        }
    }

    fn fragment(&mut self, key: &str, kind: LlmDeltaBlock, text: &str, last: bool) {
        if !text.is_empty() && (!last || !self.streamed.contains(key)) {
            self.streamed.insert(key.into());
            self.blocks.append(key, kind, text);
        }
        if last {
            self.blocks.end(key);
        }
    }
    fn item_done(&mut self, slot: &str, item: &Value) {
        match string(&item["type"]) {
            "function_call" => {
                let key = format!("call:{slot}");
                let args = if self.streamed.insert(key.clone()) {
                    string(&item["arguments"])
                } else {
                    ""
                };
                self.blocks
                    .tool_delta(&key, &item["call_id"], &item["name"], args);
                self.blocks.end(&key);
            }
            "reasoning" => {
                for (field, kind) in [("summary", "summary"), ("content", "reasoning")] {
                    for (i, part) in list(&item[field]).iter().enumerate() {
                        self.fragment(
                            &format!("{kind}:{slot}:{i}"),
                            Thinking,
                            string(&part["text"]),
                            true,
                        );
                    }
                }
            }
            "message" => {
                for (i, part) in list(&item["content"]).iter().enumerate() {
                    if part["type"] == "refusal" {
                        self.refused = true;
                    }
                    if part["type"] == "output_text" {
                        self.fragment(
                            &format!("text:{slot}:{i}"),
                            Text,
                            string(&part["text"]),
                            true,
                        );
                    }
                }
            }
            _ => {}
        }
    }
    fn responses(&mut self, event: &Value) -> LlmResult<()> {
        let slot = index(&event["output_index"]);
        let kind = string(&event["type"]);
        match kind {
            "response.failed" => return Err(FAILED),
            "response.output_item.added" => {
                let item = &event["item"];
                if item["type"] == "function_call" {
                    self.blocks.tool_delta(
                        &format!("call:{slot}"),
                        &item["call_id"],
                        &item["name"],
                        "",
                    );
                }
            }
            "response.function_call_arguments.delta" => {
                let key = format!("call:{slot}");
                let delta = string(&event["delta"]);
                if !delta.is_empty() {
                    self.streamed.insert(key.clone());
                }
                self.blocks
                    .tool_delta(&key, &Value::Null, &Value::Null, delta);
            }
            "response.refusal.delta" => self.refused = true,
            "response.output_item.done" => self.item_done(&slot, &event["item"]),
            "response.completed" | "response.incomplete" => {
                let mut terminal = event["response"]
                    .as_object()
                    .cloned()
                    .map(Value::Object)
                    .unwrap_or_else(|| json!({}));
                if !terminal["status"].is_string() {
                    terminal["status"] = json!(if kind == "response.completed" {
                        "completed"
                    } else {
                        "incomplete"
                    });
                }
                self.tokens(&terminal["usage"]);
                self.finish = marker(OpenaiResponses, &terminal);
                self.terminal = Some(terminal);
                self.blocks.close_all();
            }
            _ => self.text_delta(kind, &slot, event),
        }
        Ok(())
    }
    fn text_delta(&mut self, kind: &str, slot: &str, event: &Value) {
        let (prefix, last) = match kind.rsplit_once('.') {
            Some((prefix, "done")) => (prefix, true),
            Some((prefix, "delta")) => (prefix, false),
            _ => return,
        };
        let (field, kind, index_field) = match prefix {
            "response.output_text" => ("text", Text, "content_index"),
            "response.reasoning_text" => ("reasoning", Thinking, "content_index"),
            "response.reasoning_summary_text" => ("summary", Thinking, "summary_index"),
            _ => return,
        };
        let key = format!("{field}:{slot}:{}", index(&event[index_field]));
        let fragment = string(&event[if last { "text" } else { "delta" }]);
        self.fragment(&key, kind, fragment, last);
    }
}
