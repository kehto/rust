//! NAP-CONFIG. An applet registers a schema and reads validated snapshots.
//! Only host code obtains the ability to commit values.

mod schema;
mod state;
mod values;

pub use schema::{ConfigSchemaError, ConfigSchemaValidation, validate_config_schema};
pub use state::{ConfigHandle, ConfigScope, ConfigSettingsContext, ConfigStore, StoredConfig};
pub use values::{config_values_conform, resolve_config_values};

use kehto_runtime::{ServiceDescriptor, ServiceHandler, ServiceRuntimeContext};
use serde_json::{Value, json};

/// Host hook invoked when an applet starts or stops receiving updates.
pub type ConfigWindowHook = Box<dyn FnMut(&str) + Send>;
/// An additional host policy, called after validating the schema and version format.
pub type ConfigSchemaPolicy =
    Box<dyn FnMut(&str, &Value, Option<u64>) -> ConfigSchemaValidation + Send>;
/// A shell decides whether and how to open settings, including section navigation.
pub type OpenSettings = Box<dyn FnMut(&str, Option<&str>, ConfigSettingsContext) + Send>;

/// Storage and UI hooks. Default storage lasts for the active window only.
#[derive(Default)]
pub struct ConfigServiceOptions {
    /// Durable settings require a verified manifest key and artifact hash.
    pub store: Option<Box<dyn ConfigStore>>,
    /// Optional host policy. Report only public, actionable diagnostics.
    pub register_schema: Option<ConfigSchemaPolicy>,
    /// Invoked for the first successful subscription.
    pub on_subscribe: Option<ConfigWindowHook>,
    /// Invoked when a subscriber explicitly unsubscribes.
    pub on_unsubscribe: Option<ConfigWindowHook>,
    /// Open a settings UI. An unknown section opens the default page.
    pub open_settings: Option<OpenSettings>,
    /// Clean up host-owned UI on endpoint destruction or revocation.
    pub on_window_destroyed: Option<ConfigWindowHook>,
}

/// Validates registrations, dispatches snapshots and handles subscription teardown.
pub struct ConfigService {
    options: ConfigServiceOptions,
    handle: ConfigHandle,
    runtime: Option<ServiceRuntimeContext>,
}

/// Build a read-only applet configuration service. Keep the handle in the host.
///
/// ```
/// use kehto_services::{ConfigServiceOptions,create_config_service};
/// let settings = create_config_service(ConfigServiceOptions::default());
/// let panel = settings.handle();
/// assert!(panel.get_schema("editor").is_none());
/// ```
pub fn create_config_service(mut options: ConfigServiceOptions) -> ConfigService {
    ConfigService {
        handle: ConfigHandle::new(options.store.take()),
        options,
        runtime: None,
    }
}

fn schema_error(error: ConfigSchemaError) -> Value {
    json!({"type":"config.schemaError","code":error.code,"error":error.error})
}

fn declares_section(schema: &Value, section: &str) -> bool {
    schema["properties"]
        .as_object()
        .into_iter()
        .flat_map(|map| map.values())
        .any(|property| {
            property["x-napplet-section"] == section || declares_section(property, section)
        })
}

impl ConfigService {
    /// Capture the host side before registering this handler with a runtime.
    pub fn handle(&self) -> ConfigHandle {
        self.handle.clone()
    }

    fn register(&mut self, window: &str, msg: &Value) -> ConfigSchemaValidation {
        let schema = &msg["schema"];
        validate_config_schema(schema)?;
        let version = match msg.get("version") {
            Some(value) => Some(schema::counter(value).ok_or_else(|| {
                ConfigSchemaError::invalid("version must be a non-negative integer")
            })?),
            None => schema::counter(&schema["$version"]),
        };
        if let Some(policy) = &mut self.options.register_schema {
            policy(window, schema, version)?;
        }
        self.handle
            .lock()
            .register(window, self.runtime.as_ref(), schema, version)
    }

    fn handle_registration(&mut self, window: &str, msg: &Value, send: &mut dyn FnMut(Value)) {
        let mut result = json!({"type":"config.registerSchema.result","id":msg["id"],"ok":true});
        if let Err(error) = self.register(window, msg) {
            result["ok"] = false.into();
            result["code"] = error.code.into();
            result["error"] = error.error.into();
            send(result);
            return;
        }
        send(result);
        if self.handle.lock().subscribers.contains(window)
            && let Some(values) = self.handle.get_values(window)
        {
            send(json!({"type":"config.values","values":values}));
        }
    }

    fn read(&mut self, window: &str, request: Option<&Value>, send: &mut dyn FnMut(Value)) {
        let values = self.handle.lock().read(window);
        let mut reply = match values {
            Ok(values) => json!({"type":"config.values","values":values}),
            Err(error) => {
                send(schema_error(error));
                return;
            }
        };
        if let Some(id) = request.and_then(|msg| msg.get("id")) {
            reply["id"] = id.clone();
        }
        send(reply);
    }

    fn open_settings(&mut self, window: &str, msg: &Value, send: &mut dyn FnMut(Value)) {
        let Some(settings) = self.handle.settings(window) else {
            send(schema_error(state::no_schema()));
            return;
        };
        if let Some(open) = &mut self.options.open_settings {
            let section = msg["section"]
                .as_str()
                .filter(|s| !s.is_empty() && declares_section(&settings.schema, s));
            open(window, section, settings);
        }
    }
}

impl ServiceHandler for ConfigService {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("config", "1.0.0")
    }

    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        self.handle.wake.attach(Some(&context));
        self.runtime = Some(context);
    }

    fn handle_message(&mut self, window: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        // Identity comes exclusively from the bound endpoint. Reject applet
        // attempts to select a scope, including on read-only requests.
        if [
            "manifestKey",
            "artifactHash",
            "publisher",
            "dTag",
            "manifest",
            "artifact",
        ]
        .iter()
        .any(|field| message.get(field).is_some())
        {
            send(schema_error(ConfigSchemaError::invalid(
                "configuration scope is host-controlled",
            )));
            return;
        }
        match message["type"].as_str() {
            Some("config.get") => self.read(window, Some(message), send),
            Some("config.subscribe") => {
                let new = self.handle.lock().subscribers.insert(window.into());
                self.read(window, None, send);
                if new
                    && self.handle.get_values(window).is_some()
                    && let Some(callback) = &mut self.options.on_subscribe
                {
                    callback(window);
                }
            }
            Some("config.unsubscribe") => {
                self.handle.lock().unsubscribe(window);
                if let Some(callback) = &mut self.options.on_unsubscribe {
                    callback(window);
                }
            }
            Some("config.registerSchema") => self.handle_registration(window, message, send),
            Some("config.openSettings") => self.open_settings(window, message, send),
            _ => {}
        }
    }

    fn drain_messages(&mut self, send: &mut dyn FnMut(&str, Value)) {
        self.handle.wake.begin_drain();
        let changes = self.handle.lock().drain();
        for (window, values) in changes {
            send(&window, json!({"type":"config.values","values":values}));
        }
    }

    fn on_window_destroyed(&mut self, window: &str) {
        self.handle.lock().remove(window);
        if let Some(callback) = &mut self.options.on_window_destroyed {
            callback(window);
        }
    }

    fn on_capability_revoked(&mut self, window: &str, capability: Option<&str>) {
        if capability.is_none() || capability == Some("config:read") {
            self.on_window_destroyed(window);
        }
    }

    fn on_unregistered(&mut self) {
        self.handle.wake.attach(None);
        self.handle.lock().clear();
        self.runtime = None;
    }
}

impl Drop for ConfigService {
    fn drop(&mut self) {
        self.handle.wake.attach(None);
        // Standalone handlers can outlive a call but must not leave the store
        // or a write capability behind in a retained settings view.
        let detached = std::mem::take(&mut *self.handle.lock());
        drop(detached);
    }
}
