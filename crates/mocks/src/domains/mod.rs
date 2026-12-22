use crate::{
    FIXTURES, MockOptions, MockRouteContext, MockService, find_mock_domain,
    handler::{self, Engine},
    resolve_mock_user,
};
use serde_json::{Value, json};
use std::sync::LazyLock;

mod identity;
mod keys;
mod relay;
mod worker;

pub use identity::*;
pub use keys::*;
pub use relay::*;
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
    if let Some(overrides) = options.overrides.get(domain) {
        if domain == "theme"
            && let Some(theme) = overrides.get("initialTheme")
        {
            state["current"] = resolve_theme(theme);
        }
        for key in [
            "relays",
            "badges",
            "zaps",
            "reservedCombos",
            "maxFilters",
            "tickMs",
        ] {
            if matches!(domain, "count" | "keys" | "worker" | "identity")
                && let Some(value) = overrides.get(key)
            {
                state[key] = value.clone();
            }
        }
        if domain == "worker"
            && let Some(limits) = overrides["limits"].as_object()
        {
            for (key, value) in limits {
                if value.as_u64().is_some_and(|n| n > 0) {
                    state["limits"][key] = value.clone();
                }
            }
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

fn theme(c: &mut MockRouteContext<'_>, state: &mut Value) {
    if state["current"].is_null() {
        c.fail("no active theme")
    } else {
        c.reply(json!({"theme":state["current"]}));
    }
}

impl MockService {
    /// Change the active theme and broadcast through recipient policy checks.
    pub fn set_theme(&self, theme: impl Into<Value>) -> Option<Value> {
        if self.domain() != "theme" {
            return None;
        }
        let mut engine = self.mock.lock();
        let current = resolve_theme(&theme.into());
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

macro_rules! mock_domains{
    ($( $name:literal => $make:ident, $handler:path; )*)=>{
        $(
            #[doc=concat!("Create a standalone `", $name,"` service with its own reset and inspection controls.")]
            pub fn $make(options:MockOptions)->MockService{
                handler::built_in(find_mock_domain($name).expect("registered domain"),options)
            }
        )*
        pub(crate) fn supported(domain:&str)->bool{matches!(domain,$($name)|*)}
        pub(crate) fn dispatch(domain:&str,c:&mut MockRouteContext<'_>,state:&mut Value){
            match domain{
                $($name=>$handler(c,state),)*
                _=>{}
            }
        }
    }
}
mock_domains! {
    "theme"=>create_mock_theme_service,theme;
    "identity"=>create_mock_identity_service,identity::handle;
    "count"=>create_mock_count_service,identity::count;
    "relay"=>create_mock_relay_service,relay::handle;
    "outbox"=>create_mock_outbox_service,relay::handle;
    "worker"=>create_mock_worker_service,worker::handle;
    "keys"=>create_mock_keys_service,keys::handle;
}

pub(crate) fn destroy(domain: &str, engine: &mut Engine, window: &str) {
    let state = &mut engine.data;
    match domain {
        "relay" | "outbox" => relay::destroy(state, window),
        "worker" => worker::destroy(state, window),
        "keys" => keys::destroy(state, window),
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
        _ if capability.is_none() => engine.destroy(window),
        _ => {}
    }
}

pub(crate) fn on_due(domain: &str, state: &mut Value, message: &Value) -> bool {
    match domain {
        "worker" => worker::on_due(state, message),
        _ => true,
    }
}
