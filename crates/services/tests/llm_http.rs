//! Host-side HTTP behavior corresponding to kehto/web cce65053 provider tests.
use kehto_services::llm::*;
use serde_json::{Value, json};
use std::io::{self, Read};

fn endpoint() -> LlmProviderEndpoint {
    LlmProviderEndpoint::new(
        LlmProviderProtocol::OpenaiChat,
        "https://api.example.test/v1",
        "demo",
    )
}
fn request() -> LlmGenerationRequest {
    LlmGenerationRequest {
        messages: vec![LlmMessage::text(LlmRole::User, "hi")],
        ..Default::default()
    }
}

struct Chunks(&'static [u8]);
impl Read for Chunks {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let Some((first, rest)) = self.0.split_first() else {
            return Ok(0);
        };
        buffer[0] = *first;
        self.0 = rest;
        Ok(1)
    }
}

struct Broken;
impl Read for Broken {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("secret"))
    }
}

#[test]
fn incremental_sse_preserves_utf8_comments_blank_lines_and_final_events() {
    let bytes =
        "\u{feff}: comment\r\n\r\nretry: 12\ndata: 🌦\r\ndata:  trailing\r\rdata\n\ndata: finish"
            .as_bytes();
    let data = read_llm_sse_data(Chunks(bytes), None)
        .collect::<io::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(data, ["🌦\n trailing", "", "finish"]);
    let signal = LlmAbortSignal::default();
    let mut stream = read_llm_sse_data(&b"data:first\n\ndata:second\n\n"[..], Some(&signal));
    assert_eq!(stream.next().unwrap().unwrap(), "first");
    signal.abort();
    assert!(stream.next().is_none());
    let mut broken = read_llm_sse_data(Broken, None);
    assert!(broken.next().unwrap().is_err());
    assert!(broken.next().is_none());
}

#[test]
fn provider_chooses_sse_or_buffered_json_and_never_treats_done_as_a_marker() {
    let mut options = HttpLlmProviderOptions::new(|http, signal| {
        assert!(!signal.aborted());
        assert_eq!(http.url, "https://api.example.test/v1/chat/completions");
        assert_eq!(
            serde_json::from_str::<Value>(&http.body).unwrap()["stream"],
            true
        );
        let body=Chunks(b"data: {\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\r\n\r\ndata: [DONE]\n\n");
        Ok(LlmFetchResponse::new(200, "text/event-stream", body))
    });
    options.stream = true;
    let provider = create_http_llm_provider(options);
    let mut emitted = vec![];
    let result = provider(
        &endpoint(),
        &request(),
        &LlmAbortSignal::default(),
        Some(&mut |event| emitted.push(event)),
    )
    .unwrap();
    assert_eq!(result.finish, LlmFinish::Stop);
    assert_eq!(emitted.len(), 3);
    assert_eq!(emitted[1].text.as_deref(), Some("hi"));
    let mut json_options = HttpLlmProviderOptions::new(|_, _| {
        let body = br#"{"choices":[{"message":{"content":"hi"},"finish_reason":"stop"}]}"#;
        Ok(LlmFetchResponse::new(
            200,
            "Application/JSON; charset=utf-8",
            &body[..],
        ))
    });
    json_options.stream = true;
    let provider = create_http_llm_provider(json_options);
    assert_eq!(
        provider(
            &endpoint(),
            &request(),
            &LlmAbortSignal::default(),
            Some(&mut |_| panic!("unexpected delta"))
        )
        .unwrap(),
        result
    );
    let mut options = HttpLlmProviderOptions::new(|_, _| {
        Ok(LlmFetchResponse::new(
            200,
            "text/event-stream",
            &b"data: [DONE]"[..],
        ))
    });
    options.stream = true;
    assert_eq!(
        create_http_llm_provider(options)(
            &endpoint(),
            &request(),
            &LlmAbortSignal::default(),
            None
        )
        .unwrap_err()
        .code(),
        "provider-error"
    );
}

#[test]
fn sign_in_always_requests_a_stream_but_returns_only_the_requested_display_mode() {
    let mut endpoint = endpoint();
    endpoint.protocol = LlmProviderProtocol::OpenaiResponses;
    endpoint.responses.profile = Some(LlmResponsesProfile::ChatgptSignIn);
    let provider = create_http_llm_provider(HttpLlmProviderOptions::new(|http, _| {
        let body: Value = serde_json::from_str(&http.body).unwrap();
        assert_eq!(body["stream"], true);
        let bytes=b"data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"content_index\":0,\"delta\":\"hi\"}\n\ndata: {\"type\":\"response.completed\"}\n\n";
        Ok(LlmFetchResponse::new(200, "text/event-stream", &bytes[..]))
    }));
    let result = provider(
        &endpoint,
        &request(),
        &LlmAbortSignal::default(),
        Some(&mut |_| panic!("unexpected delta")),
    )
    .unwrap();
    assert_eq!(
        json!(result),
        json!({"content":[{"type":"text","text":"hi"}],"finish":"stop"})
    );
}

#[test]
fn adapter_errors_status_and_malformed_streams_are_sanitized() {
    for (stream, fetch, expected) in [
        (
            false,
            Box::new(|_: LlmHttpRequest, _: &LlmAbortSignal| Err(io::Error::other("secret")))
                as LlmFetch,
            "could not be reached",
        ),
        (
            false,
            Box::new(|_, _| {
                Ok(LlmFetchResponse::new(
                    401,
                    "application/json",
                    &b"secret"[..],
                ))
            }),
            "HTTP 401",
        ),
        (
            false,
            Box::new(|_, _| {
                Ok(LlmFetchResponse::new(
                    200,
                    "application/json",
                    &b"secret"[..],
                ))
            }),
            "not valid JSON",
        ),
        (
            true,
            Box::new(|_, _| {
                Ok(LlmFetchResponse {
                    status: 200,
                    content_type: None,
                    body: None,
                })
            }),
            "no readable stream",
        ),
        (
            true,
            Box::new(|_, _| Ok(LlmFetchResponse::new(200, "text/event-stream", Broken))),
            "interrupted",
        ),
        (
            true,
            Box::new(|_, _| {
                Ok(LlmFetchResponse::new(
                    200,
                    "text/event-stream",
                    &b"data: secret"[..],
                ))
            }),
            "invalid event",
        ),
    ] {
        let provider = create_http_llm_provider(HttpLlmProviderOptions { fetch, stream });
        let error =
            provider(&endpoint(), &request(), &LlmAbortSignal::default(), None).unwrap_err();
        assert_eq!(error.code(), "provider-error");
        assert!(error.to_string().contains(expected));
        assert!(!error.to_string().contains("secret"));
    }
}

#[test]
fn cancellation_precedes_fetch_errors_and_ends_live_delivery() {
    let signal = LlmAbortSignal::default();
    let provider = create_http_llm_provider(HttpLlmProviderOptions::new(|_, signal| {
        signal.abort();
        Err(io::Error::other("secret"))
    }));
    let error = provider(&endpoint(), &request(), &signal, None).unwrap_err();
    assert_eq!(error.code(), "cancelled");
    assert!(signal.aborted());
    let provider = create_http_llm_provider(HttpLlmProviderOptions::new(|_, _| {
        panic!("cancelled before fetch")
    }));
    assert_eq!(
        provider(&endpoint(), &request(), &signal, None),
        Err(LlmServiceError::Cancelled)
    );
    let signal = LlmAbortSignal::default();
    let mut options = HttpLlmProviderOptions::new(|_, _| {
        let bytes=b"data: {\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\n";
        Ok(LlmFetchResponse::new(200, "text/event-stream", &bytes[..]))
    });
    options.stream = true;
    let provider = create_http_llm_provider(options);
    let mut count = 0;
    let result = provider(
        &endpoint(),
        &request(),
        &signal,
        Some(&mut |_| {
            count += 1;
            signal.abort();
        }),
    );
    assert_eq!(result, Err(LlmServiceError::Cancelled));
    assert_eq!(count, 1);
}

#[test]
fn an_unrepresentable_request_fails_before_network_contact() {
    let provider = create_http_llm_provider(HttpLlmProviderOptions::new(|_, _| {
        panic!("unrepresentable prompt")
    }));
    let invalid = LlmGenerationRequest::default();
    let error = provider(&endpoint(), &invalid, &LlmAbortSignal::default(), None).unwrap_err();
    assert_eq!(error.code(), "unsupported");
}
