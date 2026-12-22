# Language models

A host can send a conversation to a local model or a hosted provider with
[`kehto_services::llm`](./packages/services.md). The host chooses the model,
owns the HTTP client and decides what data may leave the device.

The Rust port includes the provider helpers from `@kehto/services`. The
[pinned protocol set](./parity.md) has no tracked LLM contract. These helpers
run in the host. Kehto Rust does not inject `window.napplet.llm`, register a
model service, or provide a connection picker or credential vault.

## Send one conversation

This example uses an in-memory HTTP response. Run it without an account,
a model server or network access. The closure receives the same POST that
a native HTTP adapter would send.

```rust
use kehto_services::llm::{
    HttpLlmProviderOptions, LlmAbortSignal, LlmFetchResponse,
    LlmFinish, LlmGenerationRequest, LlmMessage, LlmPart,
    LlmProviderEndpoint, LlmProviderProtocol, LlmRole,
    create_http_llm_provider,
};

let endpoint = LlmProviderEndpoint::new(
    LlmProviderProtocol::OpenaiChat,
    "http://127.0.0.1:11434/v1",
    "llama3.2",
);
let request = LlmGenerationRequest {
    messages: vec![LlmMessage::text(LlmRole::User, "Name a city on the Danube.")],
    max_tokens: Some(20),
    ..Default::default()
};

let options = HttpLlmProviderOptions::new(|post, signal| {
    assert!(!signal.aborted());
    assert_eq!(post.url, "http://127.0.0.1:11434/v1/chat/completions");
    let body: serde_json::Value = serde_json::from_str(&post.body).unwrap();
    assert_eq!(body["max_tokens"], 20);

    let reply = br#"{"choices":[{"message":{"content":"Budapest"},"finish_reason":"stop"}]}"#;
    Ok(LlmFetchResponse::new(200, "application/json", &reply[..]))
});
let generate = create_http_llm_provider(options);
let answer = generate(&endpoint, &request, &LlmAbortSignal::default(), None).unwrap();

assert_eq!(answer.finish, LlmFinish::Stop);
assert_eq!(answer.content, [LlmPart::Text { text: "Budapest".into() }]);
```

For a live connection, replace the closure with your HTTP client. Forward
`post.method`, `post.headers` and `post.body` to the approved `post.url`.
Return the status, content type and a reader for the response body. The
adapter blocks while reading, so run it on an I/O thread.

If your host already has an async client, call `build_llm_provider_request`
to construct the POST. Pass its buffered JSON reply to
`parse_llm_provider_response`, or feed decoded events to the stream
accumulator below.

## Choose a connection

`LLM_PROVIDER_PRESETS` contains 19 examples from the web package. A preset's
`example_models` are suggestions. Verify the selected model against the
configured server. A preset with `models_path` gives the host a path for a
separate model-list request.

| Rust protocol | Route appended to the base URL | Default credential header |
| --- | --- | --- |
| `OpenaiChat` | `/chat/completions` | `Authorization` with a bearer token |
| `OpenaiResponses` | `/responses` | `Authorization` with a bearer token |
| `AnthropicMessages` | `/messages` | `x-api-key` |
| `Gemini` | `/models/{model}:generateContent` | `x-goog-api-key` |

The endpoint's `credential_header` can override the default. An empty
credential adds no header. The signed-in Responses profile always requests
a stream and groups tools in a namespace. It rejects a sampling temperature,
an output token limit and a forced tool name.

Keep credentials on the host. Approve the destination before building a
request and bind each credential to that destination. Have the HTTP client
reject unexpected redirects, limit response size and enforce timeouts.
Avoid logging headers or prompts. The conversion helpers do not put those
policies in place for you.

Use `count_llm_images(&request.messages)` before sending a turn to check your
image budget. It includes images from tool results. For a JSON turn, collect
the answer's text parts in order and call `is_json_object_text`. The host
still checks the fields it expects in the resulting object.

## Display a stream

Set `HttpLlmProviderOptions.stream` to `true` and pass a callback as the
fourth argument to `generate`. Each `LlmBlockEvent` starts, updates or ends a
block. Keep blocks in `block_index` order even when their fragments interleave.
A provider can return buffered JSON to a streaming request. In that case the
callback receives no changes.

With your own transport, pass each decoded JSON event to a fresh accumulator.
For a blocking reader, `read_llm_sse_data` joins multiline SSE data fields
and handles UTF-8 characters split across reads.

```rust
use kehto_services::llm::{
    LlmDeltaEvent, LlmFinish, LlmProviderProtocol,
    create_llm_stream_accumulator, read_llm_sse_data,
};

let data = b"data: {\"choices\":[{\"delta\":{\"content\":\"Budapest\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
let mut stream = create_llm_stream_accumulator(LlmProviderProtocol::OpenaiChat);
let mut visible = String::new();
for event in read_llm_sse_data(&data[..], None) {
    let payload = event.unwrap();
    if payload == "[DONE]" {
        continue;
    }
    let json = serde_json::from_str(&payload).unwrap();
    for change in stream.push(&json).unwrap() {
        if change.event == LlmDeltaEvent::Delta {
            visible.push_str(&change.text.unwrap());
        }
    }
}
assert_eq!(visible, "Budapest");
assert_eq!(stream.finish().unwrap().finish, LlmFinish::Stop);
```

Replace the provisional display with the completed generation's `content`.
Appending it would duplicate the answer. The provider must supply a recognized
finish marker. An SSE `[DONE]` line alone leaves the turn incomplete.

## Handle tools and cancellation

Tool calls carry a name, a correlation ID and a parsed argument object.
Wait for the final `LlmGeneration` before using any call. A truncated or
refused turn drops its tool calls. The host checks the tool name, validates
arguments against the declared schema and authorizes any action separately.
Kehto never executes the tool. A later `ToolResult` turn should include the
original `tool_call_id` and `tool_name`.

The request builder strips display-only thinking from history. If a model
requires opaque reasoning state to replay previous calls, set
`requires_opaque_reasoning` on its endpoint. The builder then rejects
conversations that contain those calls before sending a request.

Use a separate `LlmAbortSignal` for each turn. Clone it for the host's cancel
control and call `abort()` when the user stops the turn. The HTTP adapter
checks cancellation between reads and display callbacks. Your network
client must interrupt a blocked request.

| Error code | Host action |
| --- | --- |
| `unsupported` | Change the unsupported setting or select a compatible model. |
| `cancelled` | Stop displaying provisional updates and discard the unfinished result. |
| `provider-error` | Check the connection, status or response format. Failures omit provider response bodies. |

Run `cargo test -p kehto-services --test 'llm*'` to exercise the provider
fixtures and failure cases. The tests use captured web outputs and injected
HTTP readers. They require no model credentials.
