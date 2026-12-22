use std::io::{self, BufReader, Read};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use super::{
    LlmBlockEvent, LlmGeneration, LlmGenerationRequest, LlmHttpRequest, LlmProviderEndpoint,
    LlmProviderRequestOptions, LlmResult,
    LlmServiceError::{Cancelled, Http, ProviderError},
    build_llm_provider_request, create_llm_stream_accumulator, parse_llm_provider_response,
    read_llm_sse_data,
};

/// Cancellation flag shared by the caller and its HTTP adapter. Each turn
/// gets a fresh signal. The adapter owns deadlines and network cancellation.
#[derive(Clone, Debug, Default)]
pub struct LlmAbortSignal(Arc<AtomicBool>);

impl LlmAbortSignal {
    /// Cancel this turn. Further attempts have no additional effect.
    pub fn abort(&self) {
        self.0.store(true, Ordering::Release);
    }
    /// Check the flag immediately before an external effect.
    pub fn aborted(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
    fn check(&self) -> LlmResult<()> {
        if self.aborted() {
            return Err(Cancelled);
        }
        Ok(())
    }
}

/// A host HTTP response. Reading the body can block, so run this adapter on
/// an I/O thread. A runtime with native async I/O can use the pure request,
/// response and stream converters directly.
pub struct LlmFetchResponse {
    /// HTTP status code.
    pub status: u16,
    /// Optional response Content-Type.
    pub content_type: Option<String>,
    /// Buffered JSON or incremental SSE data, depending on the request.
    pub body: Option<Box<dyn Read + Send>>,
}

impl LlmFetchResponse {
    /// Wrap a readable response with its HTTP status and content type.
    pub fn new(
        status: u16,
        content_type: impl Into<String>,
        body: impl Read + Send + 'static,
    ) -> Self {
        Self {
            status,
            content_type: Some(content_type.into()),
            body: Some(Box::new(body)),
        }
    }
}

/// Host HTTP implementation. Enforce destination and redirect policy, set
/// size and time limits and stop network work on cancellation.
pub type LlmFetch =
    Box<dyn Fn(LlmHttpRequest, &LlmAbortSignal) -> io::Result<LlmFetchResponse> + Send + Sync>;

/// Host HTTP backend and display preference for [`create_http_llm_provider`].
pub struct HttpLlmProviderOptions {
    /// The caller's trusted network adapter.
    pub fetch: LlmFetch,
    /// Request streaming and forward live display changes when available.
    pub stream: bool,
}

impl HttpLlmProviderOptions {
    /// Configure an injected HTTP client with buffered output by default.
    pub fn new(
        fetch: impl Fn(LlmHttpRequest, &LlmAbortSignal) -> io::Result<LlmFetchResponse>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            fetch: Box::new(fetch),
            stream: false,
        }
    }
}

/// A blocking, reusable model provider. Concurrent calls share the fetch
/// adapter and have independent cancellation and stream state.
pub type HttpLlmProvider = Box<
    dyn Fn(
            &LlmProviderEndpoint,
            &LlmGenerationRequest,
            &LlmAbortSignal,
            Option<&mut dyn FnMut(LlmBlockEvent)>,
        ) -> LlmResult<LlmGeneration>
        + Send
        + Sync,
>;

/// Combine provider mapping, HTTP status checks, SSE and buffered JSON handling.
/// Network failures never include provider bodies, keys or adapter error strings.
/// Routes requiring streaming work even when incremental display is disabled.
///
/// ```
/// use kehto_services::llm::*;
/// let provider = create_http_llm_provider(HttpLlmProviderOptions::new(|http, signal| {
///     assert_eq!(http.method, "POST");
///     assert!(!signal.aborted());
///     let reply = br#"{"choices":[{"message":{"content":"hi"},"finish_reason":"stop"}]}"#;
///     Ok(LlmFetchResponse::new(200, "application/json", &reply[..]))
/// }));
/// let endpoint = LlmProviderEndpoint::new(LlmProviderProtocol::OpenaiChat, "https://example.test/v1", "demo");
/// let request = LlmGenerationRequest {
///     messages: vec![LlmMessage::text(LlmRole::User, "Hello")],
///     ..Default::default()
/// };
/// let answer = provider(&endpoint, &request, &LlmAbortSignal::default(), None).unwrap();
/// assert_eq!(answer.finish, LlmFinish::Stop);
/// ```
pub fn create_http_llm_provider(options: HttpLlmProviderOptions) -> HttpLlmProvider {
    Box::new(move |endpoint, request, signal, mut on_delta| {
        signal.check()?;
        let wire = options.stream || endpoint.always_streams();
        let http = build_llm_provider_request(
            endpoint,
            request,
            LlmProviderRequestOptions { stream: wire },
        )?;
        let response = (options.fetch)(http, signal);
        signal.check()?;
        let response = response.map_err(|_| ProviderError("The provider could not be reached."))?;
        if !(200..300).contains(&response.status) {
            return Err(Http(response.status));
        }
        let buffered = !wire
            || response
                .content_type
                .as_ref()
                .is_some_and(|v| v.to_ascii_lowercase().contains("application/json"));
        let body = response.body.ok_or(ProviderError(
            "The provider response had no readable stream.",
        ))?;
        if buffered {
            let result = serde_json::from_reader(BufReader::new(body));
            signal.check()?;
            let data =
                result.map_err(|_| ProviderError("The provider response was not valid JSON."))?;
            return parse_llm_provider_response(endpoint.protocol, &data);
        }
        let mut stream = create_llm_stream_accumulator(endpoint.protocol);
        for event in read_llm_sse_data(body, Some(signal)) {
            signal.check()?;
            let data = event.map_err(|_| ProviderError("The provider stream was interrupted."))?;
            if data == "[DONE]" {
                continue;
            }
            let data = serde_json::from_str(&data)
                .map_err(|_| ProviderError("The provider stream carried an invalid event."))?;
            let changes = stream.push(&data)?;
            if options.stream
                && let Some(sink) = on_delta.as_mut()
            {
                for change in changes {
                    signal.check()?;
                    sink(change);
                }
            }
        }
        signal.check()?;
        stream.finish()
    })
}
