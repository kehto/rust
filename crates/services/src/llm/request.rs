use std::collections::BTreeMap;
use std::fmt::Write;

use super::{
    LlmCredentialHeader as Header, LlmFormat, LlmGenerationRequest, LlmHttpRequest,
    LlmProviderEndpoint,
    LlmProviderProtocol::{self as Protocol, *},
    LlmProviderRequestOptions, LlmResult, LlmRole,
    LlmServiceError::Unsupported,
    LlmToolChoice, LlmToolChoiceMode,
    turns::{self, Turn},
};
use serde_json::{Value, json};

const JSON_INSTRUCTION: &str = "Respond with a single JSON object and no other text.";

fn headers(endpoint: &LlmProviderEndpoint) -> BTreeMap<String, String> {
    let mut headers = BTreeMap::from([("content-type".into(), "application/json".into())]);
    if endpoint.protocol == AnthropicMessages {
        headers.insert("anthropic-version".into(), "2023-06-01".into());
        headers.insert(
            "anthropic-dangerous-direct-browser-access".into(),
            "true".into(),
        );
    }
    headers.extend(endpoint.headers.clone());
    if let Some(key) = endpoint.credential.as_ref().filter(|s| !s.is_empty()) {
        let default = match endpoint.protocol {
            AnthropicMessages => Header::XApiKey,
            Gemini => Header::XGoogApiKey,
            _ => Header::AuthorizationBearer,
        };
        let (header, value) = match endpoint.credential_header.unwrap_or(default) {
            Header::AuthorizationBearer => ("authorization", format!("Bearer {key}")),
            Header::ApiKey => ("api-key", key.clone()),
            Header::XApiKey => ("x-api-key", key.clone()),
            Header::XGoogApiKey => ("x-goog-api-key", key.clone()),
        };
        headers.retain(|name, _| !name.eq_ignore_ascii_case(header));
        headers.insert(header.into(), value);
    }
    headers
}

fn url(endpoint: &LlmProviderEndpoint, stream: bool) -> String {
    let base = endpoint.base_url.trim_end_matches('/');
    match endpoint.protocol {
        OpenaiChat => format!("{base}/chat/completions"),
        OpenaiResponses => format!("{base}/responses"),
        AnthropicMessages => format!("{base}/messages"),
        Gemini => {
            // Match encodeURIComponent. In particular a model identifier never adds a path segment.
            let mut model = String::new();
            for byte in endpoint.model.bytes() {
                if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
                    model.push(byte as char);
                } else {
                    write!(model, "%{byte:02X}").expect("write to string");
                }
            }
            let action = if stream {
                "streamGenerateContent?alt=sse"
            } else {
                "generateContent"
            };
            format!("{base}/models/{model}:{action}")
        }
    }
}

fn opaque_reasoning(endpoint: &LlmProviderEndpoint) -> bool {
    endpoint.requires_opaque_reasoning.unwrap_or_else(|| {
        let model = endpoint
            .model
            .strip_prefix("models/")
            .unwrap_or(&endpoint.model);
        endpoint.protocol == Gemini
            && model.strip_prefix("gemini-").is_some_and(|version| {
                let mut digits = version.bytes().take_while(u8::is_ascii_digit);
                digits
                    .next()
                    .is_some_and(|n| n >= b'3' || digits.next().is_some())
            })
    })
}

fn check_limits(
    endpoint: &LlmProviderEndpoint,
    request: &LlmGenerationRequest,
    messages: &[Turn<'_>],
    limit: Option<u64>,
) -> LlmResult<()> {
    let calls = messages.iter().any(Turn::has_calls);
    if calls && opaque_reasoning(endpoint) {
        return Err(Unsupported(
            "This model needs reasoning state that the conversation cannot carry.",
        ));
    }
    if let Some(temp) = request.temperature {
        let anthropic = endpoint.protocol == AnthropicMessages;
        let ceiling = if anthropic { 1.0 } else { 2.0 };
        if !(0.0..=ceiling).contains(&temp) {
            return Err(Unsupported(if anthropic {
                "This provider accepts a temperature between 0 and 1."
            } else {
                "This provider accepts a temperature between 0 and 2."
            }));
        }
    }
    if messages.is_empty() {
        return Err(Unsupported(
            "Nothing remains to send once display-only thinking is omitted.",
        ));
    }
    if endpoint.always_streams() {
        if limit.is_some() {
            return Err(Unsupported(
                "This route does not accept an output token limit.",
            ));
        }
        if request.temperature.is_some() {
            return Err(Unsupported(
                "This route does not accept a sampling temperature.",
            ));
        }
        if matches!(request.tool_choice, Some(LlmToolChoice::Named { .. })) {
            return Err(Unsupported("This route cannot force a named tool."));
        }
        if request.tools.is_empty() && calls {
            return Err(Unsupported(
                "This route needs tool definitions to continue a conversation that contains tool calls.",
            ));
        }
    }
    if endpoint.protocol == AnthropicMessages
        && request.tools.is_empty()
        && (calls
            || messages
                .iter()
                .any(|t| t.message.role == LlmRole::ToolResult))
    {
        return Err(Unsupported(
            "This provider needs tool definitions to continue a conversation that contains tool calls.",
        ));
    }
    Ok(())
}

fn tool_choice(protocol: Protocol, choice: &LlmToolChoice) -> Value {
    use LlmToolChoice::{Mode, Named};
    use LlmToolChoiceMode::{Auto, None, Required};
    match protocol {
        OpenaiChat => match choice {
            Mode(mode) => json!(mode),
            Named { name } => json!({"type":"function","function":{"name":name}}),
        },
        OpenaiResponses => match choice {
            Mode(mode) => json!(mode),
            Named { name } => json!({"type":"function","name":name}),
        },
        AnthropicMessages => match choice {
            Mode(Required) => json!({"type":"any"}),
            Mode(mode) => json!({"type":mode}),
            Named { name } => json!({"type":"tool","name":name}),
        },
        Gemini => {
            let config = match choice {
                Mode(Auto) => json!({"mode":"AUTO"}),
                Mode(None) => json!({"mode":"NONE"}),
                Mode(Required) => json!({"mode":"ANY"}),
                Named { name } => json!({"mode":"ANY","allowedFunctionNames":[name]}),
            };
            json!({"functionCallingConfig":config})
        }
    }
}

fn attach_tools(
    endpoint: &LlmProviderEndpoint,
    request: &LlmGenerationRequest,
    body: &mut Value,
    namespace: Option<(&str, &str)>,
) {
    if request.tools.is_empty() {
        return;
    }
    let schema = match endpoint.protocol {
        AnthropicMessages => "input_schema",
        Gemini => "parametersJsonSchema",
        _ => "parameters",
    };
    let tools: Vec<_> = request
        .tools
        .iter()
        .map(|tool| {
            let mut item = json!({"name":tool.name});
            if let Some(description) = &tool.description {
                item["description"] = json!(description);
            }
            item[schema] = tool.parameters.clone().map(Value::Object).unwrap_or_else(
                || json!({"type":"object","properties":{},"additionalProperties":false}),
            );
            match endpoint.protocol {
                OpenaiChat => json!({"type":"function","function":item}),
                OpenaiResponses => {
                    item["type"] = json!("function");
                    item["strict"] = json!(false);
                    item
                }
                _ => item,
            }
        })
        .collect();
    body["tools"] = if let Some((name, description)) = namespace {
        json!([{"type":"namespace","name":name,"description":description,"tools":tools}])
    } else if endpoint.protocol == Gemini {
        json!([{"functionDeclarations":tools}])
    } else {
        Value::Array(tools)
    };
    if let Some(choice) = &request.tool_choice {
        let field = if endpoint.protocol == Gemini {
            "toolConfig"
        } else {
            "tool_choice"
        };
        body[field] = tool_choice(endpoint.protocol, choice);
    }
}

/// Convert the next host-owned turn into one provider-specific HTTP request.
/// Never pass caller-selected URLs or credentials to a privileged HTTP client.
///
/// ```
/// use kehto_services::llm::*;
/// let model = LlmProviderEndpoint::new(LlmProviderProtocol::OpenaiChat, "http://127.0.0.1:11434/v1", "llama3.2");
/// let request = LlmGenerationRequest {
///     messages: vec![LlmMessage::text(LlmRole::User, "Describe a tram.")],
///     ..Default::default()
/// };
/// let http = build_llm_provider_request(&model, &request, Default::default()).unwrap();
/// assert_eq!(http.url, "http://127.0.0.1:11434/v1/chat/completions");
/// ```
pub fn build_llm_provider_request(
    endpoint: &LlmProviderEndpoint,
    request: &LlmGenerationRequest,
    options: LlmProviderRequestOptions,
) -> LlmResult<LlmHttpRequest> {
    let messages: Vec<_> = request
        .messages
        .iter()
        .filter_map(Turn::from_message)
        .collect();
    let limit = request
        .max_tokens
        .into_iter()
        .chain(endpoint.max_output_tokens)
        .min();
    check_limits(endpoint, request, &messages, limit)?;
    let stream = options.stream || endpoint.always_streams();
    let namespace = endpoint.always_streams().then(|| {
        endpoint
            .responses
            .tool_namespace
            .as_ref()
            .map(|v| (v.name.as_str(), v.description.as_str()))
            .unwrap_or(("napplet", "Functions supplied by the calling application."))
    });
    let wants_json = request.format == LlmFormat::Json;
    let mut body = match endpoint.protocol {
        OpenaiChat => {
            let turns = messages
                .iter()
                .map(turns::chat)
                .collect::<LlmResult<Vec<_>>>()?;
            let mut body = json!({"model":endpoint.model,"messages":turns,"stream":stream});
            if stream {
                body["stream_options"] = json!({"include_usage":true});
            }
            if wants_json {
                body["response_format"] = json!({"type":"json_object"});
            }
            if let Some(n) = limit {
                body["max_tokens"] = json!(n);
            }
            body
        }
        OpenaiResponses => {
            let (system, turns) = turns::split_system(&messages)?;
            let input = turns::responses(&turns, namespace.map(|(name, _)| name))?;
            let mut body =
                json!({"model":endpoint.model,"input":input,"stream":stream,"store":false});
            if !system.is_empty() {
                body["instructions"] = json!(system);
            }
            if wants_json {
                body["text"] = json!({"format":{"type":"json_object"}});
            }
            if let Some(n) = limit {
                body["max_output_tokens"] = json!(n);
            }
            if let Some(summary) = endpoint.responses.reasoning_summary {
                body["reasoning"] = json!({"summary":summary});
            }
            body
        }
        AnthropicMessages => {
            let (mut system, turns) = turns::split_system(&messages)?;
            let turns = turns::anthropic(&turns)?;
            let mut body = json!({"model":endpoint.model,"messages":turns,"stream":stream,"max_tokens":limit.unwrap_or(4096)});
            if wants_json {
                if !system.is_empty() {
                    system.push('\n');
                }
                system.push_str(JSON_INSTRUCTION);
            }
            if !system.is_empty() {
                body["system"] = json!(system);
            }
            body
        }
        Gemini => {
            let (system, turns) = turns::split_system(&messages)?;
            if wants_json && !request.tools.is_empty() {
                return Err(Unsupported(
                    "This provider cannot combine JSON-object output with tool calling.",
                ));
            }
            let mut body = json!({"contents":turns::gemini(&turns)?});
            if !system.is_empty() {
                body["systemInstruction"] = json!({"parts":[{"text":system}]});
            }
            if wants_json {
                body["generationConfig"]["responseMimeType"] = json!("application/json");
            }
            if let Some(n) = limit {
                body["generationConfig"]["maxOutputTokens"] = json!(n);
            }
            body
        }
    };
    if let Some(t) = request.temperature {
        let config = if endpoint.protocol == Gemini {
            &mut body["generationConfig"]
        } else {
            &mut body
        };
        config["temperature"] = json!(t);
    }
    attach_tools(endpoint, request, &mut body, namespace);
    Ok(LlmHttpRequest {
        url: url(endpoint, stream),
        method: "POST",
        headers: headers(endpoint),
        body: body.to_string(),
    })
}
