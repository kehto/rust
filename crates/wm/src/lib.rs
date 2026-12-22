//! Window management contracts for Kehto shells.
//!
//! The shell chooses its layout algorithm and when to apply it. The service
//! tracks window identifiers, focus and a workspace label. None of these
//! values grant access to an applet or identify a verified document.
//!
//! ```
//! use kehto_wm::{create_wm_service, WindowOptions, WmOptions};
//!
//! let mut wm = create_wm_service(WmOptions::new(()));
//! let id = wm.window().create(WindowOptions::new("Notes", "editor")).unwrap();
//! wm.window().focus(&id);
//! wm.workspace().switch("Work");
//! assert_eq!(wm.state().get().focused_window_id, Some(id.clone()));
//! assert_eq!(wm.workspace().list()[0].window_count, 1);
//! wm.window().close(&id);
//! assert_eq!(wm.state().get().focused_window_id, None);
//! ```

use std::collections::BTreeMap;

/// Stable, service-local window identifier.
pub type WindowId = String;

/// The shell can name a workspace or identify it by a number.
#[derive(Debug, Clone, PartialEq)]
pub enum WorkspaceId {
    /// A string label, distinct from a number with the same spelling.
    Label(String),
    /// A JavaScript-compatible numeric identifier.
    Number(f64),
}

impl From<&str> for WorkspaceId {
    fn from(value: &str) -> Self {
        Self::Label(value.to_owned())
    }
}

impl From<String> for WorkspaceId {
    fn from(value: String) -> Self {
        Self::Label(value)
    }
}

impl From<f64> for WorkspaceId {
    fn from(value: f64) -> Self {
        Self::Number(value)
    }
}

impl From<i32> for WorkspaceId {
    fn from(value: i32) -> Self {
        Self::Number(value.into())
    }
}

/// A rectangle in CSS pixels. Fractional positions are allowed.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Rect {
    /// Left edge.
    pub x: f64,
    /// Top edge.
    pub y: f64,
    /// Width.
    pub w: f64,
    /// Height.
    pub h: f64,
}

/// Input to a layout pass. The host supplies current geometry and visibility.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowState {
    /// Managed window.
    pub id: WindowId,
    /// Whether this window has focus.
    pub focused: bool,
    /// Whether the shell has minimized this window.
    pub minimized: bool,
    /// Current position and size.
    pub rect: Rect,
}

/// Output of a layout pass. Focus and stacking order stay with the host.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowPlacement {
    /// Window to place.
    pub id: WindowId,
    /// Position and size assigned by the strategy.
    pub rect: Rect,
}

/// Pure layout calculation implemented by a shell.
///
/// ```
/// use kehto_wm::{LayoutStrategy, Rect, WindowPlacement, WindowState};
///
/// struct FocusOnly;
/// impl LayoutStrategy for FocusOnly {
///     fn arrange(&self, windows: &[WindowState], rect: Rect) -> Vec<WindowPlacement> {
///         windows.iter()
///             .filter(|window| window.focused && !window.minimized)
///             .map(|window| WindowPlacement { id: window.id.clone(), rect })
///             .collect()
///     }
/// }
/// assert!(FocusOnly.arrange(&[], Rect::default()).is_empty());
/// ```
pub trait LayoutStrategy {
    /// Compute placements from a window snapshot and the available rectangle.
    fn arrange(&self, windows: &[WindowState], container_rect: Rect) -> Vec<WindowPlacement>;
}

/// Default strategy. Preserve every window's rectangle and order.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoOpStrategy;

impl LayoutStrategy for NoOpStrategy {
    fn arrange(&self, windows: &[WindowState], _: Rect) -> Vec<WindowPlacement> {
        windows
            .iter()
            .map(|window| WindowPlacement {
                id: window.id.clone(),
                rect: window.rect,
            })
            .collect()
    }
}

/// Lifecycle notifications supplied by the host. Use `()` to skip them.
pub trait WmHostHooks {
    /// Report a host-selected layout name.
    fn select_layout(&mut self, _strategy_name: &str) {}
    /// The window now exists.
    fn on_window_created(&mut self, _id: &str, _rect: Rect) {}
    /// The window was closed, including repeated close requests.
    fn on_window_destroyed(&mut self, _id: &str) {}
    /// The shell requested a move for an existing window.
    fn on_window_moved(&mut self, _id: &str, _from: Rect, _to: Rect) {}
}

impl WmHostHooks for () {}

/// Inputs to [`create_wm_service`].
pub struct WmOptions<H, S = NoOpStrategy> {
    /// Host lifecycle callbacks.
    pub hooks: H,
    /// Layout algorithm the host can call between lifecycle events.
    pub strategy: S,
}

impl<H: WmHostHooks> WmOptions<H> {
    /// Start with the identity strategy.
    pub fn new(hooks: H) -> Self {
        Self {
            hooks,
            strategy: NoOpStrategy,
        }
    }
}

impl<H, S> WmOptions<H, S> {
    /// Choose a layout strategy without running it.
    pub fn with_strategy<T: LayoutStrategy>(self, strategy: T) -> WmOptions<H, T> {
        WmOptions {
            hooks: self.hooks,
            strategy,
        }
    }
}

/// Descriptive inputs to [`Windows::create`]. The host owns rendering.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowOptions {
    /// Host window title.
    pub title: String,
    /// Host-defined window class.
    pub class: String,
    /// Optional host metadata. The service never loads or navigates a URL.
    pub iframe_src: Option<String>,
}

impl WindowOptions {
    /// Describe a new window without supplying a URL.
    pub fn new(title: impl Into<String>, class: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            class: class.into(),
            iframe_src: None,
        }
    }
}

/// A snapshot of the workspace label and window count.
#[derive(Debug, Clone, PartialEq)]
pub struct Workspace {
    /// The active workspace.
    pub id: WorkspaceId,
    /// Total number of open windows.
    pub window_count: usize,
}

/// Read-only snapshot returned by [`State::get`].
#[derive(Debug, Clone, PartialEq)]
pub struct WmState {
    /// Last focused window, if any.
    pub focused_window_id: Option<WindowId>,
    /// Current workspace label, initially the number zero.
    pub active_workspace: WorkspaceId,
}

/// A local window registry. Use [`create_wm_service`] to initialize one.
pub struct WmService<H = (), S = NoOpStrategy> {
    hooks: H,
    strategy: S,
    windows: BTreeMap<WindowId, Rect>,
    state: WmState,
    next_window_id: u64,
}

/// Create an empty service. Calling a window method never runs a layout pass.
/// Call [`LayoutStrategy::arrange`] from the host when a layout is needed.
pub fn create_wm_service<H: WmHostHooks, S: LayoutStrategy>(
    opts: WmOptions<H, S>,
) -> WmService<H, S> {
    WmService {
        hooks: opts.hooks,
        strategy: opts.strategy,
        windows: BTreeMap::new(),
        state: WmState {
            focused_window_id: None,
            active_workspace: WorkspaceId::Number(0.0),
        },
        next_window_id: 1,
    }
}

impl<H, S> WmService<H, S> {
    /// Access window lifecycle operations.
    pub fn window(&mut self) -> Windows<'_, H, S> {
        Windows(self)
    }

    /// Access workspace operations.
    pub fn workspace(&mut self) -> Workspaces<'_, H, S> {
        Workspaces(self)
    }

    /// Read the focus and workspace label.
    pub fn state(&self) -> State<'_> {
        State(&self.state)
    }

    /// Borrow the strategy to run a host-initiated layout pass.
    pub fn strategy(&self) -> &S {
        &self.strategy
    }

    /// Clear the registry without firing close callbacks. As in the web
    /// service, the last focus, workspace and next identifier are retained.
    pub fn destroy(&mut self) {
        self.windows.clear();
    }
}

/// Lifecycle operations borrowed from a [`WmService`].
pub struct Windows<'a, H, S>(&'a mut WmService<H, S>);

impl<H: WmHostHooks, S> Windows<'_, H, S> {
    /// Create a zero-sized window, returning its decimal identifier. A
    /// depleted identifier space returns `None` instead of reusing an id.
    pub fn create(&mut self, _opts: WindowOptions) -> Option<WindowId> {
        let id = self.0.next_window_id.to_string();
        self.0.next_window_id = self.0.next_window_id.checked_add(1)?;
        let rect = Rect::default();
        self.0.windows.insert(id.clone(), rect);
        self.0.hooks.on_window_created(&id, rect);
        Some(id)
    }

    /// Close a window. Even an unknown identifier produces a close notification.
    pub fn close(&mut self, id: &str) {
        self.0.windows.remove(id);
        if self.0.state.focused_window_id.as_deref() == Some(id) {
            self.0.state.focused_window_id = None;
        }
        self.0.hooks.on_window_destroyed(id);
    }

    /// Record the host's focus, including an identifier outside the registry.
    pub fn focus(&mut self, id: &str) {
        self.0.state.focused_window_id = Some(id.to_owned());
    }

    /// Notify the host of a move request (`window.move` in the web API).
    /// The web contract keeps geometry unchanged and leaves workspace
    /// membership to the host.
    pub fn move_to(&mut self, id: &str, _to_workspace: impl Into<WorkspaceId>) {
        if let Some(&rect) = self.0.windows.get(id) {
            self.0.hooks.on_window_moved(id, rect, rect);
        }
    }
}

/// Workspace operations borrowed from a [`WmService`].
pub struct Workspaces<'a, H, S>(&'a mut WmService<H, S>);

impl<H, S> Workspaces<'_, H, S> {
    /// Set the active label. String and numeric labels stay distinct.
    pub fn switch(&mut self, id: impl Into<WorkspaceId>) {
        self.0.state.active_workspace = id.into();
    }

    /// Return the active workspace and the number of registered windows.
    pub fn list(&self) -> Vec<Workspace> {
        vec![Workspace {
            id: self.0.state.active_workspace.clone(),
            window_count: self.0.windows.len(),
        }]
    }
}

/// Read-only state accessor borrowed from a [`WmService`].
pub struct State<'a>(&'a WmState);

impl State<'_> {
    /// Capture focus and workspace state independently of later mutations.
    pub fn get(&self) -> WmState {
        self.0.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exhausting_ids_never_replaces_a_live_window() {
        let mut wm = create_wm_service(WmOptions::new(()));
        wm.next_window_id = u64::MAX - 1;
        let last = wm.window().create(WindowOptions::default()).unwrap();
        wm.window().focus(&last);
        assert!(wm.window().create(WindowOptions::default()).is_none());
        assert_eq!(wm.workspace().list()[0].window_count, 1);
        assert_eq!(wm.state().get().focused_window_id, Some(last));
    }
}
