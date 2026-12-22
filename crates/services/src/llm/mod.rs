//! Host-only model provider adapters shared with kehto/web. This module has
//! no applet-facing service registration, message domain or injected API.
//! The host selects an endpoint, keeps credentials private and decides which
//! tools may execute. The conversion helpers do no network I/O.

mod request;
mod turns;
mod types;

pub use request::build_llm_provider_request;
pub use types::*;
mod presets;
pub use presets::*;
mod response;
pub use response::parse_llm_provider_response;
mod blocks;
mod stream;
pub use blocks::{LlmBlockEvent, LlmDeltaBlock, LlmDeltaEvent};
pub use stream::{LlmStreamAccumulator, create_llm_stream_accumulator};
