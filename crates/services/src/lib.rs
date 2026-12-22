//! Composable reference services for the Kehto applet runtime.
//!
//! Register the handlers your shell can support. The runtime binds requests to a
//! live document. The host chooses how to store data, show UI and reach devices.
//!
//! ```
//! use kehto_runtime::Runtime;
//! use kehto_services::{MediaServiceOptions, Theme, create_media_service, create_theme_service};
//!
//! let mut host = Runtime::default();
//! let theme = create_theme_service(Theme::default());
//! let media = create_media_service(MediaServiceOptions::default());
//! let controls = media.handle();
//! host.register_service("theme", theme.clone());
//! host.register_service("media", media);
//! assert!(controls.get_sessions().is_empty());
//! ```
//!
//! Before accepting untrusted messages, configure
//! [`kehto_runtime::RuntimeAdapter::permissions`] and verify each session's
//! identity. Call [`kehto_runtime::Runtime::poll`] in the host event loop to
//! process deferred results. Keep [`MediaControls`], [`NotifyPresentation`] and
//! [`ConfigSettingsContext`] attached to the UI that created them. They expire
//! when the underlying window or grant goes away.
//!
//! # Host integration
//!
//! - [`create_identity_service`], [`create_config_service`] and
//!   [`create_keys_service`] expose account data, applet settings and shortcuts.
//! - [`create_notify_service`] can present notifications in a local
//!   [`NotificationService`] or through OS callbacks.
//! - [`relay`] and [`social`] connect host accounts, relays and storage.
//! - [`files`] and [`devices`] mediate access to host resources.
//! - [`cvm`] handles ContextVM requests. [`llm`] supplies host-only model helpers.

mod approval;
mod cache;
mod config;
pub mod cvm;
pub mod devices;
pub mod files;
mod identity;
mod keys;
pub mod llm;
mod media;
mod notification;
mod notify;
pub mod relay;
pub mod social;
mod theme;
mod wake;

pub use approval::*;
pub use cache::*;
pub use config::*;
pub use cvm::*;
pub use devices::*;
pub use files::*;
pub use identity::*;
pub use keys::*;
pub use llm::*;
pub use media::*;
pub use notification::*;
pub use notify::*;
pub use relay::*;
pub use social::*;
pub use theme::*;
