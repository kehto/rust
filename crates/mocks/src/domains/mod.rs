use crate::{
    FIXTURES, MockOptions, MockRouteContext, MockService, find_mock_domain,
    handler::{self, Engine},
    resolve_mock_user,
};
use serde_json::{Value, json};
use std::sync::LazyLock;

mod config;
mod cvm;
mod devices;
mod files;
mod identity;
mod intents;
mod keys;
mod link;
mod media;
mod notifications;
mod objects;
mod relay;
mod sensors;
mod social;
mod system;
mod transfers;
mod worker;

pub use config::*;
pub use cvm::*;
pub(crate) use devices::advance as advance_gamepad;
pub use devices::*;
pub use files::*;
pub use identity::*;
pub use intents::*;
pub use keys::*;
pub use objects::*;
pub use relay::*;
pub use sensors::*;
pub use social::*;
pub use transfers::*;
pub use worker::*;

static INITIAL: LazyLock<Value> = LazyLock::new(|| {
    let mut state: Value = serde_json::from_str(include_str!("../fixtures/state.json"))
        .expect("bundled service state");
    for (domain, data) in [
        ("fs", include_str!("../fixtures/fs.json")),
        ("blossom", include_str!("../fixtures/blossom.json")),
        ("git", include_str!("../fixtures/git.json")),
        ("hashtree", include_str!("../fixtures/hashtree.json")),
    ] {
        state[domain] = serde_json::from_str(data).expect("bundled file fixtures");
    }
    state
});

pub(crate) fn initial(domain: &str, options: &MockOptions) -> Value {
    let mut state = INITIAL[domain].clone();
    if state.get("user").is_some() {
        state["user"] = json!(resolve_mock_user(options.user.as_deref()));
    }
    match domain {
        "pow" | "value" | "torrent" | "soulseek" | "nzb" => {
            transfers::initial(domain, &mut state, options)
        }
        "intent" | "catalog" | "navigation" => intents::initial(domain, &mut state, options),
        "dm" => social::initial(&mut state, options),
        "git" | "hashtree" => objects::initial(domain, &mut state, options),
        "system" => system::initial(&mut state, options),
        "blossom" => files::initial(domain, &mut state, options),
        _ => {}
    }
    if let Some(overrides) = options.overrides.get(domain) {
        let fields: &[&str] = match domain {
            "count" => &["maxFilters", "relays"],
            "keys" => &["reservedCombos"],
            "worker" => &["tickMs"],
            "identity" => &["badges", "zaps"],
            _ => &[],
        };
        for &key in fields {
            if let Some(value) = overrides.get(key) {
                state[key] = value.clone();
            }
        }
        match domain {
            "media" => media::configure(&mut state, overrides),
            "motion" | "location" | "capture" => sensors::configure(domain, &mut state, overrides),
            "serial" | "ble" | "gamepad" | "webrtc" | "display" => {
                devices::configure(domain, &mut state, overrides)
            }
            "theme" => {
                if let Some(theme) = overrides.get("initialTheme") {
                    state["current"] = resolve_theme(theme);
                }
            }
            "worker" => {
                for (key, value) in state["limits"].as_object_mut().expect("worker limits") {
                    let configured = &overrides["limits"][key];
                    if configured.as_u64().is_some_and(|n| n > 0) {
                        *value = configured.clone();
                    }
                }
            }
            _ => {}
        }
    }
    state
}

fn resolve_theme(theme: &Value) -> Value {
    if let Some(name) = theme.as_str() {
        FIXTURES["MOCK_THEMES"][name].clone()
    } else {
        theme.clone()
    }
}

fn remember(windows: &mut Value, window: &str) -> bool {
    let windows = windows.as_array_mut().expect("window set");
    if windows.iter().any(|w| w == window) {
        return false;
    }
    windows.push(json!(window));
    true
}

fn forget(windows: &mut Value, window: &str) {
    windows
        .as_array_mut()
        .expect("window set")
        .retain(|id| id != window);
}

fn theme(c: &mut MockRouteContext<'_>, state: &mut Value) {
    remember(&mut state["windows"], c.window_id);
    if state["current"].is_null() {
        c.fail("no active theme")
    } else {
        c.reply(json!({"theme":state["current"]}));
    }
}

impl MockService {
    /// Change the active theme and broadcast through recipient policy checks.
    pub fn set_theme(&self, theme: impl Into<Value>) -> Option<Value> {
        self.change_theme(&theme.into())
    }

    fn change_theme(&self, theme: &Value) -> Option<Value> {
        if self.domain() != "theme" {
            return None;
        }
        let mut engine = self.mock.lock();
        let current = resolve_theme(theme);
        if !["background", "text", "primary"]
            .iter()
            .all(|field| current["colors"][field].is_string())
        {
            return None;
        }
        engine.data["current"] = current.clone();
        increment(&mut engine.data["changes"]);
        let message = json!({"type":"theme.changed","theme":current});
        for window in engine.mailbox.targets() {
            engine.mailbox.push(&window, message.clone());
        }
        Some(message)
    }
}

fn increment(value: &mut Value) -> u64 {
    let next = value.as_u64().unwrap_or_default().saturating_add(1);
    *value = json!(next);
    next
}

// The registry and public factories share the same route functions.
macro_rules! mock_domains {
    ($( $name:literal => $make:ident, $handler:path; )*) => {
        $(
            #[doc = concat!("Create a standalone `", $name, "` service with its own reset and inspection controls.")]
            pub fn $make(options: MockOptions) -> MockService {
                let entry = find_mock_domain($name).expect("registered domain");
                handler::built_in(entry, options, $handler)
            }
        )*

        pub(crate) fn route_handler(domain: &str) -> Option<crate::MockRoute> {
            match domain {
                $($name => Some($handler),)*
                _ => None,
            }
        }
    }
}

mock_domains! {
    "ble" => create_mock_ble_service, devices::handle;
    "blossom" => create_mock_blossom_service, files::handle;
    "capture" => create_mock_capture_service, sensors::handle;
    "catalog" => create_mock_catalog_service, intents::handle;
    "common" => create_mock_common_service, social::handle;
    "config" => create_mock_config_service, config::handle;
    "count" => create_mock_count_service, identity::count;
    "cvm" => create_mock_cvm_service, cvm::handle;
    "display" => create_mock_display_service, devices::handle;
    "dm" => create_mock_dm_service, social::handle;
    "fs" => create_mock_fs_service, files::handle;
    "gamepad" => create_mock_gamepad_service, devices::handle;
    "git" => create_mock_git_service, objects::handle;
    "hashtree" => create_mock_hashtree_service, objects::handle;
    "identity" => create_mock_identity_service, identity::handle;
    "intent" => create_mock_intent_service, intents::handle;
    "keys" => create_mock_keys_service, keys::handle;
    "link" => create_mock_link_service, link::handle;
    "lists" => create_mock_lists_service, social::handle;
    "location" => create_mock_location_service, sensors::handle;
    "media" => create_mock_media_service, media::handle;
    "motion" => create_mock_motion_service, sensors::handle;
    "navigation" => create_mock_navigation_service, intents::handle;
    "notify" => create_mock_notify_service, notifications::handle;
    "nzb" => create_mock_nzb_service, transfers::handle;
    "outbox" => create_mock_outbox_service, relay::handle;
    "pow" => create_mock_pow_service, transfers::handle;
    "relay" => create_mock_relay_service, relay::handle;
    "resource" => create_mock_resource_service, files::handle;
    "serial" => create_mock_serial_service, devices::handle;
    "soulseek" => create_mock_soulseek_service, transfers::handle;
    "system" => create_mock_system_service, system::handle;
    "theme" => create_mock_theme_service, theme;
    "torrent" => create_mock_torrent_service, transfers::handle;
    "upload" => create_mock_upload_service, files::handle;
    "value" => create_mock_value_service, transfers::handle;
    "webrtc" => create_mock_webrtc_service, devices::handle;
    "worker" => create_mock_worker_service, worker::handle;
}

pub(crate) fn destroy(domain: &str, engine: &mut Engine, window: &str) {
    let state = &mut engine.data;
    match domain {
        "relay" | "outbox" => relay::destroy(state, window),
        "worker" => worker::destroy(state, window),
        "keys" => keys::destroy(state, window),
        "cvm" => cvm::destroy(domain, state, window),
        "system" => system::destroy(state, window),
        "resource" => files::destroy(domain, state, window),
        "media" => media::destroy(state, window),
        "git" | "hashtree" => objects::destroy(domain, state, window),
        "dm" => social::destroy(state, window),
        "fs" => files::destroy(domain, state, window),
        "intent" | "catalog" | "navigation" => intents::destroy(domain, state, window),
        "config" => config::destroy(state, window),
        "theme" | "identity" => forget(&mut state["windows"], window),
        "notify" => notifications::destroy(state, window),
        "motion" | "location" | "capture" => sensors::destroy(domain, state, window),
        "upload" => files::destroy(domain, state, window),
        "serial" | "ble" | "gamepad" | "webrtc" | "display" => {
            devices::destroy(domain, state, window, &engine.mailbox)
        }
        "pow" | "value" | "torrent" | "soulseek" | "nzb" => {
            transfers::destroy(domain, engine, window)
        }
        _ => {}
    }
}

pub(crate) fn revoke(domain: &str, engine: &mut Engine, window: &str, capability: Option<&str>) {
    match domain {
        "relay" | "outbox" if capability.is_none_or(|cap| cap == "relay:read") => {
            relay::revoke(domain, engine, window)
        }
        "worker" if capability.is_none_or(|cap| cap.starts_with("worker")) => {
            worker::revoke(engine, window)
        }
        "pow" | "torrent" | "soulseek" => transfers::revoke(domain, engine, window),
        "serial" | "ble" | "gamepad" | "webrtc" | "display" => {
            devices::revoke(domain, engine, window, capability)
        }
        "motion" | "location" | "capture"
            if capability.is_none_or(|cap| cap.starts_with(domain)) =>
        {
            sensors::revoke(domain, engine, window)
        }
        "config" if capability.is_none_or(|cap| cap == "config:read") => {
            forget(&mut engine.data["subscribers"], window)
        }
        "fs" if capability.is_none_or(|cap| cap == "fs:read") => {
            files::destroy(domain, &mut engine.data, window)
        }
        "dm" if capability.is_none_or(|cap| cap == "dm:read") => {
            social::destroy(&mut engine.data, window)
        }
        "git" | "hashtree" if capability.is_none_or(|cap| cap.starts_with(domain)) => {
            engine.destroy(window)
        }
        "media" if capability.is_none_or(|cap| cap == "media:control") => {
            media::revoke(engine, window)
        }
        "resource" if capability.is_none_or(|cap| cap.starts_with(domain)) => {
            engine.destroy(window)
        }
        "cvm" if capability.is_none_or(|cap| cap == "cvm:call") => engine.destroy(window),
        _ if capability.is_none() => engine.destroy(window),
        _ => {}
    }
}

pub(crate) fn on_due(
    domain: &str,
    state: &mut Value,
    message: &mut Value,
    window: &str,
    due: u64,
    push: bool,
) -> bool {
    match domain {
        "capture" | "location" => sensors::on_due(state, message, window, due),
        "worker" if push => worker::on_due(state, message),
        "cvm" => cvm::on_due(state, message, window),
        "resource" => files::on_due(domain, state, message, window),
        "webrtc" if push => devices::on_due(state, message),
        _ => true,
    }
}

pub(crate) fn advance_clock(domain: &str, engine: &mut Engine, before_ms: u64) {
    if matches!(domain, "pow" | "value" | "torrent" | "soulseek" | "nzb") {
        transfers::advance_clock(domain, engine, before_ms);
    }
    if matches!(domain, "upload") {
        files::advance_clock(domain, engine, before_ms);
    }
    if matches!(domain, "motion" | "location" | "capture") {
        sensors::advance(domain, engine);
    }
    if matches!(domain, "intent" | "catalog" | "navigation") {
        intents::advance_clock(domain, engine, before_ms);
    }
    if domain == "media" {
        media::advance_clock(engine);
    }
    if domain == "cvm" {
        cvm::advance_clock(domain, engine, before_ms);
    }
    if domain == "hashtree" {
        objects::advance_clock(engine, before_ms);
    }
}
