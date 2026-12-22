use super::schema::{ConfigSchemaError, ConfigSchemaValidation};
use super::values::{config_values_conform, resolve_config_values, retain_explicit};
use kehto_runtime::ServiceRuntimeContext;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Persistent settings are scoped by the verified runtime principal, never by
/// the display name, bare d-tag, or applet-supplied request fields.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigScope {
    /// Verified manifest identifier, including publisher and kind for named manifests.
    pub manifest_key: String,
    /// Verified single-artifact hash.
    pub artifact_hash: String,
}

impl ConfigScope {
    fn resolve(runtime: Option<&ServiceRuntimeContext>, window: &str) -> Option<Self> {
        let context = runtime?;
        Some(Self {
            manifest_key: context
                .resolve_manifest_key(window)
                .filter(|key| !key.is_empty())?,
            artifact_hash: context
                .resolve_artifact_hash(window)
                .filter(|hash| !hash.is_empty())?,
        })
    }
}

/// One atomic storage record. Explicit values may contain user secrets.
/// Avoid logging or deriving debug output from them.
#[derive(Clone, Serialize, Deserialize)]
pub struct StoredConfig {
    /// Schema in force when these values were saved. Used to prune stale keys.
    pub schema: Value,
    /// Highest schema version accepted for this artifact.
    pub version: Option<u64>,
    /// Explicit choices only. Delivery resolves defaults separately.
    pub values: Value,
}

/// Optional persistent storage. Calls are serialized and must not re-enter
/// this handler. Commit the entire record atomically or leave it unchanged.
/// Store errors stay on the host side of the protocol.
pub trait ConfigStore: Send {
    /// Read a previously saved record, if any.
    fn get_values(&mut self, scope: &ConfigScope) -> Result<Option<StoredConfig>, String>;
    /// Replace the record for this exact manifest and artifact.
    fn save_values(&mut self, scope: &ConfigScope, record: &StoredConfig) -> Result<(), String>;
}

pub(super) fn no_schema() -> ConfigSchemaError {
    ConfigSchemaError::new("no-schema", "no configuration schema is registered")
}

fn unavailable() -> ConfigSchemaError {
    ConfigSchemaError::invalid("host configuration persistence failed")
}

#[derive(Clone)]
struct Entry {
    generation: Arc<()>,
    scope: Option<ConfigScope>,
    record: StoredConfig,
}

impl Entry {
    fn snapshot(&self) -> Value {
        resolve_config_values(&self.record.schema, &self.record.values)
    }
}

#[derive(Default)]
pub(super) struct Settings {
    store: Option<Box<dyn ConfigStore>>,
    windows: BTreeMap<String, Entry>,
    pub(super) subscribers: BTreeSet<String>,
    pending: Vec<(String, Value)>,
}

impl Settings {
    pub(super) fn remove(&mut self, window: &str) {
        self.windows.remove(window);
        self.unsubscribe(window);
    }

    pub(super) fn unsubscribe(&mut self, window: &str) {
        self.subscribers.remove(window);
        self.pending.retain(|(id, _)| id != window);
    }

    pub(super) fn clear(&mut self) {
        self.windows.clear();
        self.subscribers.clear();
        self.pending.clear();
    }

    pub(super) fn drain(&mut self) -> Vec<(String, Value)> {
        std::mem::take(&mut self.pending)
    }

    fn persist(&mut self, entry: &Entry) -> ConfigSchemaValidation {
        if let (Some(store), Some(scope)) = (&mut self.store, &entry.scope) {
            store
                .save_values(scope, &entry.record)
                .map_err(|_| unavailable())?;
        }
        Ok(())
    }

    pub(super) fn register(
        &mut self,
        window: &str,
        runtime: Option<&ServiceRuntimeContext>,
        schema: &Value,
        version: Option<u64>,
    ) -> ConfigSchemaValidation {
        let scope = ConfigScope::resolve(runtime, window);
        let prior = if let Some(store) = &mut self.store {
            let key = scope.as_ref().ok_or_else(|| {
                ConfigSchemaError::invalid("verified configuration scope is unavailable")
            })?;
            store.get_values(key).map_err(|_| unavailable())?
        } else {
            self.windows.get(window).map(|entry| entry.record.clone())
        };
        let current = prior.as_ref().and_then(|record| record.version);
        if let (Some(old), Some(next)) = (current, version)
            && next < old
        {
            return Err(ConfigSchemaError::new(
                "version-conflict",
                "schema version cannot move backwards",
            ));
        }
        let values = prior.as_ref().map_or_else(
            || json!({}),
            |record| retain_explicit(schema, &record.schema, &record.values, true),
        );
        let entry = Entry {
            generation: Arc::new(()),
            scope,
            record: StoredConfig {
                schema: schema.clone(),
                version: version.or(current),
                values,
            },
        };
        self.persist(&entry)?;
        self.pending.retain(|(id, _)| id != window);
        // A second window can still hold a dialog for an earlier revision.
        // Retire it even if only the wire version changed, or a later save
        // could roll back the scope's version and restore orphaned values.
        if self.store.is_some() {
            for (id, other) in &mut self.windows {
                if other.scope == entry.scope
                    && (other.record.schema != entry.record.schema
                        || other.record.version != entry.record.version)
                {
                    *other = entry.clone();
                    self.pending.retain(|(target, _)| target != id);
                }
            }
        }
        self.windows.insert(window.into(), entry);
        Ok(())
    }

    pub(super) fn read(&self, window: &str) -> Result<Value, ConfigSchemaError> {
        let entry = self.windows.get(window).ok_or_else(no_schema)?;
        let values = entry.snapshot();
        if !config_values_conform(&entry.record.schema, &values) {
            return Err(ConfigSchemaError::invalid(
                "configuration requires valid values before delivery",
            ));
        }
        Ok(values)
    }

    fn commit(
        &mut self,
        window: &str,
        generation: &Arc<()>,
        values: &Value,
    ) -> Result<Value, ConfigSchemaError> {
        let mut entry = self
            .windows
            .get(window)
            .filter(|entry| Arc::ptr_eq(&entry.generation, generation))
            .cloned()
            .ok_or_else(no_schema)?;
        let schema = &entry.record.schema;
        entry.record.values = retain_explicit(schema, &Value::Null, values, true);
        let resolved = entry.snapshot();
        if !config_values_conform(schema, &resolved) {
            return Err(ConfigSchemaError::invalid(
                "required configuration values are missing or invalid",
            ));
        }
        self.persist(&entry)?;
        for (id, other) in &mut self.windows {
            if id == window || (self.store.is_some() && other.scope == entry.scope) {
                other.record = entry.record.clone();
                if self.subscribers.contains(id) {
                    self.pending.push((id.clone(), resolved.clone()));
                }
            }
        }
        Ok(resolved)
    }
}

/// Host-only access to the settings registry. A snapshot of pending changes
/// is pushed on the runtime's next drain.
#[derive(Clone)]
pub struct ConfigHandle {
    state: Arc<Mutex<Settings>>,
    pub(super) wake: crate::wake::EventWake,
}

impl ConfigHandle {
    pub(super) fn new(store: Option<Box<dyn ConfigStore>>) -> Self {
        Self {
            state: Arc::new(Mutex::new(Settings {
                store,
                ..Default::default()
            })),
            wake: Default::default(),
        }
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, Settings> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn notify(&self, state: MutexGuard<'_, Settings>) {
        let pending = !state.pending.is_empty();
        drop(state);
        if pending {
            self.wake.notify();
        }
    }

    /// Return a copy of the active schema, if one is registered.
    pub fn get_schema(&self, window: &str) -> Option<Value> {
        self.lock()
            .windows
            .get(window)
            .map(|entry| entry.record.schema.clone())
    }

    /// Read a complete and valid delivery, including applicable defaults.
    pub fn get_values(&self, window: &str) -> Option<Value> {
        self.lock().read(window).ok()
    }

    /// Get a commit capability tied to one window and schema generation.
    /// Closing the window or changing the stored schema or version anywhere
    /// in this scope invalidates the previously issued capability.
    pub fn settings(&self, window: &str) -> Option<ConfigSettingsContext> {
        let state = self.lock();
        let entry = state.windows.get(window)?;
        Some(ConfigSettingsContext {
            schema: entry.record.schema.clone(),
            values: entry.snapshot(),
            window: window.to_owned(),
            generation: entry.generation.clone(),
            handle: self.clone(),
        })
    }

    /// Queue a validated update for a subscriber without writing storage.
    /// Supply `None` only for public, shared settings, as this targets all
    /// subscribers. Use [`ConfigSettingsContext::commit`] for private changes.
    pub fn publish_values(&self, values: &Value, window: Option<&str>) {
        let mut state = self.lock();
        let targets: Vec<_> = state
            .subscribers
            .iter()
            .filter(|id| window.is_none_or(|target| target == id.as_str()))
            .cloned()
            .collect();
        for id in targets {
            if let Some(entry) = state.windows.get(&id) {
                let schema = &entry.record.schema;
                let resolved = resolve_config_values(schema, values);
                if config_values_conform(schema, &resolved) {
                    state.pending.push((id, resolved));
                }
            }
        }
        self.notify(state);
    }
}

/// A host settings dialog's snapshot and generation-bound writer.
#[derive(Clone)]
pub struct ConfigSettingsContext {
    /// Render this schema with masked secret fields.
    pub schema: Value,
    /// Defaults and existing values. May be incomplete before the first edit.
    pub values: Value,
    window: String,
    generation: Arc<()>,
    handle: ConfigHandle,
}

impl ConfigSettingsContext {
    /// Save a complete set of explicit user choices. Returns a fully resolved
    /// snapshot, or an error without publishing or mutating the old settings.
    pub fn commit(&self, values: &Value) -> Result<Value, ConfigSchemaError> {
        let mut state = self.handle.lock();
        let result = state.commit(&self.window, &self.generation, values);
        self.handle.notify(state);
        result
    }
}
