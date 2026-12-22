//! Per-event traces from the built kehto/web provider accumulators at cce65053.
use LlmProviderProtocol::*;
use kehto_services::llm::*;
use serde_json::{Value, json};

#[test]
fn providers_match_each_web_block_event_and_generation() {
    let mut checked = 0;
    for line in include_str!("llm/web.jsonl").lines() {
        let row: Value = serde_json::from_str(line).unwrap();
        if row["kind"] != "stream" {
            continue;
        }
        let protocol = serde_json::from_value(row["protocol"].clone()).unwrap();
        let mut acc = create_llm_stream_accumulator(protocol);
        let mut trace = vec![];
        for event in row["events"].as_array().unwrap() {
            trace.push(acc.push(event).unwrap());
        }
        assert_eq!(json!(trace), row["blocks"], "{protocol:?}");
        assert_eq!(json!(acc.finish().unwrap()), row["expected"]);
        checked += 1;
    }
    assert_eq!(checked, 5);
}

#[test]
fn invalid_streams_fail_without_echoing_secrets() {
    for (protocol, event) in [
        (OpenaiChat, json!({"error":{"message":"secret"}})),
        (Gemini, json!({"error":{"message":"secret"}})),
        (OpenaiResponses, json!({"type":"error","message":"secret"})),
        (
            OpenaiResponses,
            json!({"type":"response.failed","response":{"error":"secret"}}),
        ),
        (
            AnthropicMessages,
            json!({"type":"error","message":"secret"}),
        ),
        (
            Gemini,
            json!({"candidates":[{"content":{"parts":[{"functionCall":{"args":{"value":"secret"}}}]}}]}),
        ),
    ] {
        let mut stream = create_llm_stream_accumulator(protocol);
        let error = stream.push(&event).unwrap_err();
        assert_eq!(error.code(), "provider-error");
        assert!(!error.to_string().contains("secret"));
    }
    for protocol in [OpenaiChat, OpenaiResponses, AnthropicMessages, Gemini] {
        let mut stream = create_llm_stream_accumulator(protocol);
        assert!(
            stream
                .push(&json!({"type":"unknown.delta"}))
                .unwrap()
                .is_empty()
        );
        assert!(stream.push(&json!({"type":"ignored"})).unwrap().is_empty());
        assert_eq!(stream.finish().unwrap_err().code(), "provider-error");
    }
}

#[test]
fn tool_delta_fragments_need_a_complete_name_and_valid_object() {
    let mut stream = create_llm_stream_accumulator(OpenaiChat);
    let held = json!({"choices":[{"delta":{"tool_calls":[{"index":"0","id":"id","function":{"arguments":"{"}}]}}]});
    let stop = json!({"choices":[{"finish_reason":"stop"}]});
    let length = json!({"choices":[{"finish_reason":"length"}]});
    assert!(stream.push(&held).unwrap().is_empty());
    assert!(stream.push(&stop).unwrap().is_empty());
    assert!(stream.finish().is_err());
    let mut stream = create_llm_stream_accumulator(OpenaiChat);
    stream.push(&held).unwrap();
    let events = stream
        .push(&json!({"choices":[{"delta":{"tool_calls":[{"function":{"name":"ping"}}]}}]}))
        .unwrap();
    assert_eq!(events[0].tool_call_id.as_deref(), Some("id"));
    assert_eq!(events[1].text.as_deref(), Some("{"));
    stream.push(&length).unwrap();
    let output = stream.finish().unwrap();
    assert!(output.content.is_empty());
    assert_eq!(output.finish, LlmFinish::Length);
    let mut stream = create_llm_stream_accumulator(OpenaiChat);
    stream.push(&json!({"choices":[{"delta":{"tool_calls":[{"function":{"name":"query","arguments":"[]"}}]}}]})).unwrap();
    stream.push(&stop).unwrap();
    assert!(stream.finish().is_err());
}

#[test]
fn refused_and_truncated_streams_do_not_yield_calls() {
    for (protocol, events) in [
        (
            OpenaiChat,
            vec![json!({"choices":[{"delta":{"refusal":"No"}}]})],
        ),
        (
            Gemini,
            vec![json!({"promptFeedback":{"blockReason":"SAFETY"}})],
        ),
        (
            OpenaiResponses,
            vec![
                json!({"type":"response.refusal.delta"}),
                json!({"type":"response.completed"}),
            ],
        ),
        (
            OpenaiResponses,
            vec![
                json!({"type":"response.output_item.done","item":{"type":"message","content":[{"type":"refusal"}]}}),
                json!({"type":"response.completed"}),
            ],
        ),
    ] {
        let mut stream = create_llm_stream_accumulator(protocol);
        for event in events {
            stream.push(&event).unwrap();
        }
        assert_eq!(
            json!(stream.finish().unwrap()),
            json!({"content":[],"finish":"refusal"})
        );
    }
    let mut stream = create_llm_stream_accumulator(OpenaiResponses);
    stream
        .push(&json!({"type":"response.refusal.delta"}))
        .unwrap();
    assert!(stream.finish().is_err());
    let mut stream = create_llm_stream_accumulator(OpenaiResponses);
    stream.push(&json!({"type":"response.incomplete","response":{"incomplete_details":{"reason":"max_output_tokens"}}})).unwrap();
    assert_eq!(stream.finish().unwrap().finish, LlmFinish::Length);
}

#[test]
fn item_done_without_fragments_is_complete_and_idempotent() {
    let mut stream = create_llm_stream_accumulator(OpenaiResponses);
    let whole = json!({"type":"response.output_item.done","output_index":1,"item":{"type":"function_call","name":"read","arguments":"{\"data\":1}"}});
    let batch = stream.push(&whole).unwrap();
    let id = batch[0].tool_call_id.as_deref().unwrap();
    assert!(id.starts_with("call_"));
    assert_eq!(batch[1].text.as_deref(), Some("{\"data\":1}"));
    assert_eq!(batch[2].event, LlmDeltaEvent::End);
    assert!(stream.push(&whole).unwrap().is_empty());
    assert!(
        stream
            .push(&json!({"type":"response.output_item.done","item":{"type":"other"}}))
            .unwrap()
            .is_empty()
    );
    stream
        .push(&json!({"type":"response.completed","response":{}}))
        .unwrap();
    let generation = stream.finish().unwrap();
    assert_eq!(generation.finish, LlmFinish::ToolUse);
    assert_eq!(json!(generation)["content"][0]["toolCallId"], id);
}

#[test]
fn indexed_blocks_ignore_late_text_and_responses_follow_terminal_output() {
    let mut stream = create_llm_stream_accumulator(AnthropicMessages);
    stream
        .push(&json!({"type":"content_block_start","index":1,"content_block":{"type":"text"}}))
        .unwrap();
    stream
        .push(&json!({"type":"content_block_delta","index":1,"delta":{"type":"ignored"}}))
        .unwrap();
    let text = json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"first"}});
    stream.push(&text).unwrap();
    stream
        .push(&json!({"type":"content_block_stop","index":1}))
        .unwrap();
    assert!(stream.push(&text).unwrap().is_empty());
    stream
        .push(&json!({"type":"message_delta","delta":{"stop_reason":"end_turn"}}))
        .unwrap();
    assert_eq!(
        json!(stream.finish().unwrap())["content"][0]["text"],
        "first"
    );
    let mut stream = create_llm_stream_accumulator(OpenaiResponses);
    stream.push(&json!({"type":"response.reasoning_text.delta","output_index":0,"content_index":0,"delta":"draft"})).unwrap();
    stream.push(&json!({"type":"response.completed","response":{"output":[{"type":"message","content":[{"type":"output_text","text":"final"}]}]}})).unwrap();
    assert_eq!(
        json!(stream.finish().unwrap())["content"],
        json!([{"type":"text","text":"final"}])
    );
}
