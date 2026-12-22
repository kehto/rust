//! Host-only model provider adapters shared with kehto/web. This module has
//! no applet-facing service registration, message domain or injected API.
//! The host selects an endpoint, keeps credentials private and decides which
//! tools may execute. The conversion helpers do no network I/O.
//!
//! Use [`build_llm_provider_request`] and [`parse_llm_provider_response`] with
//! an existing async backend. [`create_llm_stream_accumulator`] processes
//! decoded JSON events. [`create_http_llm_provider`] wraps a blocking HTTP
//! adapter for a host that runs provider work on an I/O thread.

mod blocks;
mod http;
mod presets;
mod request;
mod response;
mod sse;
mod stream;
mod turns;
mod types;

pub use blocks::{LlmBlockEvent, LlmDeltaBlock, LlmDeltaEvent};
pub use http::*;
pub use presets::*;
pub use request::build_llm_provider_request;
pub use response::parse_llm_provider_response;
pub use sse::read_llm_sse_data;
pub use stream::{LlmStreamAccumulator, create_llm_stream_accumulator};
pub use types::*;
