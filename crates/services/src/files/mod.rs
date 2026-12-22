//! Host-mediated filesystem, resource and upload services.
//!
//! The service owns message correlation and request lifetimes. Adapters resolve
//! the authenticated window to the host's current principal and apply local
//! policy. Nothing in an applet-supplied payload can identify another session.

mod fs;
mod fs_backend;
mod fs_types;

pub use fs::*;
pub use fs_backend::*;
pub use fs_types::*;

mod resource;
mod resource_authorization;
mod resource_request;
mod resource_types;

pub use resource::*;
pub use resource_authorization::{AuthorizeNetwork, ResourceAuthorizationError, ResourceFetchInit};
pub use resource_types::*;

mod upload;
mod upload_types;
pub use upload::*;
pub use upload_types::*;

mod http_upload_response;
mod http_uploader;
pub use http_uploader::*;
