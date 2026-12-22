use serde_json::{Map, Value};
use uuid::Uuid;

use super::{
    LlmFinish::{self, *},
    LlmGeneration, LlmPart,
    LlmProviderProtocol::{self as Protocol, *},
    LlmResult,
    LlmServiceError::{self, ProviderError},
    LlmUsage,
};

pub(super) const BAD_CALL: LlmServiceError =
    ProviderError("The provider returned an invalid tool call.");
pub(super) const FAILED: LlmServiceError =
    ProviderError("The provider reported a failed response.");
pub(super) const NO_COMPLETION: LlmServiceError =
    ProviderError("The provider response had no recognised completion marker.");

pub(super) fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}
pub(super) fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

pub(super) fn generated_id() -> String {
    format!("call_{}", Uuid::new_v4())
}

pub(super) fn arguments(value: Option<&Value>) -> LlmResult<Map<String, Value>> {
    match value {
        None => Ok(Map::new()),
        Some(Value::String(s)) if s.is_empty() => Ok(Map::new()),
        Some(Value::String(s)) => serde_json::from_str(s).map_err(|_| BAD_CALL),
        Some(Value::Object(args)) => Ok(args.clone()),
        _ => Err(BAD_CALL),
    }
}

fn push_call(
    content: &mut Vec<LlmPart>,
    id: &Value,
    name: &Value,
    args: Option<&Value>,
) -> LlmResult<()> {
    let name = name.as_str().filter(|s| !s.is_empty()).ok_or(BAD_CALL)?;
    let tool_call_id = id
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(generated_id);
    content.push(LlmPart::ToolCall {
        tool_call_id,
        name: name.into(),
        arguments: arguments(args)?,
    });
    Ok(())
}

pub(super) fn usage(protocol: Protocol, usage: &Value) -> Option<LlmUsage> {
    let (input, output, read, write, thinking) = match protocol {
        OpenaiChat => (
            &usage["prompt_tokens"],
            &usage["completion_tokens"],
            &usage["prompt_tokens_details"]["cached_tokens"],
            &Value::Null,
            &usage["completion_tokens_details"]["reasoning_tokens"],
        ),
        OpenaiResponses => (
            &usage["input_tokens"],
            &usage["output_tokens"],
            &usage["input_tokens_details"]["cached_tokens"],
            &usage["input_tokens_details"]["cache_write_tokens"],
            &usage["output_tokens_details"]["reasoning_tokens"],
        ),
        AnthropicMessages => (
            &usage["input_tokens"],
            &usage["output_tokens"],
            &usage["cache_read_input_tokens"],
            &usage["cache_creation_input_tokens"],
            &Value::Null,
        ),
        Gemini => (
            &usage["promptTokenCount"],
            &usage["candidatesTokenCount"],
            &usage["cachedContentTokenCount"],
            &Value::Null,
            &usage["thoughtsTokenCount"],
        ),
    };
    Some(LlmUsage {
        input_tokens: input.as_u64()?,
        output_tokens: output.as_u64()?,
        cache_read_tokens: read.as_u64(),
        cache_write_tokens: write.as_u64(),
        reasoning_tokens: thinking.as_u64(),
    })
}

pub(super) fn marker(protocol: Protocol, value: &Value) -> Option<LlmFinish> {
    match (protocol, string(value)) {
        (OpenaiChat, "stop")
        | (AnthropicMessages, "end_turn" | "stop_sequence")
        | (Gemini, "STOP") => Some(Stop),
        (OpenaiChat, "length") | (AnthropicMessages, "max_tokens") | (Gemini, "MAX_TOKENS") => {
            Some(Length)
        }
        (OpenaiChat, "tool_calls" | "function_call") | (AnthropicMessages, "tool_use") => {
            Some(ToolUse)
        }
        (OpenaiChat, "content_filter")
        | (AnthropicMessages, "refusal")
        | (
            Gemini,
            "SAFETY" | "RECITATION" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII" | "IMAGE_SAFETY",
        ) => Some(Refusal),
        (OpenaiResponses, _) => match string(&value["status"]) {
            "completed" => Some(Stop),
            "incomplete" => match string(&value["incomplete_details"]["reason"]) {
                "max_output_tokens" => Some(Length),
                "content_filter" => Some(Refusal),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn completed(
    mut content: Vec<LlmPart>,
    mut finish: LlmFinish,
    usage: Option<LlmUsage>,
) -> LlmGeneration {
    let call = |part: &LlmPart| matches!(part, LlmPart::ToolCall { .. });
    if matches!(finish, Length | Refusal) {
        content.retain(|p| !call(p));
    } else if finish == Stop && content.iter().any(call) {
        finish = ToolUse;
    }
    LlmGeneration {
        content,
        finish,
        usage,
    }
}

pub(super) fn reasoning(value: &Value) -> &str {
    value["reasoning_content"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| string(&value["reasoning"]))
}

fn push_text(content: &mut Vec<LlmPart>, value: &str, thinking: bool, merge: bool) {
    if value.is_empty() {
        return;
    }
    if merge && let Some(previous) = content.last_mut() {
        match previous {
            LlmPart::Text { text } if !thinking => {
                text.push_str(value);
                return;
            }
            LlmPart::Thinking { text } if thinking => {
                text.push_str(value);
                return;
            }
            _ => {}
        }
    }
    let text = value.into();
    content.push(if thinking {
        LlmPart::Thinking { text }
    } else {
        LlmPart::Text { text }
    });
}

fn chat(root: &Value) -> LlmResult<LlmGeneration> {
    let choice = &root["choices"][0];
    let message = &choice["message"];
    if !message.is_object() {
        return Err(ProviderError(
            "The provider response had no completion choice.",
        ));
    }
    let tokens = usage(OpenaiChat, &root["usage"]);
    let mut content = Vec::new();
    if !string(&message["refusal"]).is_empty() {
        return Ok(completed(content, Refusal, tokens));
    }
    let finish = marker(OpenaiChat, &choice["finish_reason"]).ok_or(NO_COMPLETION)?;
    push_text(&mut content, reasoning(message), true, false);
    push_text(&mut content, string(&message["content"]), false, false);
    if matches!(finish, Stop | ToolUse) {
        for call in list(&message["tool_calls"]) {
            let function = &call["function"];
            push_call(
                &mut content,
                &call["id"],
                &function["name"],
                function.get("arguments"),
            )?;
        }
    }
    Ok(completed(content, finish, tokens))
}

fn responses(root: &Value) -> LlmResult<LlmGeneration> {
    let output = root["output"]
        .as_array()
        .ok_or(ProviderError("The provider response had no output items."))?;
    if root["status"] == "failed" {
        return Err(FAILED);
    }
    let tokens = usage(OpenaiResponses, &root["usage"]);
    let finish = marker(OpenaiResponses, root);
    let mut content = Vec::new();
    for item in output {
        match string(&item["type"]) {
            "function_call" if matches!(finish, Some(Stop | ToolUse)) => push_call(
                &mut content,
                &item["call_id"],
                &item["name"],
                item.get("arguments"),
            )?,
            "reasoning" => {
                for part in list(&item["summary"]).iter().chain(list(&item["content"])) {
                    push_text(&mut content, string(&part["text"]), true, false);
                }
            }
            "message" => {
                for part in list(&item["content"]) {
                    match string(&part["type"]) {
                        "refusal" => return Ok(completed(vec![], Refusal, tokens)),
                        "output_text" => {
                            push_text(&mut content, string(&part["text"]), false, false)
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    Ok(completed(content, finish.ok_or(NO_COMPLETION)?, tokens))
}

fn anthropic(root: &Value) -> LlmResult<LlmGeneration> {
    let parts = root["content"].as_array().ok_or(ProviderError(
        "The provider response had no content blocks.",
    ))?;
    let finish = marker(AnthropicMessages, &root["stop_reason"]).ok_or(NO_COMPLETION)?;
    let mut content = Vec::new();
    for part in parts {
        match string(&part["type"]) {
            "text" => push_text(&mut content, string(&part["text"]), false, true),
            "thinking" => push_text(&mut content, string(&part["thinking"]), true, false),
            "tool_use" if matches!(finish, Stop | ToolUse) => {
                push_call(&mut content, &part["id"], &part["name"], part.get("input"))?
            }
            _ => {}
        }
    }
    Ok(completed(
        content,
        finish,
        usage(AnthropicMessages, &root["usage"]),
    ))
}

fn gemini(root: &Value) -> LlmResult<LlmGeneration> {
    let tokens = usage(Gemini, &root["usageMetadata"]);
    if root["promptFeedback"]["blockReason"].is_string() {
        return Ok(completed(vec![], Refusal, tokens));
    }
    let candidate = &root["candidates"][0];
    if !candidate.is_object() {
        return Err(ProviderError("The provider response had no candidate."));
    }
    let finish = marker(Gemini, &candidate["finishReason"]).ok_or(NO_COMPLETION)?;
    let mut content = Vec::new();
    for part in list(&candidate["content"]["parts"]) {
        let call = &part["functionCall"];
        if !call.is_object() {
            push_text(
                &mut content,
                string(&part["text"]),
                part["thought"] == true,
                true,
            );
        } else if matches!(finish, Stop | ToolUse) {
            push_call(&mut content, &call["id"], &call["name"], call.get("args"))?;
        }
    }
    Ok(completed(content, finish, tokens))
}

/// Normalize a single buffered provider reply. Unknown terminal markers and
/// malformed completed calls fail closed. Truncated calls are never executable.
///
/// ```
/// use kehto_services::llm::*;
/// let response = serde_json::json!({"choices":[{"message":{"content":"Yes"},"finish_reason":"stop"}]});
/// let answer = parse_llm_provider_response(LlmProviderProtocol::OpenaiChat, &response).unwrap();
/// assert_eq!(answer.finish, LlmFinish::Stop);
/// ```
pub fn parse_llm_provider_response(protocol: Protocol, json: &Value) -> LlmResult<LlmGeneration> {
    match protocol {
        OpenaiChat => chat(json),
        OpenaiResponses => responses(json),
        AnthropicMessages => anthropic(json),
        Gemini => gemini(json),
    }
}
