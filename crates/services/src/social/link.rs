//! NAP-LINK, napplet/naps #53 at 100e5c9.

use std::collections::{HashMap, HashSet};

use kehto_runtime::{ApprovalSignal, ServiceDescriptor, ServiceHandler, ServiceRuntimeContext};
use serde_json::{Value, json};
use url::Url;

use crate::{LegacyWarning, approval::resource, approval_failure, permissions_enabled};

const BLOCKED: &str = "blocked-by-policy";
const LEGACY: &str = "[FW-LINK-LEGACY-001] Configure RuntimeAdapter.permissions and a verified session principal for link.open. Host-only approval is deprecated. Warning once per service instance.";
const MAX_REQUESTS: usize = 4096;

/// The host's navigation decision. An opened link never returns a browser handle.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkOpenResult {
    /// Handed to an isolated navigation context.
    Opened,
    /// Host policy or the user refused navigation.
    Denied,
}

/// Parsed destination and trusted context supplied to the host opener.
pub struct LinkOpenContext<'a> {
    /// Runtime-assigned window identifier.
    pub window_id: &'a str,
    /// Absolute URL checked against the host's scheme allowlist.
    pub url: &'a Url,
    /// Untrusted prompt text supplied by the applet.
    pub label: Option<&'a str>,
    /// Retain a clone and check cancellation before any delayed navigation.
    pub signal: &'a ApprovalSignal,
}

/// Navigation callback with a parsed URL and authenticated source.
pub type LinkOpener = dyn FnMut(LinkOpenContext<'_>) -> LinkOpenResult + Send;

/// Controls user-visible navigation. Missing openers always deny.
pub struct LinkServiceOptions {
    /// Lowercase protocols with trailing colons, e.g. `https:` or `nostr:`.
    pub allowed_protocols: Vec<String>,
    /// The host chooses how to prompt and open a URL without granting opener access.
    pub open: Option<Box<LinkOpener>>,
    /// Reports use of the deprecated host-only approval path.
    pub warning: LegacyWarning,
}

impl Default for LinkServiceOptions {
    fn default() -> Self {
        Self {
            allowed_protocols: vec!["http:".into(), "https:".into()],
            open: None,
            warning: LegacyWarning::new(),
        }
    }
}

/// Shell-mediated link opening with replay protection per live window.
pub struct LinkService {
    options: LinkServiceOptions,
    seen: HashMap<String, HashSet<String>>,
    runtime: Option<ServiceRuntimeContext>,
}

/// Create a link handler. The opener can be a Tauri command, native callback or
/// a host-managed browser, provided it isolates the applet from the destination.
///
/// ```
/// use kehto_services::{LinkServiceOptions, LinkOpenResult, create_link_service};
/// let _service = create_link_service(LinkServiceOptions {
///     allowed_protocols: vec!["https:".into()],
///     open: Some(Box::new(|request| {
///         assert_eq!(request.url.scheme(), "https");
///         LinkOpenResult::Denied
///     })),
///     ..Default::default()
/// });
/// ```
pub fn create_link_service(options: LinkServiceOptions) -> LinkService {
    LinkService {
        options,
        seen: HashMap::new(),
        runtime: None,
    }
}

impl LinkService {
    fn open(&mut self, window: &str, raw: &str, label: Option<&str>) -> Result<(), &'static str> {
        let url = Url::parse(raw).map_err(|_| "invalid-url")?;
        let scheme = url.scheme();
        let forbidden = matches!(
            scheme,
            "javascript"
                | "data"
                | "blob"
                | "file"
                | "about"
                | "filesystem"
                | "vbscript"
                | "view-source"
        );
        if forbidden
            || !self
                .options
                .allowed_protocols
                .contains(&format!("{scheme}:"))
        {
            return Err("unsupported-scheme");
        }
        let opener = self.options.open.as_mut().ok_or(BLOCKED)?;
        let signal = match &self.runtime {
            Some(runtime) if permissions_enabled(Some(runtime)) => {
                let scopes = [resource("link", "link.open", url.as_str())];
                // LINK has two statuses. Surface host failures in the denial reason.
                runtime
                    .authorize_with_signal(window, "link.open", &scopes)
                    .map_err(|e| approval_failure(e, BLOCKED))?
            }
            _ => {
                self.options.warning.warn_once(LEGACY);
                ApprovalSignal::default()
            }
        };
        match opener(LinkOpenContext {
            window_id: window,
            url: &url,
            label,
            signal: &signal,
        }) {
            LinkOpenResult::Opened => Ok(()),
            LinkOpenResult::Denied => Err(BLOCKED),
        }
    }

    fn request(
        &mut self,
        window: &str,
        id: &str,
        message: &Value,
    ) -> Option<Result<(), &'static str>> {
        let Some(raw) = message["url"].as_str() else {
            return Some(Err("invalid-url"));
        };
        let seen = self.seen.entry(window.into()).or_default();
        if seen.contains(id) {
            return None;
        }
        if seen.len() >= MAX_REQUESTS {
            return Some(Err(BLOCKED));
        }
        seen.insert(id.into());
        Some(self.open(window, raw, message["options"]["label"].as_str()))
    }
}

impl ServiceHandler for LinkService {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("link", "1.0.0")
    }

    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        self.seen.clear();
        self.runtime = Some(context);
    }

    fn on_unregistered(&mut self) {
        self.seen.clear();
        self.runtime = None;
    }

    fn on_window_destroyed(&mut self, window: &str) {
        self.seen.remove(window);
    }

    fn on_permission_revoked(&mut self, _: &str) {
        // Keep replay history for the lifetime of the document.
    }

    fn handle_message(&mut self, window: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        if message["type"] != "link.open" {
            return;
        }
        let Some(id) = message["id"]
            .as_str()
            .filter(|s| !s.is_empty() && s.encode_utf16().count() <= 256)
        else {
            return;
        };
        match self.request(window, id, message) {
            None => (),
            Some(Ok(())) => send(json!({"type":"link.open.result","id":id,"status":"opened"})),
            Some(Err(error)) => {
                send(json!({"type":"link.open.result","id":id,"status":"denied","error":error}))
            }
        }
    }
}
