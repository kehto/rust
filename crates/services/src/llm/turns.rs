use super::{LlmMessage, LlmPart, LlmResult, LlmRole, LlmServiceError::Unsupported};
use serde_json::{Value, json};

const TOOL_FAILED: &str = "Tool execution failed.";
const NO_TURNS: &str = "This provider requires at least one user or assistant message.";
const UNSUPPORTED_PART: &str = "This provider mapping does not accept this content part.";

pub(super) struct Turn<'a> {
    pub message: &'a LlmMessage,
    pub parts: Vec<&'a LlmPart>,
}

impl<'a> Turn<'a> {
    pub fn from_message(message: &'a LlmMessage) -> Option<Self> {
        let parts: Vec<_> = message
            .content
            .iter()
            .filter(|item| !matches!(item, LlmPart::Thinking { .. }))
            .collect();
        (!parts.is_empty()).then_some(Self { message, parts })
    }

    pub fn has_calls(&self) -> bool {
        self.parts
            .iter()
            .any(|p| matches!(p, LlmPart::ToolCall { .. }))
    }

    fn has_image(&self) -> bool {
        self.parts
            .iter()
            .any(|p| matches!(p, LlmPart::Image { .. }))
    }

    fn texts(&self) -> LlmResult<Vec<&str>> {
        self.parts
            .iter()
            .map(|p| match p {
                LlmPart::Text { text } => Ok(text.as_str()),
                _ => Err(Unsupported(UNSUPPORTED_PART)),
            })
            .collect()
    }
    fn tool_text(&self) -> LlmResult<Value> {
        if self.has_image() {
            return Err(Unsupported(
                "This provider does not accept images in tool results.",
            ));
        }
        let mut texts = self.texts()?;
        if self.message.is_error {
            texts.insert(0, TOOL_FAILED);
        }
        Ok(json!(texts.join("\n")))
    }
}

pub(super) fn split_system<'a>(messages: &'a [Turn<'a>]) -> LlmResult<(String, Vec<&'a Turn<'a>>)> {
    let mut system = Vec::new();
    let mut turns = Vec::new();
    for message in messages {
        if message.message.role != LlmRole::System {
            turns.push(message);
        } else {
            if message.has_image() {
                return Err(Unsupported(
                    "This provider does not accept images in system messages.",
                ));
            }
            system.push(message.texts()?.concat());
        }
    }
    Ok((system.join("\n"), turns))
}

fn data_url(mime_type: &str, data: &str) -> String {
    format!("data:{mime_type};base64,{data}")
}

pub(super) fn chat(turn: &Turn<'_>) -> LlmResult<Value> {
    let message = turn.message;
    if message.role == LlmRole::ToolResult {
        return Ok(
            json!({"role":"tool","tool_call_id":message.tool_call_id,"content":turn.tool_text()?}),
        );
    }
    let mut calls = Vec::new();
    let mut text = String::new();
    let mut content = Vec::new();
    let images = turn.has_image();
    for part in &turn.parts {
        match part {
            LlmPart::Text { text: piece } if images => {
                content.push(json!({"type":"text","text":piece}))
            }
            LlmPart::Text { text: piece } => text.push_str(piece),
            LlmPart::Image { mime_type, data } => content
                .push(json!({"type":"image_url","image_url":{"url":data_url(mime_type,data)}})),
            LlmPart::ToolCall {
                tool_call_id,
                name,
                arguments,
            } if message.role == LlmRole::Assistant => {
                calls.push(json!({"id":tool_call_id,"type":"function","function":{"name":name,"arguments":json!(arguments).to_string()}}));
            }
            _ => return Err(Unsupported(UNSUPPORTED_PART)),
        }
    }
    let content = if images {
        Value::Array(content)
    } else if calls.len() == turn.parts.len() {
        Value::Null
    } else {
        Value::String(text)
    };
    let mut output = json!({"role":message.role,"content":content});
    if !calls.is_empty() {
        output["tool_calls"] = Value::Array(calls);
    }
    Ok(output)
}

fn response_content(turn: &Turn<'_>) -> LlmResult<Vec<Value>> {
    turn.parts
        .iter()
        .map(|part| match part {
            LlmPart::Text { text } => Ok(json!({"type":"input_text","text":text})),
            LlmPart::Image { mime_type, data } => Ok(
                json!({"type":"input_image","image_url":data_url(mime_type,data),"detail":"auto"}),
            ),
            _ => Err(Unsupported(UNSUPPORTED_PART)),
        })
        .collect()
}

fn assistant_items(
    turn: &Turn<'_>,
    namespace: Option<&str>,
    items: &mut Vec<Value>,
) -> LlmResult<()> {
    let mut text = String::new();
    let flush = |text: &mut String, items: &mut Vec<Value>| {
        if !text.is_empty() {
            items.push(json!({"type":"message","role":"assistant","content":text}));
            text.clear();
        }
    };
    for part in &turn.parts {
        match part {
            LlmPart::Text { text: piece } => text.push_str(piece),
            LlmPart::ToolCall {
                tool_call_id,
                name,
                arguments,
            } => {
                flush(&mut text, items);
                let mut item = json!({"type":"function_call","call_id":tool_call_id,"name":name,"arguments":json!(arguments).to_string()});
                if let Some(namespace) = namespace {
                    item["namespace"] = json!(namespace);
                }
                items.push(item);
            }
            _ => {
                return Err(Unsupported(
                    "This provider does not accept images in assistant messages.",
                ));
            }
        }
    }
    flush(&mut text, items);
    Ok(())
}

pub(super) fn responses(turns: &[&Turn<'_>], namespace: Option<&str>) -> LlmResult<Vec<Value>> {
    let mut items = Vec::new();
    for turn in turns {
        match turn.message.role {
            LlmRole::Assistant => assistant_items(turn, namespace, &mut items)?,
            LlmRole::ToolResult => {
                let output = if turn.has_image() {
                    let mut parts = response_content(turn)?;
                    if turn.message.is_error {
                        parts.insert(0, json!({"type":"input_text","text":TOOL_FAILED}));
                    }
                    Value::Array(parts)
                } else {
                    turn.tool_text()?
                };
                items.push(json!({"type":"function_call_output","call_id":turn.message.tool_call_id,"output":output}));
            }
            _ => items
                .push(json!({"type":"message","role":"user","content":response_content(turn)?})),
        }
    }
    if items.is_empty() {
        return Err(Unsupported(NO_TURNS));
    }
    Ok(items)
}

fn anthropic_content(turn: &Turn<'_>) -> LlmResult<Vec<Value>> {
    let mut parts = Vec::new();
    for part in &turn.parts {
        let block = match part {
            LlmPart::Text { text } => json!({"type":"text","text":text}),
            LlmPart::Image { mime_type, data } => {
                json!({"type":"image","source":{"type":"base64","media_type":mime_type,"data":data}})
            }
            LlmPart::ToolCall {
                tool_call_id,
                name,
                arguments,
            } if turn.message.role != LlmRole::ToolResult => {
                json!({"type":"tool_use","id":tool_call_id,"name":name,"input":arguments})
            }
            _ => return Err(Unsupported(UNSUPPORTED_PART)),
        };
        parts.push(block);
    }
    if turn.message.role != LlmRole::ToolResult {
        return Ok(parts);
    }
    let mut result =
        json!({"type":"tool_result","tool_use_id":turn.message.tool_call_id,"content":parts});
    if turn.message.is_error {
        result["is_error"] = json!(true);
    }
    Ok(vec![result])
}

pub(super) fn anthropic(turns: &[&Turn<'_>]) -> LlmResult<Vec<Value>> {
    if turns
        .first()
        .is_none_or(|t| t.message.role != LlmRole::User)
    {
        return Err(Unsupported(
            "This provider requires the first non-system message to come from the user.",
        ));
    }
    let mut merged = Vec::<Value>::new();
    for turn in turns {
        let role = if turn.message.role == LlmRole::Assistant {
            "assistant"
        } else {
            "user"
        };
        let content = anthropic_content(turn)?;
        if let Some(previous) = merged.last_mut().filter(|m| m["role"] == role) {
            previous["content"]
                .as_array_mut()
                .expect("content array")
                .extend(content);
        } else {
            merged.push(json!({"role":role,"content":content}));
        }
    }
    Ok(merged)
}

pub(super) fn gemini(turns: &[&Turn<'_>]) -> LlmResult<Vec<Value>> {
    if turns.is_empty() {
        return Err(Unsupported(NO_TURNS));
    }
    let mut contents = Vec::new();
    let mut order = Vec::<&str>::new();
    let mut turns = turns.iter().copied().peekable();
    while let Some(turn) = turns.next() {
        if turn.message.role == LlmRole::ToolResult {
            let mut group = vec![turn];
            while let Some(result) = turns.next_if(|item| item.message.role == LlmRole::ToolResult)
            {
                group.push(result);
            }
            group.sort_by_key(|item| {
                order
                    .iter()
                    .position(|name| Some(*name) == item.message.tool_call_id.as_deref())
            });
            let parts=group.into_iter().map(|result|{
                Ok(json!({"functionResponse":{"name":result.message.tool_name,"response":{"output":result.tool_text()?}}}))
            }).collect::<LlmResult<Vec<_>>>()?;
            contents.push(json!({"role":"user","parts":parts}));
            continue;
        }
        let assistant = turn.message.role == LlmRole::Assistant;
        if assistant {
            order.clear();
        }
        let mut parts = Vec::new();
        for part in &turn.parts {
            let part = match part {
                LlmPart::Text { text } => json!({"text":text}),
                LlmPart::Image { mime_type, data } => {
                    json!({"inlineData":{"mimeType":mime_type,"data":data}})
                }
                LlmPart::ToolCall {
                    name,
                    arguments,
                    tool_call_id,
                } if assistant => {
                    order.push(tool_call_id);
                    json!({"functionCall":{"name":name,"args":arguments}})
                }
                _ => return Err(Unsupported(UNSUPPORTED_PART)),
            };
            parts.push(part);
        }
        let role = if assistant { "model" } else { "user" };
        contents.push(json!({"role":role,"parts":parts}));
    }
    Ok(contents)
}
