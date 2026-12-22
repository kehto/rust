//! Read-only shell colors and optional media. The host chooses how to render them.

use crate::approval_failure;
use kehto_firewall::PermissionRequirement;
use kehto_runtime::{ServiceDescriptor, ServiceHandler, ServiceRuntimeContext};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Required colors in a NAP-THEME payload.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ThemeColors {
    /// Background color, in hexadecimal.
    pub background: String,
    /// Foreground text color.
    pub text: String,
    /// Accent color.
    pub primary: String,
}

/// A named font available through the host's resource policy.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ThemeFont {
    /// Family name.
    pub name: String,
    /// Font resource URL. This value confers no network permission.
    pub url: String,
}

/// Optional body and heading fonts.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ThemeFonts {
    /// Text font.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<ThemeFont>,
    /// Heading font.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<ThemeFont>,
}

/// Optional background media.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ThemeBackground {
    /// Background resource URL.
    pub url: String,
    /// Background size such as `cover`.
    pub mode: String,
    /// Declared media type.
    pub mime: String,
}

/// A complete NAP-THEME snapshot.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Theme {
    /// Mandatory color palette.
    pub colors: ThemeColors,
    /// Optional local or mediated fonts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fonts: Option<ThemeFonts>,
    /// Optional background media.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<ThemeBackground>,
    /// Human-readable name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

impl Theme {
    /// Construct a colors-only theme in background, text, accent order.
    pub fn new(
        background: impl Into<String>,
        text: impl Into<String>,
        primary: impl Into<String>,
    ) -> Self {
        Self {
            colors: ThemeColors {
                background: background.into(),
                text: text.into(),
                primary: primary.into(),
            },
            fonts: None,
            background: None,
            title: None,
        }
    }

    /// Use the web defaults if a host-provided JSON theme is incomplete.
    pub fn from_snapshot(snapshot: Value) -> Self {
        serde_json::from_value(snapshot).unwrap_or_default()
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::new("#0a0a0a", "#e0e0e0", "#7aa2f7")
    }
}

/// Host hook owning delivery of one `theme.changed` envelope to eligible windows.
pub type ThemeBroadcast = Arc<dyn Fn(&Value) + Send + Sync>;

/// Initial palette and an optional host-owned broadcast path.
#[derive(Default)]
pub struct ThemeServiceOptions {
    /// Theme available before the first change.
    pub initial_theme: Theme,
    /// A custom broadcaster owns all filtering and delivery. Otherwise the
    /// registered runtime filters recipients on domain availability and ACL.
    pub on_broadcast: Option<ThemeBroadcast>,
}

impl From<Theme> for ThemeServiceOptions {
    fn from(initial_theme: Theme) -> Self {
        Self {
            initial_theme,
            on_broadcast: None,
        }
    }
}

struct ThemeState {
    theme: Theme,
    runtime: Option<ServiceRuntimeContext>,
}

/// Keep a clone in the shell to change the theme after registration.
#[derive(Clone)]
pub struct ThemeService {
    state: Arc<Mutex<ThemeState>>,
    broadcast: Option<ThemeBroadcast>,
}

/// Create the handler for the optional `theme` domain.
///
/// ```
/// use kehto_services::{Theme, create_theme_service};
///
/// let handler = create_theme_service(Theme::default());
/// let controls = handler.clone();
/// let next = Theme::new("#fff", "#000", "#0066cc");
/// assert_eq!(controls.publish_theme(next.clone())["type"], "theme.changed");
/// assert_eq!(handler.get_current_theme(), next);
/// ```
pub fn create_theme_service(options: impl Into<ThemeServiceOptions>) -> ThemeService {
    let options = options.into();
    ThemeService {
        state: Arc::new(Mutex::new(ThemeState {
            theme: options.initial_theme,
            runtime: None,
        })),
        broadcast: options.on_broadcast,
    }
}

impl ThemeService {
    fn state(&self) -> MutexGuard<'_, ThemeState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Read the same snapshot used for `theme.get`.
    pub fn get_current_theme(&self) -> Theme {
        self.state().theme.clone()
    }

    /// Replace the palette before notifying the host or runtime, exactly once.
    pub fn publish_theme(&self, theme: Theme) -> Value {
        let envelope = json!({"type": "theme.changed", "theme": theme});
        let runtime = {
            let mut state = self.state();
            state.theme = theme;
            state.runtime.clone()
        };
        if let Some(broadcast) = &self.broadcast {
            broadcast(&envelope);
        } else if let Some(context) = runtime {
            for id in context.list_window_ids() {
                context.send_to_eligible_napplet(&id, envelope.clone());
            }
        }
        envelope
    }
}

impl ServiceHandler for ThemeService {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("theme", "1.0.0")
    }

    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        self.state().runtime = Some(context);
    }

    fn on_unregistered(&mut self) {
        self.state().runtime = None;
    }

    fn handle_message(&mut self, window_id: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        if message["type"] != "theme.get" {
            return;
        }
        let id = message["id"].as_str().unwrap_or_default();
        let runtime = self.state().runtime.clone();
        let mut reply = json!({"type": "theme.get.result", "id": id});
        if let Some(context) = runtime
            && let Err(reason) = context.authorize_operation(
                window_id,
                "theme.get",
                &[PermissionRequirement::interface("theme")],
            )
        {
            reply["error"] = approval_failure(reason, "policy denied").into();
        } else {
            reply["theme"] = json!(self.get_current_theme());
        }
        send(reply);
    }
}
