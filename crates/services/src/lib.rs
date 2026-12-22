//! Composable reference services for the Kehto applet runtime.
//!
//! Register an individual service under its domain in `kehto_runtime`.
//! The caller owns persistence, UI, network access and device selection.

pub mod devices;
pub use devices::*;
pub mod relay;
pub use relay::*;
pub mod social;
pub use social::*;
pub mod cvm;
pub use cvm::*;
mod approval;
mod wake;
pub use approval::*;
mod cache;
pub use cache::*;
mod theme;
pub use theme::*;
mod identity;
pub use identity::*;
pub mod files;
pub use files::*;

mod keys;
pub use keys::*;

mod config;
pub use config::*;

mod notify;
pub use notify::*;

mod notification;
pub use notification::*;

pub mod llm;
pub use llm::*;

mod media;
pub use media::*;
