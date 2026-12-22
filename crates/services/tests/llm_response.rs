//! Buffered model responses from kehto/web cce65053.
use LlmProviderProtocol::*;
use kehto_services::llm::*;
use serde_json::{Value, json};

#[test]
fn web_provider_responses_normalize_tool_calls_usage_refusals_and_partial_output() {
    let mut checked = 0;
    for line in include_str!("llm/web.jsonl").lines() {
        let row: Value = serde_json::from_str(line).unwrap();
        if row["kind"] != "parse" {
            continue;
        }
        let protocol = serde_json::from_value(row["protocol"].clone()).unwrap();
        let reply = parse_llm_provider_response(protocol, &row["json"]).unwrap();
        assert_eq!(json!(reply), row["expected"]);
        checked += 1;
    }
    assert_eq!(checked, 8);
}

#[test]
fn unrecognized_markers_and_damaged_tool_calls_never_echo_provider_content() {
    for (provider, response) in [
        (OpenaiChat, json!({"error":{"message":"secret"}})),
        (
            OpenaiChat,
            json!({"choices":[{"message":{"content":"secret"},"finish_reason":"unknown"}]}),
        ),
        (
            OpenaiResponses,
            json!({"status":"failed","output":[],"error":"secret"}),
        ),
        (
            OpenaiResponses,
            json!({"output":[],"status":"incomplete","incomplete_details":{"reason":"unknown"}}),
        ),
        (OpenaiResponses, json!({"output":[],"status":"queued"})),
        (OpenaiResponses, json!({})),
        (AnthropicMessages, json!({})),
        (Gemini, json!({"candidates":[]})),
    ] {
        let error = parse_llm_provider_response(provider, &response).unwrap_err();
        assert_eq!(error.code(), "provider-error");
        assert!(!error.to_string().contains("secret"));
    }
    for args in [
        json!("secret"),
        json!("[]"),
        json!([]),
        Value::Null,
        json!(2),
    ] {
        let response = json!({"status":"completed","output":[{"type":"function_call","name":"read","arguments":args}]});
        let error = parse_llm_provider_response(OpenaiResponses, &response).unwrap_err();
        assert_eq!(error.code(), "provider-error");
        assert!(!error.to_string().contains("secret"));
    }
    let invalid = json!({"content":[{"type":"tool_use","name":""}],"stop_reason":"tool_use"});
    assert!(parse_llm_provider_response(AnthropicMessages, &invalid).is_err());
}

#[test]
fn ids_are_unique_and_missing_arguments_are_empty_objects() {
    let reply=parse_llm_provider_response(OpenaiChat,&json!({"choices":[{"message":{"tool_calls":[{"function":{"name":"ping"}},{"function":{"name":"ping","arguments":""}}]},"finish_reason":"function_call"}]})).unwrap();
    let reply = json!(reply);
    let calls = &reply["content"];
    assert_eq!(reply["finish"], "toolUse");
    assert_ne!(calls[0]["toolCallId"], calls[1]["toolCallId"]);
    for item in calls.as_array().unwrap() {
        assert_eq!(item["arguments"], json!({}));
        assert!(item["toolCallId"].as_str().unwrap().starts_with("call_"));
    }
}

#[test]
fn adjacent_text_merges_and_incomplete_tools_are_never_returned() {
    let candidate = json!({"candidates":[{"content":{"parts":[{"thought":true,"text":"a"},{"thought":true,"text":"b"},{"text":""},{"text":"c"},{"functionCall":{}}]},"finishReason":"MAX_TOKENS"}]});
    let partial = parse_llm_provider_response(Gemini, &candidate).unwrap();
    assert_eq!(
        json!(partial),
        json!({"finish":"length","content":[{"type":"thinking","text":"ab"},{"type":"text","text":"c"}]})
    );
    for (provider, response, finish) in [
        (
            Gemini,
            json!({"candidates":[{"finishReason":"SAFETY"}]}),
            LlmFinish::Refusal,
        ),
        (
            AnthropicMessages,
            json!({"content":[{"type":"redacted_thinking"}],"stop_reason":"end_turn"}),
            LlmFinish::Stop,
        ),
        (
            AnthropicMessages,
            json!({"content":[{"type":"tool_use","input":"invalid"}],"stop_reason":"max_tokens"}),
            LlmFinish::Length,
        ),
        (
            OpenaiChat,
            json!({"choices":[{"message":{},"finish_reason":"content_filter"}]}),
            LlmFinish::Refusal,
        ),
        (
            OpenaiResponses,
            json!({"status":"incomplete","incomplete_details":{"reason":"content_filter"},"output":[]}),
            LlmFinish::Refusal,
        ),
        (
            OpenaiResponses,
            json!({"status":"completed","output":[{"type":"message","content":[{"type":"unrecognized"},{"type":"refusal"}]}]}),
            LlmFinish::Refusal,
        ),
    ] {
        let reply = parse_llm_provider_response(provider, &response).unwrap();
        assert_eq!(reply.finish, finish);
        assert!(reply.content.is_empty());
    }
}

#[test]
fn malformed_chat_arguments_and_explicit_refusals_do_not_become_tool_results() {
    let chat = json!({"choices":[{"message":{"tool_calls":[{"function":{"name":"ping","arguments":"{"}}]},"finish_reason":"stop"}]});
    let error = parse_llm_provider_response(OpenaiChat, &chat).unwrap_err();
    assert_eq!(error.code(), "provider-error");
    let refusal = json!({"content":[{"type":"tool_use","input":42}],"stop_reason":"refusal"});
    let generation = parse_llm_provider_response(AnthropicMessages, &refusal).unwrap();
    assert_eq!(generation.finish, LlmFinish::Refusal);
    assert!(generation.content.is_empty());
}
