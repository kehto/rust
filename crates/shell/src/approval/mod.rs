//! Optional approval controls for a trusted parent document.
//!
//! Load [`WEB_APPROVAL_JS`] in the parent only. Keep the manager, approval
//! tickets and all management commands outside the applet transport.

/// A self-contained ES module exporting `createBrowserApprovalUi` for Web-style
/// adapters and `connectBrowserApprovalUi` for asynchronous Rust hosts.
pub const WEB_APPROVAL_JS: &str = concat!(
    include_str!("vendor/rules.js"),
    "\n",
    include_str!("vendor/browser-approval.js"),
    "\n",
    include_str!("adapter.js"),
);

/// Optional parent stylesheet. Serve separately to respect the host's CSP.
pub const BROWSER_APPROVAL_UI_STYLES: &str = include_str!("vendor/browser-approval.css");

/// Maximum number of exact origins expanded by default in a permission dialog.
pub const DEFAULT_PROMPT_OPEN_ORIGINS: usize = 5;
